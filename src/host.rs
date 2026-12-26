//! The window: event loop, software rendering, tray icon and single-instance handling.
//!
//! egui is drawn on the CPU into a plain GDI bitmap. Loading a GPU driver into the process would
//! cost 80 to 170 MB of private memory and slow down startup, and this UI repaints about once a
//! second. Nothing is drawn at all while the window is minimized or in the tray.

use crate::app::{App, Notify};
use crate::settings::Settings;
use crate::system::win::{Handle, from_wide, wide};
use crate::theme::Theme;
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle};
use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId, WindowLevel};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// A new snapshot is waiting.
    Data,
    /// A background task finished.
    Task,
    Show,
    ToggleOnTop,
    Quit,
}

/// Requests from the UI to the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HostCmd {
    OnTop(bool),
    ThemeChanged,
    Quit,
}

pub struct Options {
    /// Start in the tray, used when Windows launches the app at sign-in.
    pub tray: bool,
    /// Wait for this process to exit first, used when restarting as administrator.
    pub replace: Option<u32>,
    /// Page to open.
    pub page: Option<String>,
}

const CLASS: PCWSTR = w!("TaskManagerX.Tray");
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_EXISTING: u32 = WM_APP + 2;

pub fn run(opt: Options) {
    if let Some(pid) = opt.replace {
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).map(Handle) {
                WaitForSingleObject(h.0, 5000);
            }
        }
    }
    // Held until exit. A second copy brings the first one to the front instead of opening.
    let mutex = unsafe { CreateMutexW(None, true, w!("Local\\TaskManagerX.Instance")) };
    let last = unsafe { GetLastError() };
    let exists = match &mutex {
        Ok(_) => last == ERROR_ALREADY_EXISTS,
        // The first copy runs as administrator and this one doesn't.
        Err(e) => e.code() == E_ACCESSDENIED,
    };
    let _mutex = mutex.map(Handle);
    if exists {
        unsafe {
            if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                _ = AllowSetForegroundWindow(pid);
                _ = PostMessageW(Some(h), WM_SHOW_EXISTING, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    let event_loop = EventLoop::<Event>::with_user_event().build().expect("event loop");
    let proxy = event_loop.create_proxy();
    let settings = Settings::load();
    let hidden = opt.tray;
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    let display = softbuffer::Context::new(event_loop.owned_display_handle()).expect("display");
    let p = proxy.clone();
    let app = App::new(
        settings,
        ctx.clone(),
        opt.page.as_deref(),
        hidden,
        Notify::new(move |task| _ = p.send_event(if task { Event::Task } else { Event::Data })),
    );
    let mut host = Host {
        app,
        ctx,
        display,
        win: None,
        tray: None,
        proxy,
        start_hidden: hidden,
        next_paint: None,
        last_paint: Instant::now() - Duration::from_secs(1),
        frame: Duration::from_micros(8333),
        tip_at: Instant::now(),
        painted: false,
    };
    _ = event_loop.run_app(&mut host);
}

struct Win {
    window: Rc<Window>,
    surface: softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>,
    input: egui_winit::State,
    render: EguiSoftwareRender,
    visible: bool,
}

struct Host {
    app: App,
    ctx: egui::Context,
    display: softbuffer::Context<OwnedDisplayHandle>,
    win: Option<Win>,
    tray: Option<Tray>,
    proxy: EventLoopProxy<Event>,
    start_hidden: bool,
    /// When to draw next, if at all.
    next_paint: Option<Instant>,
    last_paint: Instant,
    /// Shortest time between frames, from the monitor's refresh rate.
    frame: Duration,
    tip_at: Instant,
    painted: bool,
}

fn hwnd(w: &Window) -> HWND {
    match w.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut _),
        _ => HWND::default(),
    }
}

fn paint_title_bar(w: &Window, t: &Theme) {
    let h = hwnd(w);
    let c = |c: egui::Color32| COLORREF(c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16);
    let dark = windows::core::BOOL::from(t.dark);
    unsafe {
        _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        for (attr, col) in [(DWMWA_CAPTION_COLOR, c(t.side)), (DWMWA_TEXT_COLOR, c(t.sub)), (DWMWA_BORDER_COLOR, c(t.stroke))] {
            _ = DwmSetWindowAttribute(h, attr, &col as *const _ as *const _, 4);
        }
    }
}

impl Host {
    fn create(&mut self, el: &ActiveEventLoop) {
        let s = &self.app.settings;
        let icon = Icon::from_resource(1, None).ok();
        let mut a = Window::default_attributes()
            .with_title("Task Manager X")
            .with_visible(false)
            .with_window_icon(icon.clone())
            .with_taskbar_icon(icon)
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_inner_size(LogicalSize::new(1180.0, 780.0));
        // Only restore a position that is still on a connected monitor.
        if let Some([x, y, w, h]) = s.window {
            let on = el.available_monitors().any(|m| {
                let (p, z) = (m.position(), m.size());
                x + w > p.x + 60 && x < p.x + z.width as i32 - 60 && y >= p.y - 10 && y < p.y + z.height as i32 - 60
            });
            if on {
                a = a.with_position(PhysicalPosition::new(x, y)).with_inner_size(PhysicalSize::new(w as u32, h as u32));
            }
        }
        if s.always_on_top {
            a = a.with_window_level(WindowLevel::AlwaysOnTop);
        }
        let window = Rc::new(el.create_window(a).expect("window"));
        paint_title_bar(&window, &self.app.theme);
        if let Some(hz) = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()) {
            self.frame = Duration::from_secs_f64(1000.0 / hz.clamp(30_000, 165_000) as f64);
        }
        let scale = window.scale_factor() as f32;
        let input = egui_winit::State::new(self.ctx.clone(), egui::ViewportId::ROOT, &window, Some(scale), None, None);
        let surface = softbuffer::Surface::new(&self.display, window.clone()).expect("surface");
        let render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        self.win = Some(Win { window, surface, input, render, visible: false });
        self.app.scale = scale;
        if !self.start_hidden {
            let (maximized, minimized) = (self.app.settings.maximized, self.app.settings.start_minimized);
            self.app.set_visible(true);
            // The first reading takes about as long as creating the window, so open with it on screen.
            let limit = Instant::now() + Duration::from_millis(60);
            while !self.app.receive() && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(1));
            }
            // Windows discards drawing to a hidden window. Cloaked, it accepts the first frame unseen,
            // which avoids a white flash.
            self.cloak(true);
            if let Some(w) = &mut self.win {
                w.visible = true;
                if maximized {
                    w.window.set_maximized(true);
                }
                if minimized {
                    w.window.set_minimized(true);
                }
            }
            self.show_window(!minimized);
            if minimized {
                self.win.as_mut().unwrap().visible = false;
                self.app.set_visible(false);
                self.app.first_frame_done();
                self.painted = true;
            } else {
                self.paint();
            }
            self.cloak(false);
        } else {
            self.app.set_visible(false);
        }
        self.update_tray();
    }

    fn cloak(&self, on: bool) {
        if let Some(w) = &self.win {
            let on = windows::core::BOOL::from(on);
            unsafe { _ = DwmSetWindowAttribute(hwnd(&w.window), DWMWA_CLOAK, &on as *const _ as *const _, 4) };
        }
    }

    fn show_window(&mut self, activate: bool) {
        let Some(w) = &mut self.win else { return };
        w.window.set_visible(true);
        if activate {
            w.window.set_minimized(false);
            w.window.focus_window();
            unsafe { _ = SetForegroundWindow(hwnd(&w.window)) };
        }
    }

    fn show(&mut self) {
        if let Some(w) = &mut self.win {
            w.visible = true;
        }
        self.app.set_visible(true);
        self.cloak(true);
        self.show_window(true);
        self.paint();
        self.cloak(false);
        self.update_tray();
    }

    fn hide_to_tray(&mut self) {
        self.remember_window();
        if let Some(w) = &mut self.win {
            w.visible = false;
            w.window.set_visible(false);
        }
        self.app.set_visible(false);
        self.next_paint = None;
        self.update_tray();
    }

    /// The icon is present only while it is useful.
    fn update_tray(&mut self) {
        let hidden = self.win.as_ref().is_some_and(|w| w.window.is_visible() == Some(false));
        let s = &self.app.settings;
        let want = hidden || s.minimize_to_tray || s.close_to_tray;
        match (&mut self.tray, want) {
            (None, _) => self.tray = Tray::new(self.proxy.clone(), want),
            (Some(t), true) => t.add(),
            (Some(t), false) => t.remove(),
        }
        if let Some(t) = &self.tray {
            t.set_on_top(s.always_on_top);
        }
    }

    fn remember_window(&mut self) {
        let Some(w) = &self.win else { return };
        if w.window.is_minimized() == Some(true) || w.window.is_visible() == Some(false) {
            return;
        }
        let max = w.window.is_maximized();
        self.app.settings.maximized = max;
        if !max && let Ok(p) = w.window.outer_position() {
            let z = w.window.inner_size();
            self.app.settings.window = Some([p.x, p.y, z.width as i32, z.height as i32]);
        }
    }

    fn schedule(&mut self, delay: Duration) {
        let at = (Instant::now() + delay).max(self.last_paint + self.frame);
        self.next_paint = Some(self.next_paint.map_or(at, |n| n.min(at)));
    }

    fn quit(&mut self, el: &ActiveEventLoop) {
        self.remember_window();
        if let Some(t) = &mut self.tray {
            t.remove();
        }
        self.app.save();
        el.exit();
    }

    fn paint(&mut self) {
        let Some(w) = &mut self.win else { return };
        let size = w.window.inner_size();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        self.last_paint = Instant::now();
        self.next_paint = None;
        let raw = w.input.take_egui_input(&w.window);
        let app = &mut self.app;
        let out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        w.input.handle_platform_output(&w.window, out.platform_output);
        let jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        if w.surface.resize(nw, nh).is_err() {
            return;
        }
        if let Ok(mut buf) = w.surface.buffer_mut() {
            let bg = self.app.theme.bg;
            buf.fill((bg.r() as u32) << 16 | (bg.g() as u32) << 8 | bg.b() as u32);
            let mut target =
                BufferMutRef::new(bytemuck::cast_slice_mut(&mut buf), size.width as usize, size.height as usize);
            w.render.render(&mut target, &jobs, &out.textures_delta, out.pixels_per_point);
            _ = buf.present();
        }
        self.app.last_frame = self.last_paint.elapsed();
        if !std::mem::replace(&mut self.painted, true) {
            self.app.first_frame_done();
        }
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay);
        if delay < Duration::from_secs(3600) {
            self.schedule(delay);
        }
    }

    fn run_commands(&mut self, el: &ActiveEventLoop) {
        for c in std::mem::take(&mut self.app.cmds) {
            match c {
                HostCmd::OnTop(on) => {
                    if let Some(w) = &self.win {
                        w.window.set_window_level(if on { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
                    }
                }
                HostCmd::ThemeChanged => {
                    if let Some(w) = &self.win {
                        paint_title_bar(&w.window, &self.app.theme);
                    }
                }
                HostCmd::Quit => self.quit(el),
            }
        }
        if std::mem::take(&mut self.app.settings_dirty) {
            self.app.save();
            self.update_tray();
        }
    }
}

impl ApplicationHandler<Event> for Host {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            self.create(el);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, e: Event) {
        let visible = self.win.as_ref().is_some_and(|w| w.visible);
        match e {
            Event::Data | Event::Task => {
                if self.app.receive() && visible {
                    self.schedule(Duration::ZERO);
                }
                if let Some(t) = &mut self.tray
                    && t.added
                    && self.tip_at.elapsed() > Duration::from_secs(2)
                {
                    self.tip_at = Instant::now();
                    t.tip(&self.app.tray_tip());
                }
            }
            Event::Show => self.show(),
            Event::ToggleOnTop => {
                let on = !self.app.settings.always_on_top;
                self.app.set_on_top(on);
                self.schedule(Duration::ZERO);
            }
            Event::Quit => self.quit(el),
        }
        self.run_commands(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(w) = &mut self.win else { return };
        let r = w.input.on_window_event(&w.window, &e);
        match e {
            WindowEvent::CloseRequested if self.app.settings.close_to_tray => return self.hide_to_tray(),
            WindowEvent::CloseRequested => return self.quit(el),
            WindowEvent::RedrawRequested => {
                if w.visible {
                    self.paint();
                    self.run_commands(el);
                }
                return;
            }
            WindowEvent::Resized(s) => {
                let min = s.width == 0 || s.height == 0 || w.window.is_minimized() == Some(true);
                if min && w.visible {
                    if self.app.settings.minimize_to_tray {
                        return self.hide_to_tray();
                    }
                    w.visible = false;
                    self.app.set_visible(false);
                    self.next_paint = None;
                } else if !min && !w.visible && w.window.is_visible() == Some(true) {
                    w.visible = true;
                    self.app.set_visible(true);
                }
                if !min && w.visible {
                    self.schedule(Duration::ZERO);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => self.app.set_scale(scale_factor as f32),
            _ => {}
        }
        if r.repaint && self.win.as_ref().is_some_and(|w| w.visible) {
            self.schedule(Duration::ZERO);
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_paint {
            Some(at) if at <= Instant::now() => {
                self.next_paint = None;
                if let Some(w) = &self.win {
                    w.window.request_redraw();
                }
                el.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => el.set_control_flow(ControlFlow::WaitUntil(at)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

// ---- tray icon -------------------------------------------------------------------------------

struct TrayCtx {
    proxy: EventLoopProxy<Event>,
    on_top: bool,
    added: bool,
    /// Sent when Explorer restarts and has forgotten every icon.
    taskbar_created: u32,
}

thread_local!(static TRAY: RefCell<Option<TrayCtx>> = const { RefCell::new(None) });

struct Tray {
    hwnd: HWND,
    added: bool,
}

fn icon_data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn notify_add(h: HWND) -> bool {
    let mut d = icon_data(h);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    unsafe {
        let m = GetModuleHandleW(None).unwrap_or_default();
        d.hIcon = LoadImageW(Some(m.into()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, 16, 16, LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default();
        copy_tip(&mut d, "Task Manager X");
        Shell_NotifyIconW(NIM_ADD, &d).as_bool()
    }
}

fn copy_tip(d: &mut NOTIFYICONDATAW, s: &str) {
    let w = wide(s);
    let n = w.len().min(d.szTip.len() - 1);
    d.szTip[..n].copy_from_slice(&w[..n]);
    debug_assert!(!from_wide(&d.szTip.clone()).is_empty());
}

unsafe extern "system" fn tray_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let send = |e: Event| TRAY.with_borrow(|t| t.as_ref().map(|t| t.proxy.send_event(e)));
    match msg {
        WM_SHOW_EXISTING => _ = send(Event::Show),
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => _ = send(Event::Show),
            WM_RBUTTONUP => {
                let top = TRAY.with_borrow(|t| t.as_ref().is_some_and(|t| t.on_top));
                unsafe {
                    let Ok(m) = CreatePopupMenu() else { return LRESULT(0) };
                    _ = AppendMenuW(m, MF_STRING, 1, w!("Open Task Manager X"));
                    _ = AppendMenuW(m, if top { MF_CHECKED } else { MF_STRING }, 2, w!("Always on top"));
                    _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                    _ = AppendMenuW(m, MF_STRING, 3, w!("Exit"));
                    _ = SetMenuDefaultItem(m, 1, 0);
                    let mut p = POINT::default();
                    _ = GetCursorPos(&mut p);
                    // Without this the menu would stay open when clicking elsewhere.
                    _ = SetForegroundWindow(h);
                    let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, p.x, p.y, None, h, None);
                    _ = DestroyMenu(m);
                    match c.0 {
                        1 => _ = send(Event::Show),
                        2 => _ = send(Event::ToggleOnTop),
                        3 => _ = send(Event::Quit),
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        m if TRAY.with_borrow(|t| t.as_ref().is_some_and(|t| t.taskbar_created == m && t.added)) => {
            notify_add(h);
        }
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    LRESULT(0)
}

impl Tray {
    /// The hidden window always exists: a second copy of the app uses it to find this one.
    fn new(proxy: EventLoopProxy<Event>, show: bool) -> Option<Self> {
        unsafe {
            let inst = GetModuleHandleW(None).ok()?;
            let c = WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: inst.into(), lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&c);
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            TRAY.set(Some(TrayCtx { proxy, on_top: false, added: false, taskbar_created }));
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(inst.into()),
                None,
            )
            .ok()?;
            // Lets a normal copy reach an elevated one.
            _ = ChangeWindowMessageFilterEx(hwnd, WM_SHOW_EXISTING, MSGFLT_ALLOW, None);
            let mut t = Self { hwnd, added: false };
            if show {
                t.add();
            }
            Some(t)
        }
    }

    fn mark(&mut self, added: bool) {
        self.added = added;
        TRAY.with_borrow_mut(|t| t.as_mut().map(|t| t.added = added));
    }

    fn add(&mut self) {
        if !self.added && notify_add(self.hwnd) {
            self.mark(true);
        }
    }

    fn remove(&mut self) {
        if self.added {
            unsafe { _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(self.hwnd)) };
            self.mark(false);
        }
    }

    fn tip(&self, s: &str) {
        let mut d = icon_data(self.hwnd);
        d.uFlags = NIF_TIP;
        copy_tip(&mut d, s);
        unsafe { _ = Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn set_on_top(&self, on: bool) {
        TRAY.with_borrow_mut(|t| t.as_mut().map(|t| t.on_top = on));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        unsafe { _ = DestroyWindow(self.hwnd) };
    }
}
