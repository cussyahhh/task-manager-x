//! Application state: the latest data, what the user is looking at, and background tasks.

use crate::host::HostCmd;
use crate::monitoring::collector::{Collector, Demand};
use crate::monitoring::history::History;
use crate::monitoring::metrics::{FileMeta, Snapshot};
use crate::settings::Settings;
use crate::system::actions::{self, ActionTarget};
use crate::system::services::{self, Service};
use crate::system::startup::{self, Entry};
use crate::system::sysinfo::{self, SysInfo};
use crate::system::win::{ActionError, ActionResult, is_elevated};
use crate::system::{cpu, shell};
use crate::theme::{Theme, body, bold, glyph, icon};
use crate::ui::{self, Kind, performance, processes, sidebar};
use egui::emath::GuiRounding;
use egui::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Overview,
    Processes,
    Performance,
    Startup,
    Services,
    System,
    Settings,
}

impl Page {
    pub const ALL: [(Page, &'static str, &'static str); 7] = [
        (Page::Overview, "Overview", glyph::OVERVIEW),
        (Page::Processes, "Processes", glyph::PROCESSES),
        (Page::Performance, "Performance", glyph::PERFORMANCE),
        (Page::Startup, "Startup apps", glyph::STARTUP),
        (Page::Services, "Services", glyph::SERVICES),
        (Page::System, "System information", glyph::SYSTEM),
        (Page::Settings, "Settings", glyph::SETTINGS),
    ];
}

/// Wakes the UI thread. The argument says whether a task finished (as opposed to new readings).
#[derive(Clone)]
pub struct Notify(Arc<dyn Fn(bool) + Send + Sync>);
impl Notify {
    pub fn new(f: impl Fn(bool) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

/// What to reload after an action.
#[derive(Clone, Copy, PartialEq)]
pub enum Refresh {
    None,
    Processes,
    Services,
    Startup,
}

enum Done {
    Meta(FileMeta),
    Services(ActionResult<Vec<Service>>),
    Startup(Vec<Entry>),
    System(Box<SysInfo>),
    Action { ok: Result<String, (String, ActionError)>, refresh: Refresh },
    Elevated(ActionResult),
}

/// Everything that changes the system goes through one of these.
#[derive(Clone)]
pub enum Action {
    End(Vec<ActionTarget>),
    Restart(ActionTarget, String),
    Suspend(ActionTarget),
    Resume(ActionTarget),
    Priority(ActionTarget, &'static str, windows::Win32::System::Threading::PROCESS_CREATION_FLAGS),
    ServiceStart(String),
    ServiceStop(String),
    ServiceRestart(String),
    ServiceStartType(String, services::Start),
    StartupSet(Entry, bool),
    LaunchAtLogin(bool),
    Reveal(String),
    FileProperties(String),
    Open(String),
}

pub struct Confirm {
    pub title: String,
    pub text: String,
    /// Shown in a highlighted box.
    pub warning: Option<String>,
    pub button: String,
    pub danger: bool,
    pub action: Action,
}

#[allow(clippy::large_enum_variant)] // at most one exists
pub enum Dialog {
    Confirm(Confirm),
    /// Something the app won't do, and why.
    Notice { title: String, text: String },
    Process(Box<processes::Details>),
}

struct Toast {
    text: String,
    bad: bool,
    elevate: bool,
    until: Instant,
}

pub struct App {
    pub settings: Settings,
    pub settings_dirty: bool,
    pub theme: Theme,
    pub ctx: Context,
    pub page: Page,
    pub snap: Box<Snapshot>,
    pub hist: History,
    pub cpu_info: cpu::CpuInfo,
    pub sys: Option<Box<SysInfo>>,
    pub icons: Icons,
    pub cmds: Vec<HostCmd>,
    pub scale: f32,
    pub last_frame: Duration,
    pub dialog: Option<Dialog>,
    pub procs: processes::State,
    pub perf: performance::State,
    pub startup: ui::startup::State,
    pub services: ui::services::State,
    pub launch_at_login: bool,
    pub focus_search: bool,
    toasts: Vec<Toast>,
    collector: Collector,
    visible: bool,
    notify: Notify,
    done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
    meta_tx: Option<Sender<(String, i32)>>,
}

impl App {
    pub fn new(settings: Settings, ctx: Context, page: Option<&str>, hidden: bool, notify: Notify) -> Self {
        let theme = Theme::new(settings.dark);
        theme.apply(&ctx, settings.compact);
        let page = Page::ALL
            .iter()
            .find(|p| page.is_some_and(|n| p.1.to_lowercase().starts_with(&n.to_lowercase())))
            .map_or(Page::Overview, |p| p.0);
        let (done_tx, done_rx) = channel();
        let n = notify.clone();
        let demand = Demand {
            interval: settings.interval(),
            processes: true,
            process_details: false,
            gpu_details: false,
            // Nothing is loaded for a start in the tray until there is something to do.
            paused: hidden && !settings.background,
        };
        let collector = Collector::spawn(demand, move || (n.0)(false));
        let mut app = Self {
            hist: History::new(settings.history_points()),
            settings,
            settings_dirty: false,
            theme,
            ctx,
            page,
            snap: Default::default(),
            cpu_info: cpu::info(),
            sys: None,
            icons: Default::default(),
            cmds: vec![],
            scale: 1.0,
            last_frame: Duration::ZERO,
            dialog: None,
            procs: Default::default(),
            perf: Default::default(),
            startup: Default::default(),
            services: Default::default(),
            launch_at_login: false,
            focus_search: false,
            toasts: vec![],
            collector,
            visible: !hidden,
            notify,
            done_tx,
            done_rx,
            meta_tx: None,
        };
        app.update_demand();
        app
    }

    /// Work that would only delay the first frame.
    pub fn first_frame_done(&mut self) {
        self.launch_at_login = startup::launches_at_login();
        self.task(|| Done::System(Box::new(sysinfo::read())));
    }

    // ---- background work ---------------------------------------------------------------------

    fn task(&self, f: impl FnOnce() -> Done + Send + 'static) {
        let (tx, n) = (self.done_tx.clone(), self.notify.clone());
        _ = std::thread::Builder::new().name("task".into()).stack_size(512 * 1024).spawn(move || {
            let _com = shell::Com::init();
            _ = tx.send(f());
            (n.0)(true);
        });
    }

    pub fn load_services(&mut self) {
        if !std::mem::replace(&mut self.services.loading, true) {
            self.task(|| Done::Services(services::list()));
        }
    }

    pub fn load_startup(&mut self) {
        if !std::mem::replace(&mut self.startup.loading, true) {
            self.task(|| Done::Startup(startup::list()));
        }
    }

    /// Queues the icon and description of a program file, once per file.
    pub fn want_meta(&mut self, path: &str) {
        if path.is_empty() || self.icons.map.contains_key(path) {
            return;
        }
        self.icons.map.insert(path.to_owned(), Default::default());
        let size = self.icons.px(self.scale);
        let tx = self.meta_tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<(String, i32)>();
            let (done, n) = (self.done_tx.clone(), self.notify.clone());
            _ = std::thread::Builder::new().name("file-info".into()).stack_size(512 * 1024).spawn(move || {
                let _com = shell::Com::init();
                while let Ok((path, size)) = rx.recv() {
                    let mut next = Some((path, size));
                    while let Some((path, size)) = next {
                        let v = shell::version_info(&path).unwrap_or_default();
                        let icon = shell::icon_rgba(&path, size);
                        let m = FileMeta { description: v.description, company: v.company, version: v.version, icon, path };
                        if done.send(Done::Meta(m)).is_err() {
                            return;
                        }
                        next = rx.try_recv().ok();
                    }
                    // One wake-up per batch instead of one per file.
                    (n.0)(true);
                }
            });
            tx
        });
        _ = tx.send((path.to_owned(), size));
    }

    pub fn elevate(&mut self) {
        let args = format!("--replace {} --page {:?}", std::process::id(), self.page);
        self.task(move || Done::Elevated(shell::relaunch_elevated(&args)));
    }

    pub fn act(&mut self, a: Action) {
        let refresh = match &a {
            Action::ServiceStart(_) | Action::ServiceStop(_) | Action::ServiceRestart(_) | Action::ServiceStartType(..) => {
                Refresh::Services
            }
            Action::StartupSet(..) | Action::LaunchAtLogin(_) => Refresh::Startup,
            Action::Reveal(_) | Action::FileProperties(_) | Action::Open(_) => Refresh::None,
            _ => Refresh::Processes,
        };
        if let Action::ServiceStart(n) | Action::ServiceStop(n) | Action::ServiceRestart(n) = &a {
            self.services.busy = Some(n.clone());
        }
        self.task(move || Done::Action { ok: perform(a), refresh });
    }

    /// Drains finished work. Returns whether anything visible changed.
    pub fn receive(&mut self) -> bool {
        let mut changed = false;
        while self.collector.take(&mut self.snap) {
            self.hist.push(&self.snap);
            if self.snap.procs_fresh {
                self.procs.dirty = true;
            }
            changed = true;
        }
        while let Ok(d) = self.done_rx.try_recv() {
            changed = true;
            match d {
                Done::Meta(m) => {
                    self.icons.insert(&self.ctx, m, self.scale);
                    self.procs.dirty = true;
                }
                Done::Services(r) => {
                    self.services.loading = false;
                    self.services.busy = None;
                    match r {
                        Ok(v) => {
                            self.procs.set_services(&v);
                            self.services.set(v);
                        }
                        Err(e) => self.toast(format!("Services could not be read. {e}"), true, e == ActionError::AccessDenied),
                    }
                }
                Done::Startup(v) => {
                    self.startup.loading = false;
                    self.startup.set(v);
                }
                Done::System(s) => self.sys = Some(s),
                Done::Elevated(Ok(())) => self.cmds.push(HostCmd::Quit),
                Done::Elevated(Err(e)) => self.toast(e.to_string(), true, false),
                Done::Action { ok, refresh } => {
                    match ok {
                        Ok(s) if s.is_empty() => {}
                        Ok(s) => self.toast(s, false, false),
                        Err((what, e)) => {
                            let elevate = e == ActionError::AccessDenied && !is_elevated();
                            self.toast(format!("{what} {e}"), true, elevate);
                        }
                    }
                    match refresh {
                        Refresh::Processes => self.collector.refresh_now(),
                        Refresh::Services => {
                            self.services.busy = None;
                            self.load_services();
                        }
                        Refresh::Startup => {
                            self.launch_at_login = startup::launches_at_login();
                            self.load_startup();
                        }
                        Refresh::None => {}
                    }
                }
            }
        }
        changed
    }

    pub fn toast(&mut self, text: String, bad: bool, elevate: bool) {
        self.toasts.truncate(3);
        let secs = if bad { 9 } else { 4 };
        self.toasts.insert(0, Toast { text, bad, elevate, until: Instant::now() + Duration::from_secs(secs) });
    }

    // ---- window state ------------------------------------------------------------------------

    pub fn set_visible(&mut self, v: bool) {
        self.visible = v;
        self.update_demand();
    }

    pub fn set_scale(&mut self, s: f32) {
        if s != self.scale {
            self.scale = s;
            // Icons are extracted at the exact pixel size they are drawn at.
            self.icons = Default::default();
            self.procs.dirty = true;
        }
    }

    pub fn set_on_top(&mut self, on: bool) {
        self.settings.always_on_top = on;
        self.settings_dirty = true;
        self.cmds.push(HostCmd::OnTop(on));
    }

    pub fn save(&mut self) {
        if let Err(e) = self.settings.save() {
            self.toast(format!("Settings could not be saved. {e}"), true, false);
        }
    }

    pub fn tray_tip(&self) -> String {
        let s = &self.snap;
        let gpu = s.gpus.first().and_then(|g| g.util).map_or(String::new(), |u| format!("\nGPU {}", ui::pct(u)));
        format!("Task Manager X\nCPU {}\nMemory {}{gpu}", ui::pct(s.cpu.total), ui::pct(s.mem.used_pct()))
    }

    /// Tells the collector to gather exactly what is on screen.
    pub fn update_demand(&mut self) {
        let shown = |c| !self.settings.hidden_cols.contains(&c);
        use processes::Col;
        let procs = self.page == Page::Processes;
        let d = Demand {
            interval: self.settings.interval(),
            processes: self.visible && (procs || self.page == Page::Overview),
            process_details: self.visible && procs && (shown(Col::Gpu) || shown(Col::GpuMem) || shown(Col::Net)),
            gpu_details: self.visible && self.page == Page::Performance,
            paused: !self.visible && !self.settings.background,
        };
        self.collector.set_demand(d);
    }

    pub fn refresh_now(&self) {
        self.collector.refresh_now();
    }

    pub fn go(&mut self, p: Page) {
        self.page = p;
        self.update_demand();
    }

    pub fn settings_changed(&mut self) {
        self.settings_dirty = true;
        self.hist.set_capacity(self.settings.history_points());
        if self.settings.dark != self.theme.dark {
            self.theme = Theme::new(self.settings.dark);
            self.cmds.push(HostCmd::ThemeChanged);
        }
        self.theme.apply(&self.ctx, self.settings.compact);
        self.procs.dirty = true;
        self.update_demand();
    }

    // ---- drawing -----------------------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut Ui) {
        self.shortcuts(ui.ctx());
        let full = ui.max_rect();
        let side_w = if self.settings.compact || full.width() < 860.0 { 52.0 } else { 204.0 };
        let (side, main) = full.split_left_right_at_x(full.left() + side_w);
        ui.painter().rect_filled(full, 0, self.theme.bg);
        sidebar::show(self, ui, side);
        let pad = if self.settings.compact { 12.0 } else { 20.0 };
        let r = Rect::from_min_max(main.min + vec2(pad, pad - 6.0), main.max - vec2(pad, pad - 4.0));
        ui.scope_builder(UiBuilder::new().max_rect(r).id_salt(self.page as u8), |ui| match self.page {
            Page::Overview => ui::overview::show(self, ui),
            Page::Processes => processes::show(self, ui),
            Page::Performance => performance::show(self, ui),
            Page::Startup => ui::startup::show(self, ui),
            Page::Services => ui::services::show(self, ui),
            Page::System => ui::system_info::show(self, ui),
            Page::Settings => ui::settings::show(self, ui),
        });
        self.focus_search = false;
        self.dialogs(ui.ctx().clone());
        self.draw_toasts(ui.ctx().clone(), full);
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if self.dialog.is_some() {
            return;
        }
        let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7];
        for (k, p) in nums.iter().zip(Page::ALL) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, *k)) {
                self.go(p.0);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.focus_search = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            match self.page {
                Page::Services => self.load_services(),
                Page::Startup => self.load_startup(),
                _ => self.refresh_now(),
            }
        }
    }

    fn dialogs(&mut self, ctx: Context) {
        let Some(d) = self.dialog.take() else { return };
        let t = self.theme.clone();
        let frame = Frame::new()
            .fill(t.card)
            .stroke(Stroke::new(1.0_f32, t.stroke))
            .corner_radius(12)
            .inner_margin(Margin::same(22))
            .shadow(ctx.global_style().visuals.window_shadow);
        let modal = Modal::new(Id::new("dialog")).frame(frame).backdrop_color(Color32::from_black_alpha(120));
        match d {
            Dialog::Confirm(c) => {
                let r = modal.show(&ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new(&c.title).font(bold(17.0)));
                    ui.add_space(2.0);
                    ui.label(RichText::new(&c.text).color(t.sub));
                    if let Some(w) = &c.warning {
                        ui.add_space(4.0);
                        warning_box(ui, &t, w);
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let k = if c.danger { Kind::Danger } else { Kind::Primary };
                        let yes = ui::button(ui, &t, &c.button, k, true).clicked();
                        (yes, ui::button(ui, &t, "Cancel", Kind::Normal, true).clicked())
                    })
                    .inner
                });
                if r.inner.0 {
                    self.act(c.action);
                } else if !r.inner.1 && !r.should_close() {
                    self.dialog = Some(Dialog::Confirm(c));
                }
            }
            Dialog::Notice { title, text } => {
                let r = modal.show(&ctx, |ui| {
                    ui.set_width(400.0);
                    ui.label(RichText::new(&title).font(bold(17.0)));
                    ui.label(RichText::new(&text).color(t.sub));
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui::button(ui, &t, "Close", Kind::Primary, true).clicked()
                    })
                    .inner
                });
                if !r.inner && !r.should_close() {
                    self.dialog = Some(Dialog::Notice { title, text });
                }
            }
            Dialog::Process(p) => {
                let r = modal.show(&ctx, |ui| processes::details_ui(self, ui, &p));
                if self.dialog.is_none() && !r.inner && !r.should_close() {
                    self.dialog = Some(Dialog::Process(p));
                }
            }
        }
    }

    fn draw_toasts(&mut self, ctx: Context, full: Rect) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        let Some(first) = self.toasts.iter().map(|t| t.until).min() else { return };
        ctx.request_repaint_after(first - now);
        let t = self.theme.clone();
        let (mut close, mut elevate) = (None, false);
        let mut y = full.bottom() - 18.0;
        for (i, m) in self.toasts.iter().enumerate() {
            let a = Area::new(Id::new(("toast", i))).order(Order::Foreground).pivot(Align2::RIGHT_BOTTOM);
            let r = a.fixed_pos(pos2(full.right() - 18.0, y)).show(&ctx, |ui| {
                Frame::new()
                    .fill(t.card)
                    .stroke(Stroke::new(1.0_f32, t.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(14, 10))
                    .shadow(ui.visuals().popup_shadow)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (g, c) = if m.bad { (glyph::WARN, t.bad) } else { (glyph::CHECK, t.good) };
                            ui.label(RichText::new(g).font(icon(14.0)).color(c));
                            let w = ui.painter().layout_no_wrap(m.text.clone(), body(13.0), t.text).size().x;
                            let galley = ui.painter().layout(m.text.clone(), body(13.0), t.text, w.min(380.0) + 1.0);
                            ui.label(galley);
                            if m.elevate && ui::button(ui, &t, "Restart as administrator", Kind::Normal, true).clicked() {
                                elevate = true;
                            }
                            if ui::icon_button(ui, &t, glyph::CLOSE, "Dismiss").clicked() {
                                close = Some(i);
                            }
                        });
                    });
            });
            y = r.response.rect.top() - 8.0;
        }
        if let Some(i) = close {
            self.toasts.remove(i);
        }
        if elevate {
            self.elevate();
        }
    }
}

pub fn warning_box(ui: &mut Ui, t: &Theme, s: &str) {
    Frame::new()
        .fill(t.warn.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, t.warn.gamma_multiply(0.4)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph::WARN).font(icon(14.0)).color(t.warn));
                ui.add(Label::new(s).wrap());
            });
        });
}

fn perform(a: Action) -> Result<String, (String, ActionError)> {
    let run = |r: ActionResult, ok: String, bad: String| r.map(|_| ok).map_err(|e| (bad, e));
    match a {
        Action::End(v) => {
            let (n, err) = actions::end_many(&v);
            match err {
                Some((name, e)) if n > 0 => Err((format!("Ended {n} of {} processes. {name}:", v.len()), e)),
                Some((name, e)) => Err((format!("{name} was not ended."), e)),
                None if v.len() == 1 => Ok(format!("Ended {}", v[0].0)),
                None => Ok(format!("Ended {n} processes")),
            }
        }
        Action::Restart((n, k), path) => {
            run(actions::restart(&n, k, &path), format!("Restarted {n}"), format!("{n} was not restarted."))
        }
        Action::Suspend((n, k)) => run(actions::suspend(&n, k), format!("Suspended {n}"), format!("{n} was not suspended.")),
        Action::Resume((n, k)) => run(actions::resume(k), format!("Resumed {n}"), format!("{n} was not resumed.")),
        Action::Priority((n, k), label, p) => run(
            actions::set_priority(&n, k, p),
            format!("{n} now runs at {} priority", label.to_lowercase()),
            format!("The priority of {n} was not changed."),
        ),
        Action::ServiceStart(n) => run(services::start(&n), format!("Started {n}"), format!("{n} was not started.")),
        Action::ServiceStop(n) => run(services::stop(&n), format!("Stopped {n}"), format!("{n} was not stopped.")),
        Action::ServiceRestart(n) => run(services::restart(&n), format!("Restarted {n}"), format!("{n} was not restarted.")),
        Action::ServiceStartType(n, s) => run(
            services::set_start(&n, s),
            format!("{n} startup type is now {}", s.label().to_lowercase()),
            format!("The startup type of {n} was not changed."),
        ),
        Action::StartupSet(e, on) => run(
            startup::set_enabled(&e, on),
            format!("{} {}", if on { "Enabled" } else { "Disabled" }, e.name),
            format!("{} was not changed.", e.name),
        ),
        Action::LaunchAtLogin(on) => run(
            startup::set_launch_at_login(on),
            format!("Task Manager X {} start with Windows", if on { "will" } else { "won't" }),
            "The startup setting was not changed.".into(),
        ),
        Action::Reveal(p) => run(shell::reveal(&p), String::new(), "The folder could not be opened.".into()),
        Action::FileProperties(p) => run(shell::file_properties(&p), String::new(), "Properties could not be opened.".into()),
        Action::Open(p) => run(shell::open(&p), String::new(), "It could not be opened.".into()),
    }
}

// ---- program icons ---------------------------------------------------------------------------

#[derive(Default, Clone)]
pub struct Meta {
    pub description: String,
    pub company: String,
    pub version: String,
    uv: Option<Rect>,
}

/// Program icons in one shared texture. Cells are never reused, because the renderer caches drawn
/// shapes by texture coordinates.
#[derive(Default)]
pub struct Icons {
    pub map: HashMap<String, Meta>,
    tex: Option<TextureHandle>,
    next: usize,
}

const ATLAS: usize = 384;
pub const ICON: f32 = 18.0;

impl Icons {
    fn px(&self, scale: f32) -> i32 {
        (ICON * scale).round() as i32
    }

    fn insert(&mut self, ctx: &Context, m: FileMeta, scale: f32) {
        let mut meta = Meta { description: m.description, company: m.company, version: m.version, uv: None };
        let px = self.px(scale) as usize;
        let per_row = ATLAS / px;
        if let Some(rgba) = m.icon.filter(|i| i.len() == px * px * 4 && self.next < per_row * per_row) {
            let tex = self.tex.get_or_insert_with(|| {
                let blank = ColorImage::filled([ATLAS, ATLAS], Color32::TRANSPARENT);
                ctx.load_texture("program-icons", blank, TextureOptions::LINEAR)
            });
            let (x, y) = (self.next % per_row * px, self.next / per_row * px);
            self.next += 1;
            tex.set_partial([x, y], ColorImage::from_rgba_unmultiplied([px, px], &rgba), TextureOptions::LINEAR);
            let a = ATLAS as f32;
            meta.uv = Some(Rect::from_min_size(pos2(x as f32 / a, y as f32 / a), Vec2::splat(px as f32 / a)));
        }
        self.map.insert(m.path, meta);
    }

    pub fn description(&self, path: &str) -> Option<&str> {
        self.map.get(path).map(|m| m.description.as_str()).filter(|d| !d.is_empty())
    }

    pub fn paint(&self, p: &Painter, center: Pos2, path: &str, t: &Theme) {
        let r = Rect::from_min_size((center - Vec2::splat(ICON / 2.0)).round_to_pixels(p.pixels_per_point()), Vec2::splat(ICON));
        match (self.map.get(path).and_then(|m| m.uv), &self.tex) {
            (Some(uv), Some(tex)) => _ = p.image(tex.id(), r, uv, Color32::WHITE),
            _ => _ = p.text(r.center(), Align2::CENTER_CENTER, glyph::APP, icon(14.0), t.weak),
        }
    }
}
