use super::*;
use crate::app::App;

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    ui.horizontal(|ui| {
        let w = ui.available_width() - 90.0;
        ui.allocate_ui(vec2(w, 34.0), |ui| page_title(ui, &t, "System information", ""));
        if button(ui, &t, "Copy all", Kind::Normal, app.sys.is_some()).clicked() {
            let s = sections(app)
                .iter()
                .map(|(h, _, rows)| {
                    let r: String = rows.iter().map(|(k, v)| format!("  {k}: {v}\n")).collect();
                    format!("{h}\n{r}")
                })
                .collect::<Vec<_>>()
                .join("\n");
            ui.ctx().copy_text(s);
            app.toast("Copied system information".into(), false, false);
        }
    });
    ui.add_space(4.0);
    let secs = sections(app);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let w = ui.available_width() - 4.0;
        let cols = if w > 760.0 { 2 } else { 1 };
        let gap = 12.0;
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        let top = ui.cursor().min;
        // Each card goes into whichever column is shorter.
        let mut y = vec![0.0f32; cols];
        for (title, g, rows) in &secs {
            let c = (0..cols).min_by(|a, b| y[*a].total_cmp(&y[*b])).unwrap();
            let h = 50.0 + rows.len() as f32 * 26.0;
            let r = Rect::from_min_size(top + vec2(c as f32 * (cw + gap), y[c]), vec2(cw, h));
            y[c] += h + gap;
            let p = ui.painter();
            card(p, r, &t);
            let i = r.shrink2(vec2(16.0, 10.0));
            p.text(pos2(i.left() + 8.0, i.top() + 11.0), Align2::CENTER_CENTER, g, icon(15.0), t.accent);
            let head = Rect::from_min_max(pos2(i.left() + 26.0, i.top()), pos2(i.right(), i.top() + 22.0));
            text(p, head, title, bold(13.5), t.text, Align::Min);
            for (n, (k, v)) in rows.iter().enumerate() {
                let row = line(i, 30.0 + n as f32 * 26.0, 26.0);
                let kw = (cw * 0.34).min(170.0);
                text(p, Rect::from_min_size(row.min, vec2(kw - 8.0, 26.0)), k, body(12.5), t.sub, Align::Min);
                text(p, Rect::from_min_max(pos2(row.left() + kw, row.top()), row.max), v, body(13.0), t.text, Align::Min);
            }
        }
        ui.allocate_space(vec2(w, y.iter().copied().fold(0.0, f32::max)));
    });
}

type Section = (&'static str, &'static str, Vec<(String, String)>);

fn sections(app: &App) -> Vec<Section> {
    let s = app.sys.as_deref().cloned().unwrap_or_default();
    let (snap, c) = (&app.snap, &app.cpu_info);
    let row = |k: &str, v: String| (k.to_owned(), if v.trim().is_empty() { NONE.to_owned() } else { v });
    let mut out: Vec<Section> = vec![
        (
            "Windows",
            glyph::SYSTEM,
            vec![
                row("Edition", s.os.clone()),
                row("Version", s.os_version.clone()),
                row("Computer name", s.computer.clone()),
                row("Architecture", s.arch.into()),
                row("Uptime", duration(snap.uptime)),
            ],
        ),
        (
            "Processor",
            glyph::CPU,
            vec![
                row("Model", c.model.trim().into()),
                row("Cores", format!("{} cores, {} logical processors", c.physical, c.logical)),
                row("Base speed", ghz(c.base_mhz as f32)),
                row("Cache", c.caches.iter().map(|(l, b)| format!("L{l} {}", bytes(*b))).collect::<Vec<_>>().join(", ")),
            ],
        ),
        (
            "Motherboard",
            glyph::SERVICES,
            vec![
                row("Maker", s.board_maker.clone()),
                row("Model", s.board.clone()),
                row("BIOS", s.bios.clone()),
                row("BIOS date", s.bios_date.clone()),
            ],
        ),
    ];
    let speed = s.modules.iter().filter_map(|m| m.mts).min();
    let mut mem = vec![
        row("Installed", bytes(s.modules.iter().map(|m| m.bytes).sum::<u64>().max(snap.mem.total))),
        row("Speed", opt(speed, |v| format!("{v} MT/s"))),
        row("Slots used", format!("{} of {}", s.modules.len(), s.slots)),
    ];
    mem.extend(s.modules.iter().map(|m| row(&m.slot, format!("{} {} {} {}", bytes(m.bytes), m.kind, m.maker, m.part))));
    out.push(("Memory", glyph::RAM, mem));
    out.push((
        "Graphics",
        glyph::GPU,
        snap.gpus
            .iter()
            .flat_map(|g| {
                let mut v = vec![row("Model", g.name.clone()), row("Dedicated memory", bytes(g.vram_total))];
                v.extend(g.driver.iter().map(|d| row("Driver", d.clone())));
                v
            })
            .collect(),
    ));
    let mut st: Vec<_> = snap
        .disks
        .iter()
        .map(|d| row(&format!("Disk {}", d.number), format!("{}, {} {}", d.model, bytes(d.capacity), d.kind)))
        .collect();
    st.extend(snap.volumes.iter().map(|v| {
        let d = if v.total > 0 { format!("{} free of {}, {}", bytes(v.free), bytes(v.total), v.fs) } else { format!("{} drive", v.kind) };
        row(&format!("Drive {}", v.letter), d)
    }));
    out.push(("Storage", glyph::DISK, st));
    out.push((
        "Network",
        glyph::NET,
        snap.nets.iter().map(|n| row(&n.alias, format!("{}, {}", n.description, opt(n.link_bps, bit_rate)))).collect(),
    ));
    out
}
