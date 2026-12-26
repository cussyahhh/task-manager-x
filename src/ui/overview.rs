use super::*;
use crate::app::{App, ICON, Page};
use crate::system::cpu::TEMP_UNAVAILABLE;
use crate::system::memory::Pressure;
use crate::ui::performance::Device;

/// Cards the user can hide in Settings: (key, name).
pub const CARDS: [(&str, &str); 8] = [
    ("stats", "Status strip"),
    ("cpu", "Processor"),
    ("gpu", "Graphics"),
    ("mem", "Memory"),
    ("vram", "Graphics memory and power"),
    ("disk", "Disk"),
    ("net", "Network"),
    ("top", "Top processes"),
];

struct CardSpec<'a> {
    icon: &'static str,
    title: &'static str,
    sub: String,
    value: String,
    color: Color32,
    series: Vec<Series<'a>>,
    max: f32,
    facts: Vec<Kv<'a>>,
    target: Option<Device>,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    let sub = app.sys.as_ref().map_or(String::new(), |s| format!("{} \u{B7} {}", s.computer, s.os));
    page_title(ui, &t, "Overview", &sub);
    ui.add_space(4.0);
    let mut go = None;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        let shown = |k: &str| !app.settings.hidden_cards.iter().any(|h| h == k);
        if shown("stats") {
            stats(app, ui, &t);
        }
        let cards = specs(app, &t, &shown);
        if cards.is_empty() && !shown("top") && !shown("stats") {
            ui.label(RichText::new("Every card is hidden. Turn some back on in Settings.").color(t.sub));
        }
        let w = ui.available_width() - 2.0;
        let cols = if w > 900.0 { 3 } else if w > 560.0 { 2 } else { 1 };
        let gap = 12.0;
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        let h = if app.settings.compact { 176.0 } else { 206.0 };
        for row in cards.chunks(cols) {
            let (r, base) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            for (i, c) in row.iter().enumerate() {
                let cr = Rect::from_min_size(pos2(r.left() + i as f32 * (cw + gap), r.top()), vec2(cw, h));
                if draw(ui, &t, cr, base.id.with(i), c) {
                    go = c.target;
                }
            }
        }
        if shown("top") {
            top_lists(app, ui, &t, w);
        }
        ui.add_space(4.0);
    });
    if let Some(d) = go {
        app.perf.selected = d;
        app.go(Page::Performance);
    }
}

fn stats(app: &App, ui: &mut Ui, t: &Theme) {
    let s = &app.snap;
    let gpu = s.gpus.first();
    let items = [
        kv("Uptime", duration(s.uptime)),
        kv("Processes", s.mem.processes.to_string()),
        kv("Threads", s.mem.threads.to_string()),
        kv_tip("CPU temperature", NONE, TEMP_UNAVAILABLE),
        kv("GPU temperature", opt(gpu.and_then(|g| g.temp_c), |v| format!("{v:.0} \u{B0}C"))),
        kv("CPU power", opt(s.cpu.package_w, |v| format!("{v:.0} W"))),
        kv("GPU power", opt(gpu.and_then(|g| g.power_w), |v| format!("{v:.0} W"))),
    ];
    let w = ui.available_width() - 2.0;
    let per = if w > 820.0 { 7 } else if w > 520.0 { 4 } else { 2 };
    let rows = items.len().div_ceil(per);
    let (r, base) = ui.allocate_exact_size(vec2(w, rows as f32 * 50.0 + 12.0), Sense::hover());
    card(ui.painter(), r, t);
    let cw = (r.width() - 24.0) / per as f32;
    for (i, it) in items.iter().enumerate() {
        let at = r.min + vec2(16.0 + (i % per) as f32 * cw, 7.0 + (i / per) as f32 * 50.0);
        kv_cell(ui, t, Rect::from_min_size(at, vec2(cw - 10.0, 48.0)), base.id.with(i), it, 16.0);
    }
}

fn specs<'a>(app: &'a App, t: &Theme, shown: &dyn Fn(&str) -> bool) -> Vec<CardSpec<'a>> {
    let (s, h) = (&app.snap, &app.hist);
    let mut v = Vec::new();
    if shown("cpu") {
        v.push(CardSpec {
            icon: glyph::CPU,
            title: "Processor",
            sub: short_cpu(&app.cpu_info.model),
            value: pct(s.cpu.total),
            color: t.cpu,
            series: vec![Series { data: &h.cpu, color: t.cpu }],
            max: 100.0,
            facts: vec![
                kv("Speed", opt(s.cpu.mhz, ghz)),
                kv("Power", opt(s.cpu.package_w, |v| format!("{v:.1} W"))),
                kv("Busiest core", pct(s.cpu.cores.iter().copied().fold(0.0, f32::max))),
            ],
            target: Some(Device::Cpu),
        });
    }
    if let (Some(g), true) = (s.gpus.first(), shown("gpu")) {
        v.push(CardSpec {
            icon: glyph::GPU,
            title: "Graphics",
            sub: short_gpu(&g.name),
            value: opt(g.util, pct),
            color: t.gpu,
            series: h.gpus.first().map(|h| Series { data: &h.util, color: t.gpu }).into_iter().collect(),
            max: 100.0,
            facts: vec![
                kv("Temperature", opt(g.temp_c, |v| format!("{v:.0} \u{B0}C"))),
                kv("Core clock", opt(g.core_mhz, |v| format!("{v} MHz"))),
                kv("Memory clock", opt(g.mem_mhz, |v| format!("{v} MHz"))),
            ],
            target: Some(Device::Gpu(0)),
        });
    }
    if shown("mem") {
        v.push(CardSpec {
            icon: glyph::RAM,
            title: "Memory",
            sub: format!("{} of {}", bytes(s.mem.used()), bytes(s.mem.total)),
            value: pct(s.mem.used_pct()),
            color: t.mem,
            series: vec![Series { data: &h.mem, color: t.mem }],
            max: 100.0,
            facts: vec![
                kv("Available", bytes(s.mem.available)),
                kv("Committed", bytes(s.mem.commit)),
                kv("Pressure", pressure_label(s.mem.pressure)),
            ],
            target: Some(Device::Memory),
        });
    }
    if let (Some(g), true) = (s.gpus.first(), shown("vram")) {
        v.push(CardSpec {
            icon: glyph::GPU,
            title: "Graphics memory",
            sub: format!("{} of {}", opt(g.vram_used, bytes), bytes(g.vram_total)),
            value: opt(g.vram_pct(), pct),
            color: t.vram,
            series: h.gpus.first().map(|h| Series { data: &h.vram, color: t.vram }).into_iter().collect(),
            max: 100.0,
            facts: vec![
                kv("Power", opt(g.power_w, |v| format!("{v:.0} W"))),
                kv("Power limit", opt(g.power_limit_w, |v| format!("{v:.0} W"))),
                kv("Fan", opt(g.fan_pct, |v| if v == 0 { "Stopped".into() } else { format!("{v}%") })),
            ],
            target: Some(Device::Gpu(0)),
        });
    }
    // The busiest drive and adapter represent their kind; the Performance page has them all.
    if let (Some(d), true) = (s.disks.iter().max_by_key(|d| (d.read_bps + d.write_bps, std::cmp::Reverse(d.number))), shown("disk")) {
        let hist = h.disk(d.number);
        v.push(CardSpec {
            icon: glyph::DISK,
            title: "Disk",
            sub: format!("{} {}", d.letters, d.model).trim().to_owned(),
            value: opt(d.active, pct),
            color: t.disk,
            series: hist.map(|h| Series { data: &h.active, color: t.disk }).into_iter().collect(),
            max: 100.0,
            facts: vec![
                kv("Read", rate(d.read_bps)),
                kv("Write", rate(d.write_bps)),
                kv("Free", bytes(s.volumes.iter().filter(|v| v.disk == Some(d.number)).map(|v| v.free).sum())),
            ],
            target: Some(Device::Disk(d.number)),
        });
    }
    if let (Some(n), true) = (s.nets.first().map(|f| s.nets.iter().fold(f, |a, b| if b.rx_total > a.rx_total { b } else { a })), shown("net")) {
        let hist = h.net(n.luid);
        let max = hist.map_or(0.0, |h| h.rx.max().max(h.tx.max()));
        v.push(CardSpec {
            icon: glyph::NET,
            title: "Network",
            sub: n.alias.clone(),
            value: bits(n.rx_bps + n.tx_bps),
            color: t.net,
            series: hist
                .map(|h| vec![Series { data: &h.rx, color: t.net }, Series { data: &h.tx, color: t.disk }])
                .unwrap_or_default(),
            max: nice_max(max, 12_500.0),
            facts: vec![
                kv("Download", bits(n.rx_bps)),
                kv("Upload", bits(n.tx_bps)),
                kv("Link", opt(n.link_bps, bit_rate)),
            ],
            target: Some(Device::Net(n.luid)),
        });
    }
    v
}

fn draw(ui: &Ui, t: &Theme, r: Rect, id: Id, c: &CardSpec) -> bool {
    let resp = ui.interact(r, id, Sense::click());
    let k = ui.ctx().animate_bool_with_time(id, resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect(r, 10, t.card, Stroke::new(1.0_f32, t.stroke.lerp_to_gamma(c.color, k * 0.6)), StrokeKind::Inside);
    let i = r.shrink2(vec2(16.0, 12.0));
    p.text(pos2(i.left() + 8.0, i.top() + 11.0), Align2::CENTER_CENTER, c.icon, icon(15.0), c.color);
    let head = Rect::from_min_max(pos2(i.left() + 26.0, i.top()), pos2(i.right(), i.top() + 22.0));
    text(p, head, c.title, bold(13.0), t.text, Align::Min);
    text(p, line(i, 26.0, 32.0), &c.value, bold(25.0), t.text, Align::Min);
    text(p, line(i, 57.0, 18.0), &c.sub, body(12.0), t.sub, Align::Min);

    let facts_top = i.bottom() - 36.0;
    let ch = Rect::from_min_max(pos2(r.left() + 1.0, i.top() + 80.0), pos2(r.right() - 1.0, facts_top - 6.0));
    chart(&p.with_clip_rect(ch), ch, t, &c.series, c.max, false);
    p.hline(ch.x_range(), p.round_to_pixel_center(ch.bottom()), Stroke::new(1.0_f32, t.stroke));
    let fw = i.width() / c.facts.len().max(1) as f32;
    for (n, f) in c.facts.iter().enumerate() {
        let fr = Rect::from_min_size(pos2(i.left() + n as f32 * fw, facts_top), vec2(fw - 6.0, 38.0));
        text(p, line(fr, 2.0, 16.0), f.k, body(11.5), t.sub, Align::Min);
        text(p, line(fr, 18.0, 18.0), &f.v, bold(13.0), if f.v == NONE { t.weak } else { t.text }, Align::Min);
    }
    resp.clicked()
}

fn top_lists(app: &mut App, ui: &mut Ui, t: &Theme, w: f32) {
    const N: usize = 5;
    let gap = 12.0;
    let cw = (w - gap) / 2.0;
    let (r, base) = ui.allocate_exact_size(vec2(w, 46.0 + N as f32 * 28.0), Sense::hover());
    // Processes of the same program are added up, as they are on the Processes page.
    let groups = super::processes::totals_by_app(&app.snap.procs);
    for (k, title) in ["Most processor use", "Most memory use"].iter().enumerate() {
        let c = Rect::from_min_size(pos2(r.left() + k as f32 * (cw + gap), r.top()), vec2(cw, r.height()));
        card(ui.painter(), c, t);
        let i = c.shrink2(vec2(16.0, 10.0));
        text(ui.painter(), line(i, 0.0, 22.0), title, bold(13.0), t.text, Align::Min);
        let mut v: Vec<_> = groups.iter().collect();
        let n = N.min(v.len());
        if n == 0 {
            continue;
        }
        let ord = |a: &&_, b: &&_| -> std::cmp::Ordering {
            let (a, b): (&super::processes::AppTotal, &super::processes::AppTotal) = (a, b);
            if k == 0 { b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem)) } else { b.mem.cmp(&a.mem) }
        };
        v.select_nth_unstable_by(n - 1, ord);
        v.truncate(n);
        v.sort_by(ord);
        for (j, g) in v.iter().enumerate() {
            let row = line(i, 28.0 + j as f32 * 28.0, 28.0);
            let resp = ui.interact(row.expand2(vec2(8.0, 0.0)), base.id.with((k, j)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(row.expand2(vec2(8.0, 0.0)), 6, t.hover);
            }
            app.want_meta(&g.info.path);
            app.icons.paint(ui.painter(), pos2(row.left() + ICON / 2.0, row.center().y), &g.info.path, t);
            let name = app.icons.description(&g.info.path).unwrap_or(&g.info.name);
            let nr = Rect::from_min_max(pos2(row.left() + 26.0, row.top()), pos2(row.right() - 76.0, row.bottom()));
            let nw = text(ui.painter(), nr, name, body(13.0), t.text, Align::Min);
            if g.count > 1 {
                let cr = Rect::from_min_max(pos2(nr.left() + nw + 6.0, nr.top()), nr.max);
                text(ui.painter(), cr, &format!("({})", g.count), body(12.0), t.weak, Align::Min);
            }
            let val = if k == 0 { pct(g.cpu) } else { bytes(g.mem) };
            let vr = Rect::from_min_max(pos2(row.right() - 72.0, row.top()), row.max);
            text(ui.painter(), vr, &val, body(13.0), t.text, Align::Max);
            if resp.clicked() {
                app.procs.search = g.info.name.clone();
                app.procs.dirty = true;
                app.go(Page::Processes);
            }
        }
    }
}

pub fn pressure_label(p: Pressure) -> &'static str {
    match p {
        Pressure::Low => "Low",
        Pressure::Moderate => "Moderate",
        Pressure::High => "High",
    }
}

pub fn short_cpu(m: &str) -> String {
    let m = m.trim();
    m.find("-Core").and_then(|i| m[..i].rfind(' ')).map_or(m, |i| &m[..i]).to_owned()
}

pub fn short_gpu(m: &str) -> String {
    m.trim_start_matches("NVIDIA ").to_owned()
}
