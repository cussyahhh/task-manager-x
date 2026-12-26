//! Runs the real UI on live data without a window, for checks and screenshots.
//!
//! cargo run --release --example drive -- processes 1180x780 wait:2 click:360,150 shot:out.png
//!
//! Steps: wait:secs, shot:file, move:x,y, click:x,y, rclick:x,y, dbl:x,y, drag:x,y,x,y, wheel:x,y,points,
//! key:Name, ctrl:Name, text:words, size:WxH, light, compact, copied (prints the clipboard text)

use egui::*;
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tmx::app::{App, Notify};
use tmx::settings::Settings;

struct Driver {
    app: App,
    ctx: Context,
    render: EguiSoftwareRender,
    buf: Vec<u32>,
    size: [usize; 2],
    start: Instant,
    woken: Arc<AtomicBool>,
    copied: String,
    modifiers: Modifiers,
    frames: u32,
    spent: Duration,
}

impl Driver {
    fn frame(&mut self, events: Vec<Event>) -> Duration {
        let t = Instant::now();
        let [w, h] = self.size;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
            time: Some(self.start.elapsed().as_secs_f64()),
            focused: true,
            modifiers: self.modifiers,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        for c in out.platform_output.commands {
            if let OutputCommand::CopyText(s) = c {
                self.copied = s;
            }
        }
        let jobs = self.ctx.tessellate(out.shapes, 1.0);
        self.buf.resize(w * h, 0);
        self.buf.fill(0);
        let mut target = BufferMutRef::new(bytemuck::cast_slice_mut(&mut self.buf), w, h);
        self.render.render(&mut target, &jobs, &out.textures_delta, 1.0);
        self.frames += 1;
        self.spent += t.elapsed();
        out.viewport_output.get(&ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay)
    }

    fn wait(&mut self, d: Duration) {
        let end = Instant::now() + d;
        let mut due = Instant::now();
        while Instant::now() < end {
            if self.woken.swap(false, Ordering::Relaxed) {
                self.app.receive();
                due = Instant::now();
            }
            if due <= Instant::now() {
                let delay = self.frame(vec![]).max(Duration::from_millis(8)).min(Duration::from_secs(9));
                due = Instant::now() + delay;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn press(&mut self, p: Pos2, button: PointerButton) {
        self.frame(vec![Event::PointerMoved(p)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton { pos: p, button, pressed, modifiers: self.modifiers }]);
        }
    }

    fn key(&mut self, name: &str, modifiers: Modifiers) {
        self.modifiers = modifiers;
        let key = Key::from_name(name).unwrap_or_else(|| panic!("no key named {name}"));
        if modifiers.ctrl && key == Key::C {
            self.frame(vec![Event::Copy]);
        } else {
            for pressed in [true, false] {
                self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
            }
        }
        self.modifiers = Modifiers::NONE;
    }

    fn shot(&self, file: &str) {
        let [w, h] = self.size;
        let mut raw = Vec::with_capacity((w * 3 + 1) * h);
        for row in self.buf.chunks(w) {
            raw.push(0);
            raw.extend(row.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        }
        std::fs::write(file, png(w as u32, h as u32, &raw)).expect("the picture could not be saved");
    }
}

/// An uncompressed PNG, which needs no extra dependency.
fn png(w: u32, h: u32, raw: &[u8]) -> Vec<u8> {
    let crc = |d: &[u8]| {
        !d.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }))
    };
    let mut z = vec![0x78, 1];
    let n = raw.chunks(65535).count();
    for (i, c) in raw.chunks(65535).enumerate() {
        z.push((i + 1 == n) as u8);
        z.extend((c.len() as u16).to_le_bytes());
        z.extend((!(c.len() as u16)).to_le_bytes());
        z.extend(c);
    }
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), x| ((a + *x as u32) % 65521, (b + a + *x as u32) % 65521));
    z.extend((b << 16 | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let head: Vec<u8> = [w.to_be_bytes(), h.to_be_bytes()].concat().into_iter().chain([8, 2, 0, 0, 0]).collect();
    for (kind, data) in [(b"IHDR", head), (b"IDAT", z), (b"IEND", vec![])] {
        out.extend((data.len() as u32).to_be_bytes());
        let body = [&kind[..], &data].concat();
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    out
}

fn size(s: &str) -> [usize; 2] {
    let (w, h) = s.split_once('x').expect("size as WxH");
    [w.parse().unwrap(), h.parse().unwrap()]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ctx = Context::default();
    tmx::theme::install_fonts(&ctx);
    let woken = Arc::new(AtomicBool::new(false));
    let w = woken.clone();
    let has = |k: &str| args.iter().any(|a| a == k);
    let s = Settings { dark: !has("light"), compact: has("compact"), ..Default::default() };
    let app = App::new(s, ctx.clone(), Some(&args[0]), false, Notify::new(move |_| w.store(true, Ordering::Relaxed)));
    let mut d = Driver {
        app,
        ctx,
        render: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
        buf: vec![],
        size: size(&args[1]),
        start: Instant::now(),
        woken,
        copied: String::new(),
        modifiers: Modifiers::NONE,
        frames: 0,
        spent: Duration::ZERO,
    };
    d.frame(vec![]);
    d.app.first_frame_done();
    for a in &args[2..] {
        let (k, v) = a.split_once(':').unwrap_or((a, ""));
        let n: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
        let p = |i: usize| pos2(n[i], n[i + 1]);
        match k {
            "wait" => d.wait(Duration::from_secs_f32(n[0])),
            "shot" => {
                d.frame(vec![]);
                d.shot(v);
            }
            "move" => _ = d.frame(vec![Event::PointerMoved(p(0))]),
            "click" => d.press(p(0), PointerButton::Primary),
            "rclick" => d.press(p(0), PointerButton::Secondary),
            "dbl" => (0..2).for_each(|_| d.press(p(0), PointerButton::Primary)),
            "drag" => {
                let m = d.modifiers;
                let b = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: m };
                d.frame(vec![Event::PointerMoved(p(0))]);
                d.frame(vec![b(p(0), true)]);
                for i in 1..=4 {
                    d.frame(vec![Event::PointerMoved(p(0) + (p(2) - p(0)) * (i as f32 / 4.0))]);
                }
                d.frame(vec![b(p(2), false)]);
            }
            "wheel" => {
                d.frame(vec![Event::PointerMoved(p(0))]);
                d.frame(vec![Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0.0, n[2]),
                    phase: TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                }]);
            }
            "key" => d.key(v, Modifiers::NONE),
            "ctrl" => d.key(v, Modifiers::COMMAND | Modifiers::CTRL),
            "text" => _ = d.frame(vec![Event::Text(v.into())]),
            "size" => d.size = size(v),
            "copied" => println!("{}", d.copied),
            "light" | "compact" => {}
            _ => panic!("unknown step {a}"),
        }
        if k != "wait" && k != "shot" {
            d.wait(Duration::from_millis(60));
        }
    }
    println!("{} frames, {:.2} ms each", d.frames, d.spent.as_secs_f64() * 1e3 / d.frames as f64);
}
