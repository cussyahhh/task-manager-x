use super::overview::{pressure_label, short_cpu, short_gpu};
use super::*;
use crate::app::App;
use crate::monitoring::history::Ring;
use crate::system::cpu::TEMP_UNAVAILABLE;
use crate::system::gpu::HOTSPOT_UNAVAILABLE;
use crate::system::memory::installed_bytes;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Device {
    #[default]
    Cpu,
    Memory,
    Gpu(usize),
    Disk(u32),
    Net(u64),
}

#[derive(Default)]
pub struct State {
    pub selected: Device,
    pub all_cores: bool,
}

struct Item<'a> {
    dev: Device,
    title: String,
    sub: String,
    value: String,
    color: Color32,
    ring: Option<&'a Ring>,
    max: f32,
}

fn items<'a>(app: &'a App, t: &Theme) -> Vec<Item<'a>> {
    let (s, h) = (&app.snap, &app.hist);
    let mut v = vec![
        Item {
            dev: Device::Cpu,
            title: "Processor".into(),
            sub: opt(s.cpu.mhz, ghz),
            value: pct(s.cpu.total),
            color: t.cpu,
            ring: Some(&h.cpu),
            max: 100.0,
        },
        Item {
            dev: Device::Memory,
            title: "Memory".into(),
            sub: format!("{} of {}", bytes(s.mem.used()), bytes(s.mem.total)),
            value: pct(s.mem.used_pct()),
            color: t.mem,
            ring: Some(&h.mem),
            max: 100.0,
        },
    ];
    for (i, g) in s.gpus.iter().enumerate() {
        v.push(Item {
            dev: Device::Gpu(i),
            title: format!("GPU {i}"),
            sub: short_gpu(&g.name),
            value: opt(g.util, pct),
            color: t.gpu,
            ring: h.gpus.get(i).map(|h| &h.util),
            max: 100.0,
        });
    }
    for d in &s.disks {
        v.push(Item {
            dev: Device::Disk(d.number),
            title: if d.letters.is_empty() { format!("Disk {}", d.number) } else { format!("Disk {} ({})", d.number, d.letters) },
            sub: d.kind.into(),
            value: opt(d.active, pct),
            color: t.disk,
            ring: h.disk(d.number).map(|h| &h.active),
            max: 100.0,
        });
    }
    for n in &s.nets {
        let ring = h.net(n.luid).map(|h| &h.rx);
        v.push(Item {
            dev: Device::Net(n.luid),
            title: n.alias.clone(),
            sub: n.kind.into(),
            value: bits(n.rx_bps + n.tx_bps),
            color: t.net,
            max: nice_max(ring.map_or(0.0, |r| r.max()), 12_500.0),
            ring,
        });
    }
    v
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    page_title(ui, &t, "Performance", "");
    ui.add_space(4.0);
    let area = ui.available_rect_before_wrap();
    let (left, right) = area.split_left_right_at_x(area.left() + if area.width() > 760.0 { 236.0 } else { 176.0 });
    let right = Rect::from_min_max(right.min + vec2(18.0, 0.0), right.max);
    let mut selected = app.perf.selected;
    let list = items(app, &t);
    // A drive or adapter can be unplugged while selected.
    if !list.iter().any(|i| i.dev == selected) && !app.snap.gpus.is_empty() {
        selected = Device::Cpu;
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(left).id_salt("devices"));
    ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for it in &list {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 4.0, 60.0), Sense::click());
            let on = it.dev == selected;
            let p = ui.painter();
            if on {
                p.rect(r, 8, t.raised, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
            } else if resp.hovered() {
                p.rect_filled(r, 8, t.hover);
            }
            let c = Rect::from_min_size(r.min + vec2(9.0, 10.0), vec2(58.0, 40.0));
            p.rect(c, 5, t.card, Stroke::new(1.0_f32, it.color.gamma_multiply(0.45)), StrokeKind::Inside);
            if let Some(ring) = it.ring {
                let c = c.shrink(1.0);
                chart(&p.with_clip_rect(c), c, &t, &[Series { data: ring, color: it.color }], it.max, false);
            }
            let x = Rect::from_min_max(pos2(c.right() + 11.0, r.top()), r.max - vec2(8.0, 0.0));
            text(p, line(x, 8.0, 16.0), &it.title, bold(13.0), t.text, Align::Min);
            text(p, line(x, 23.0, 15.0), &it.sub, body(11.5), t.sub, Align::Min);
            text(p, line(x, 38.0, 15.0), &it.value, body(12.0), t.text, Align::Min);
            if resp.clicked() {
                selected = it.dev;
            }
        }
    });
    drop(list);
    app.perf.selected = selected;
    let mut child = ui.new_child(UiBuilder::new().max_rect(right).id_salt("detail"));
    ScrollArea::vertical().id_salt(format!("{selected:?}")).auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width(right.width() - 8.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        match selected {
            Device::Cpu => cpu(app, ui, &t),
            Device::Memory => memory(app, ui, &t),
            Device::Gpu(i) => gpu(app, ui, &t, i),
            Device::Disk(n) => disk(app, ui, &t, n),
            Device::Net(l) => net(app, ui, &t, l),
        }
    });
}

fn header(ui: &mut Ui, t: &Theme, title: &str, model: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let w = text(ui.painter(), r, title, bold(17.0), t.text, Align::Min);
    let m = Rect::from_min_max(pos2(r.left() + w + 16.0, r.top()), r.max);
    text(ui.painter(), m, model, body(13.0), t.sub, Align::Max);
}

/// A titled chart with its scale and time span labelled.
#[allow(clippy::too_many_arguments)]
fn big_chart(app: &App, ui: &mut Ui, t: &Theme, title: &str, series: &[Series], max: f32, top: &str, h: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + 36.0), Sense::hover());
    let p = ui.painter();
    text(p, line(r, 0.0, 18.0), title, body(12.0), t.sub, Align::Min);
    text(p, line(r, 0.0, 18.0), top, body(12.0), t.sub, Align::Max);
    framed_chart(p, line(r, 19.0, h), t, series, max);
    let s = app.settings.history_secs;
    let span = if s < 120 { format!("{s} seconds") } else { format!("{} minutes", s / 60) };
    text(p, line(r, h + 19.0, 17.0), &span, body(11.5), t.weak, Align::Min);
    text(p, line(r, h + 19.0, 17.0), "Now", body(11.5), t.weak, Align::Max);
}

fn chart_h(ui: &Ui, share: f32) -> f32 {
    (ui.clip_rect().height() * share).clamp(110.0, 420.0)
}

fn cpu(app: &mut App, ui: &mut Ui, t: &Theme) {
    let model = short_cpu(&app.cpu_info.model);
    header(ui, t, "Processor", &model);
    let now = usize::from(app.perf.all_cores);
    if let Some(i) = segmented(ui, t, &["Overall", "Logical processors"], now) {
        app.perf.all_cores = i == 1;
    }
    let h = chart_h(ui, 0.42);
    if app.perf.all_cores {
        cores(app, ui, t, h + 36.0);
    } else {
        big_chart(app, ui, t, "Use", &[Series { data: &app.hist.cpu, color: t.cpu }], 100.0, "100%", h);
    }
    let (s, i) = (&app.snap, &app.cpu_info);
    kv_grid(
        ui,
        t,
        &[
            kv("Use", pct(s.cpu.total)),
            kv_tip("Speed", opt(s.cpu.mhz, ghz), "Average across all cores, from Windows' processor performance counter"),
            kv_tip(
                "Package power",
                opt(s.cpu.package_w, |v| format!("{v:.1} W")),
                "Measured by the processor itself and reported through Windows' energy meter",
            ),
            kv_tip("Temperature", NONE, TEMP_UNAVAILABLE),
            kv("Kernel time", pct(s.cpu.kernel)),
            kv("Processes", s.mem.processes.to_string()),
            kv("Threads", s.mem.threads.to_string()),
            kv("Handles", s.mem.handles.to_string()),
            kv("Uptime", duration(s.uptime)),
            kv("Base speed", ghz(i.base_mhz as f32)),
            kv("Cores", i.physical.to_string()),
            kv("Logical processors", i.logical.to_string()),
            kv("L1 cache", cache(i, 1)),
            kv("L2 cache", cache(i, 2)),
            kv("L3 cache", cache(i, 3)),
            kv("Virtualization", opt(i.virtualization, |v| if v { "Enabled".into() } else { "Disabled".into() })),
        ],
    );
}

fn cache(i: &crate::system::cpu::CpuInfo, level: u8) -> String {
    opt(i.caches.iter().find(|c| c.0 == level), |c| bytes(c.1))
}

fn cores(app: &App, ui: &mut Ui, t: &Theme, h: f32) {
    let n = app.hist.cores.len();
    if n == 0 {
        return;
    }
    // As square a grid as the count allows: 16 threads make 4 x 4.
    let cols = (1..=n).rev().find(|c| n.is_multiple_of(*c) && *c * *c <= n * 2).unwrap_or(n).max((n as f32).sqrt() as usize);
    let rows = n.div_ceil(cols);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let gap = 6.0;
    let (cw, ch) = ((r.width() - gap * (cols - 1) as f32) / cols as f32, (r.height() - gap * (rows - 1) as f32) / rows as f32);
    for (i, ring) in app.hist.cores.iter().enumerate() {
        let c = Rect::from_min_size(r.min + vec2((i % cols) as f32 * (cw + gap), (i / cols) as f32 * (ch + gap)), vec2(cw, ch));
        let p = ui.painter();
        p.rect(c, 6, t.card, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
        let q = c.shrink(1.0);
        chart(&p.with_clip_rect(q), q, t, &[Series { data: ring, color: t.cpu }], 100.0, false);
        let l = c.shrink2(vec2(8.0, 0.0));
        text(p, line(l, 4.0, 16.0), &format!("CPU {i}"), body(11.0), t.weak, Align::Min);
        text(p, line(l, 4.0, 16.0), &pct(ring.last().unwrap_or(0.0)), body(11.5), t.text, Align::Max);
    }
}

fn memory(app: &mut App, ui: &mut Ui, t: &Theme) {
    let model = app.sys.as_ref().and_then(|s| {
        let m = s.modules.first()?;
        Some(format!("{} {}{}", bytes(s.modules.iter().map(|m| m.bytes).sum()), m.kind, m.mts.map_or(String::new(), |v| format!("-{v}"))))
    });
    header(ui, t, "Memory", &model.unwrap_or_default());
    let m = &app.snap.mem;
    let h = chart_h(ui, 0.3);
    big_chart(app, ui, t, "Physical memory in use", &[Series { data: &app.hist.mem, color: t.mem }], 100.0, &bytes(m.total), h);

    // Composition of physical memory.
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    let p = ui.painter();
    text(p, line(r, 0.0, 18.0), "What physical memory holds", body(12.0), t.sub, Align::Min);
    let b = line(r, 20.0, 14.0);
    let total = m.total.max(1) as f32;
    let modified = m.modified.unwrap_or(0);
    let standby = m.cached.unwrap_or(0).saturating_sub(modified);
    let free = m.available.saturating_sub(standby);
    let used = m.total.saturating_sub(modified + standby + free);
    let parts = [
        ("In use", used, t.mem),
        ("Modified", modified, t.warn),
        ("Cached", standby, t.mem.gamma_multiply(0.42)),
        ("Free", free, t.raised),
    ];
    let mut x = b.left();
    let mut lx = b.left();
    for (name, v, c) in parts {
        let w = b.width() * v as f32 / total;
        p.rect_filled(Rect::from_min_size(pos2(x, b.top()), vec2((w - 2.0).max(1.0), b.height())), 3, c);
        x += w;
        p.rect_filled(Rect::from_min_size(pos2(lx, r.top() + 43.0), vec2(9.0, 9.0)), 2, c);
        let lr = Rect::from_min_max(pos2(lx + 14.0, r.top() + 38.0), pos2(r.right(), r.top() + 57.0));
        lx += 32.0 + text(p, lr, &format!("{name} {}", bytes(v)), body(12.0), t.sub, Align::Min);
    }

    big_chart(app, ui, t, "Committed memory", &[Series { data: &app.hist.commit, color: t.vram }], 100.0, &bytes(m.commit_limit), h * 0.6);
    let reserved = installed_bytes().map(|i| i.saturating_sub(m.total));
    kv_grid(
        ui,
        t,
        &[
            kv("In use", format!("{} ({})", bytes(m.used()), pct(m.used_pct()))),
            kv("Available", bytes(m.available)),
            kv("Installed", opt(installed_bytes(), bytes)),
            kv_tip(
                "Pressure",
                pressure_label(m.pressure),
                "High when Windows signals low memory, less than 5% is available or 95% of the commit limit is used. \
                 Moderate below 15% available or above 85% committed.",
            ),
            kv_tip(
                "Committed",
                format!("{} ({})", bytes(m.commit), pct(m.commit_pct())),
                "Memory promised to programs, held in RAM or the page file. It is not the same as RAM in use.",
            ),
            kv_tip("Commit limit", bytes(m.commit_limit), "RAM plus the current page file size"),
            kv("Commit peak", bytes(m.commit_peak)),
            kv_tip("Cached", opt(m.cached, bytes), "Recently used data kept in RAM. Windows frees it whenever a program needs space."),
            kv("Paged pool", bytes(m.paged_pool)),
            kv("Non-paged pool", bytes(m.nonpaged_pool)),
            kv_tip("Hard faults", opt(m.hard_faults, |v| format!("{v:.0}/s")), "Pages read back from disk. A high steady rate means RAM is short."),
            kv("Hardware reserved", opt(reserved, bytes)),
        ],
    );
}

fn gpu(app: &mut App, ui: &mut Ui, t: &Theme, i: usize) {
    let Some(g) = app.snap.gpus.get(i) else { return };
    header(ui, t, &format!("GPU {i}"), &g.name);
    let Some(h) = app.hist.gpus.get(i) else { return };
    let ch = chart_h(ui, 0.26);
    let w = ui.available_width();
    let pair = w > 560.0;
    let mut two = |a: (&str, &Ring, Color32, f32, String), b: (&str, &Ring, Color32, f32, String), ch: f32| {
        let one = |ui: &mut Ui, c: (&str, &Ring, Color32, f32, String)| {
            big_chart(app, ui, t, c.0, &[Series { data: c.1, color: c.2 }], c.3, &c.4, ch);
        };
        if pair {
            ui.columns(2, |u| {
                one(&mut u[0], a);
                one(&mut u[1], b);
            });
        } else {
            one(ui, a);
            one(ui, b);
        }
    };
    two(
        ("Use", &h.util, t.gpu, 100.0, "100%".into()),
        ("Dedicated memory", &h.vram, t.vram, 100.0, bytes(g.vram_total)),
        ch,
    );
    if g.temp_c.is_some() || g.power_w.is_some() {
        let limit = g.power_limit_w.unwrap_or(400.0);
        two(
            ("Temperature", &h.temp, t.disk, 100.0, "100 \u{B0}C".into()),
            ("Power", &h.power, t.net, limit, format!("{limit:.0} W")),
            ch * 0.62,
        );
    }
    let nv = "The driver does not report this for this GPU.";
    let mut v = vec![
        kv("Use", opt(g.util, pct)),
        kv("Dedicated memory", format!("{} / {}", opt(g.vram_used, bytes), bytes(g.vram_total))),
        kv_tip(
            "Shared memory",
            format!("{} / {}", opt(g.shared_used, bytes), bytes(g.shared_total)),
            "System RAM the GPU can borrow when its own memory runs out",
        ),
        kv_tip("Temperature", opt(g.temp_c, |v| format!("{v:.0} \u{B0}C")), nv),
        kv_tip("Hotspot temperature", NONE, if g.nvidia { HOTSPOT_UNAVAILABLE } else { nv }),
        kv_tip("Power", opt(g.power_w, |v| format!("{v:.1} W")), nv),
        kv_tip("Power limit", opt(g.power_limit_w, |v| format!("{v:.0} W")), nv),
        kv_tip("Core clock", opt(g.core_mhz, |v| format!("{v} MHz")), nv),
        kv_tip("Maximum core clock", opt(g.core_max_mhz, |v| format!("{v} MHz")), nv),
        kv_tip("Memory clock", opt(g.mem_mhz, |v| format!("{v} MHz")), nv),
        kv_tip(
            "Fan",
            match (g.fan_pct, g.fan_rpm) {
                (Some(0), _) => "Stopped".into(),
                (Some(p), Some(r)) => format!("{p}% ({r} RPM)"),
                (p, _) => opt(p, |p| format!("{p}%")),
            },
            nv,
        ),
        kv_tip("Performance state", opt(g.pstate, |v| format!("P{v}")), "P0 is full speed. Higher numbers save power."),
        kv_tip("PCIe link", opt(g.pcie, |(g, w)| format!("Gen {g} x{w}")), "Drops to a slower generation when idle"),
    ];
    v.extend(g.engines.iter().take(5).map(|(n, u)| kv(n, pct(*u))));
    if let Some(d) = &g.driver {
        v.push(kv("Driver", d.clone()));
    }
    kv_grid(ui, t, &v);
}

fn disk(app: &mut App, ui: &mut Ui, t: &Theme, number: u32) {
    let Some(d) = app.snap.disks.iter().find(|d| d.number == number) else { return };
    header(ui, t, &format!("Disk {number}"), &d.model);
    let Some(h) = app.hist.disk(number) else { return };
    let ch = chart_h(ui, 0.27);
    big_chart(app, ui, t, "Active time", &[Series { data: &h.active, color: t.disk }], 100.0, "100%", ch);
    let max = nice_max(h.read.max().max(h.write.max()), 1_048_576.0);
    legend(ui, t, &[("Read", t.cpu), ("Write", t.disk)]);
    let s = [Series { data: &h.read, color: t.cpu }, Series { data: &h.write, color: t.disk }];
    big_chart(app, ui, t, "Throughput", &s, max, &rate(max as u64), ch * 0.8);
    kv_grid(
        ui,
        t,
        &[
            kv("Active time", opt(d.active, pct)),
            kv("Read", rate(d.read_bps)),
            kv("Write", rate(d.write_bps)),
            kv("Capacity", bytes(d.capacity)),
            kv("Type", d.kind),
        ],
    );
    for v in app.snap.volumes.iter().filter(|v| v.disk == Some(number)) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
        let p = ui.painter();
        let name = if v.label.is_empty() { format!("{} {}", v.letter, v.fs) } else { format!("{} {} ({})", v.letter, v.label, v.fs) };
        text(p, line(r, 2.0, 20.0), &name, bold(13.0), t.text, Align::Min);
        let free = format!("{} free of {}", bytes(v.free), bytes(v.total));
        text(p, line(r, 2.0, 20.0), &free, body(12.5), t.sub, Align::Max);
        let used = 1.0 - v.free as f32 / v.total.max(1) as f32;
        bar(p, line(r, 28.0, 7.0), t, used, if used > 0.93 { t.bad } else { t.disk });
    }
}

fn legend(ui: &mut Ui, t: &Theme, items: &[(&str, Color32)]) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let mut x = r.left();
    for (n, c) in items {
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(9.0, 9.0)), 2, *c);
        let l = Rect::from_min_max(pos2(x + 14.0, r.top() - 1.0), r.max + vec2(0.0, 2.0));
        x += 30.0 + text(ui.painter(), l, n, body(12.0), t.sub, Align::Min);
    }
}

fn net(app: &mut App, ui: &mut Ui, t: &Theme, luid: u64) {
    let Some(n) = app.snap.nets.iter().find(|n| n.luid == luid) else { return };
    header(ui, t, &n.alias, &n.description);
    let Some(h) = app.hist.net(luid) else { return };
    let max = nice_max(h.rx.max().max(h.tx.max()), 12_500.0);
    legend(ui, t, &[("Download", t.net), ("Upload", t.disk)]);
    let s = [Series { data: &h.rx, color: t.net }, Series { data: &h.tx, color: t.disk }];
    big_chart(app, ui, t, "Throughput", &s, max, &bits(max as u64), chart_h(ui, 0.42));
    kv_grid(
        ui,
        t,
        &[
            kv("Download", bits(n.rx_bps)),
            kv("Upload", bits(n.tx_bps)),
            kv_tip("Total downloaded", bytes(n.rx_total), "Since the adapter last connected"),
            kv_tip("Total uploaded", bytes(n.tx_total), "Since the adapter last connected"),
            kv("Link speed", opt(n.link_bps, bit_rate)),
            kv("Type", n.kind),
        ],
    );
}
