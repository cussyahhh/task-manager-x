//! Shared widgets. Pages live in their own modules.

pub mod overview;
pub mod performance;
pub mod processes;
pub mod services;
pub mod settings;
pub mod sidebar;
pub mod startup;
pub mod system_info;
pub mod table;

use crate::monitoring::history::Ring;
use crate::theme::{Theme, body, bold, glyph, icon};
use egui::emath::GuiRounding;
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::text::{LayoutJob, TextWrapping};
use egui::*;

// ---- number formatting -----------------------------------------------------------------------

pub fn bytes(v: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut x = v as f64;
    let mut i = 0;
    while x >= 1000.0 && i < 5 {
        x /= 1024.0;
        i += 1;
    }
    match i {
        0 => format!("{v} B"),
        _ if x < 10.0 => format!("{x:.2} {}", U[i]),
        _ if x < 100.0 => format!("{x:.1} {}", U[i]),
        _ => format!("{x:.0} {}", U[i]),
    }
}

pub fn rate(v: u64) -> String {
    if v < 1024 { "0 KB/s".into() } else { format!("{}/s", bytes(v)) }
}

/// Network speeds are shown in bits, like link speeds and internet plans. Takes bytes per second.
pub fn bits(v: u64) -> String {
    bit_rate(v.saturating_mul(8))
}

pub fn bit_rate(b: u64) -> String {
    let b = b as f64;
    match b {
        _ if b < 1e3 => "0 Kbps".into(),
        _ if b < 1e6 => format!("{:.0} Kbps", b / 1e3),
        _ if b < 1e7 => format!("{:.2} Mbps", b / 1e6),
        _ if b < 1e9 => format!("{:.0} Mbps", b / 1e6),
        _ => format!("{:.2} Gbps", b / 1e9).replace(".00", ""),
    }
}

pub fn pct(v: f32) -> String {
    if v < 0.05 { "0%".into() } else if v < 10.0 { format!("{v:.1}%") } else { format!("{v:.0}%") }
}

pub fn ghz(mhz: f32) -> String {
    format!("{:.2} GHz", mhz / 1000.0)
}

pub fn duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    let (days, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if days > 0 { format!("{days}d {h}h {m}m") } else { format!("{h}h {m:02}m") }
}

/// The placeholder for readings the system does not provide.
pub const NONE: &str = "\u{2014}";

pub fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> String) -> String {
    v.map_or_else(|| NONE.into(), f)
}

// ---- painting --------------------------------------------------------------------------------

pub fn card(p: &Painter, r: Rect, t: &Theme) {
    p.rect(r, 10, t.card, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
}

/// One line of text that ends in an ellipsis when it does not fit. Returns the drawn width.
pub fn text(p: &Painter, r: Rect, s: &str, font: FontId, color: Color32, align: Align) -> f32 {
    if s.is_empty() || r.width() < 4.0 {
        return 0.0;
    }
    let mut job = LayoutJob::simple_singleline(s.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: r.width(), max_rows: 1, break_anywhere: true, ..Default::default() };
    let g = p.layout_job(job);
    let x = match align {
        Align::Min => r.left(),
        Align::Center => r.center().x - g.size().x / 2.0,
        Align::Max => r.right() - g.size().x,
    };
    let w = g.size().x;
    let at = pos2(x, r.center().y - g.size().y / 2.0).round_to_pixels(p.pixels_per_point());
    p.galley(at, g, color);
    w
}

pub fn line(r: Rect, y: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(r.left(), r.top() + y), vec2(r.width(), h))
}

pub struct Series<'a> {
    pub data: &'a Ring,
    pub color: Color32,
}

/// Area chart with the newest sample at the right edge.
pub fn chart(p: &Painter, r: Rect, t: &Theme, series: &[Series], max: f32, grid: bool) {
    if grid {
        let c = t.stroke.gamma_multiply(0.75);
        for i in 1..4 {
            p.hline(r.x_range(), p.round_to_pixel_center(r.top() + r.height() * i as f32 / 4.0), Stroke::new(1.0_f32, c));
        }
        for i in 1..6 {
            p.vline(p.round_to_pixel_center(r.left() + r.width() * i as f32 / 6.0), r.y_range(), Stroke::new(1.0_f32, c));
        }
    }
    let max = max.max(1e-6);
    for s in series {
        let n = s.data.len();
        if n < 2 {
            continue;
        }
        let step = r.width() / (s.data.capacity() - 1) as f32;
        let x0 = r.right() - step * (n - 1) as f32;
        let pts: Vec<Pos2> = s
            .data
            .iter()
            .enumerate()
            .map(|(i, v)| pos2(x0 + i as f32 * step, r.bottom() - (v / max).clamp(0.0, 1.0) * (r.height() - 1.5)))
            .collect();
        let mut m = Mesh::default();
        m.vertices.reserve(n * 2);
        m.indices.reserve(n * 6);
        let (hi, lo) = (s.color.gamma_multiply(0.26), s.color.gamma_multiply(0.05));
        for (i, q) in pts.iter().enumerate() {
            let k = ((r.bottom() - q.y) / r.height()).clamp(0.0, 1.0);
            m.vertices.push(Vertex { pos: *q, uv: WHITE_UV, color: lo.lerp_to_gamma(hi, k) });
            m.vertices.push(Vertex { pos: pos2(q.x, r.bottom()), uv: WHITE_UV, color: lo });
            if i > 0 {
                let b = i as u32 * 2;
                m.add_triangle(b - 2, b - 1, b);
                m.add_triangle(b - 1, b, b + 1);
            }
        }
        p.add(Shape::mesh(m));
        p.add(Shape::line(pts, Stroke::new(1.5_f32, s.color)));
    }
}

/// A chart in its own rounded frame.
pub fn framed_chart(p: &Painter, r: Rect, t: &Theme, series: &[Series], max: f32) {
    p.rect(r, 8, t.card, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
    chart(&p.with_clip_rect(r.shrink(1.0)), r.shrink(1.0), t, series, max, true);
}

pub fn bar(p: &Painter, r: Rect, t: &Theme, frac: f32, color: Color32) {
    let rad = r.height() / 2.0;
    p.rect_filled(r, rad, t.raised);
    let w = r.width() * frac.clamp(0.0, 1.0);
    if w > 0.5 {
        p.rect_filled(Rect::from_min_size(r.min, vec2(w.max(r.height()), r.height())), rad, color);
    }
}

/// Rounds a peak up to a tidy axis maximum so the scale doesn't jump on every sample.
pub fn nice_max(v: f32, floor: f32) -> f32 {
    let v = v.max(floor);
    let mag = 10f32.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|m| *m >= v).unwrap_or(v)
}

// ---- controls --------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
}

pub fn button(ui: &mut Ui, t: &Theme, label: &str, kind: Kind, enabled: bool) -> Response {
    wide_button(ui, t, label, kind, enabled, 0.0)
}

/// A button that keeps at least `min_w`, so a changing label doesn't move its neighbours.
pub fn wide_button(ui: &mut Ui, t: &Theme, label: &str, kind: Kind, enabled: bool, min_w: f32) -> Response {
    let (fill, color, stroke) = match kind {
        Kind::Normal => (t.raised, t.text, t.stroke),
        Kind::Primary => (t.accent, t.on_accent, t.accent),
        Kind::Danger => (t.bad, if t.dark { t.on_accent } else { Color32::WHITE }, t.bad),
    };
    let b = Button::new(RichText::new(label).color(color).font(if kind == Kind::Normal { body(13.0) } else { bold(13.0) }))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(6)
        .min_size(vec2(min_w, 0.0));
    ui.add_enabled(enabled, b)
}

pub fn icon_button(ui: &mut Ui, t: &Theme, g: &str, tip: &str) -> Response {
    let s = ui.spacing().interact_size.y;
    let (r, resp) = ui.allocate_exact_size(vec2(s, s), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6, t.hover);
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, g, icon(14.0), t.sub);
    resp.on_hover_text(tip)
}

pub fn toggle(ui: &mut Ui, t: &Theme, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(40.0, 20.0), Sense::click());
    toggle_at(ui, t, r, resp.id, on, resp.hovered());
    resp
}

pub fn toggle_at(ui: &Ui, t: &Theme, r: Rect, id: Id, on: bool, hovered: bool) {
    let k = ui.ctx().animate_bool_with_time(id, on, 0.12);
    let p = ui.painter();
    let off = if hovered { t.hover } else { t.card };
    p.rect(
        r,
        r.height() / 2.0,
        off.lerp_to_gamma(t.accent, k),
        Stroke::new(1.0_f32, t.weak.lerp_to_gamma(t.accent, k)),
        StrokeKind::Inside,
    );
    let rad = r.height() / 2.0 - 5.0;
    let x = lerp(r.left() + 10.0..=r.right() - 10.0, k);
    p.circle_filled(pos2(x, r.center().y), rad, t.sub.lerp_to_gamma(t.on_accent, k));
}

/// Mutually exclusive options in one pill. Returns the newly chosen index.
pub fn segmented(ui: &mut Ui, t: &Theme, labels: &[&str], current: usize) -> Option<usize> {
    let h = ui.spacing().interact_size.y;
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| ui.painter().layout_no_wrap((*l).into(), body(12.5), t.text).size().x + 22.0)
        .collect();
    let (r, base) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, h), Sense::hover());
    ui.painter().rect(r, 7, t.side, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
    let mut x = r.left() + 2.0;
    let mut picked = None;
    for (i, (l, w)) in labels.iter().zip(widths).enumerate() {
        let c = Rect::from_min_size(pos2(x, r.top() + 2.0), vec2(w, h - 4.0));
        x += w;
        let resp = ui.interact(c, base.id.with(i), Sense::click());
        if i == current {
            ui.painter().rect(c, 5, t.raised, Stroke::new(1.0_f32, t.stroke), StrokeKind::Inside);
        }
        let col = if i == current || resp.hovered() { t.text } else { t.sub };
        ui.painter().text(c.center(), Align2::CENTER_CENTER, l, body(12.5), col);
        if resp.clicked() && i != current {
            picked = Some(i);
        }
    }
    picked
}

pub fn search(ui: &mut Ui, t: &Theme, value: &mut String, hint: &str, width: f32, focus: bool) -> Response {
    let h = ui.spacing().interact_size.y;
    let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let inner = Rect::from_min_max(pos2(r.left() + 30.0, r.top()), pos2(r.right() - 26.0, r.bottom()));
    ui.painter().rect_filled(r, 6, if t.dark { t.side } else { t.card });
    // A child rather than a scope: a scope would move the parent's cursor to the text's own edge.
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    let mut resp = child.add(
        TextEdit::singleline(value)
            .frame(Frame::NONE)
            .hint_text(RichText::new(hint).color(t.weak))
            .desired_width(inner.width())
            .margin(Margin::ZERO),
    );
    let edge = if resp.has_focus() { t.accent } else { t.stroke };
    ui.painter().rect_stroke(r, 6, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::CENTER_CENTER, glyph::SEARCH, icon(12.0), t.weak);
    if !value.is_empty() {
        let c = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(20.0, 20.0));
        let x = ui.interact(c, resp.id.with("clear"), Sense::click());
        ui.painter().text(c.center(), Align2::CENTER_CENTER, glyph::CLOSE, icon(10.0), if x.hovered() { t.text } else { t.weak });
        if x.clicked() || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape))) {
            value.clear();
            resp.mark_changed();
        }
    }
    if focus {
        resp.request_focus();
    }
    resp
}

pub fn page_title(ui: &mut Ui, t: &Theme, title: &str, sub: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let w = text(ui.painter(), r, title, bold(21.0), t.text, Align::Min);
    let rest = Rect::from_min_max(pos2(r.left() + w + 12.0, r.top() + 4.0), r.max);
    text(ui.painter(), rest, sub, body(12.5), t.sub, Align::Min);
}

pub struct Kv<'a> {
    pub k: &'a str,
    pub v: String,
    /// Shown on hover, mainly to explain a missing reading.
    pub tip: Option<&'a str>,
}

pub fn kv<'a>(k: &'a str, v: impl Into<String>) -> Kv<'a> {
    Kv { k, v: v.into(), tip: None }
}
pub fn kv_tip<'a>(k: &'a str, v: impl Into<String>, tip: &'a str) -> Kv<'a> {
    Kv { k, v: v.into(), tip: Some(tip) }
}

/// Label-over-value cells, as many per row as fit.
pub fn kv_grid(ui: &mut Ui, t: &Theme, items: &[Kv]) {
    let w = ui.available_width();
    let cols = ((w / 168.0) as usize).clamp(1, 6);
    let (cw, rh) = (w / cols as f32, 50.0);
    let rows = items.len().div_ceil(cols);
    let (r, base) = ui.allocate_exact_size(vec2(w, rows as f32 * rh), Sense::hover());
    for (i, it) in items.iter().enumerate() {
        let c = Rect::from_min_size(r.min + vec2((i % cols) as f32 * cw, (i / cols) as f32 * rh), vec2(cw - 12.0, rh));
        kv_cell(ui, t, c, base.id.with(i), it, 17.0);
    }
}

pub fn kv_cell(ui: &Ui, t: &Theme, c: Rect, id: Id, it: &Kv, size: f32) {
    let p = ui.painter();
    text(p, line(c, 2.0, 16.0), it.k, body(11.5), t.sub, Align::Min);
    let col = if it.v == NONE { t.weak } else { t.text };
    let w = text(p, line(c, 18.0, size + 7.0), &it.v, bold(size), col, Align::Min);
    if let Some(tip) = it.tip {
        if it.v == NONE {
            let q = pos2(c.left() + w + 12.0, c.top() + 18.0 + (size + 7.0) / 2.0);
            p.text(q, Align2::CENTER_CENTER, glyph::INFO, icon(11.0), t.weak);
        }
        ui.interact(c, id, Sense::hover()).on_hover_text(tip);
    }
}

pub fn centered_note(ui: &Ui, t: &Theme, r: Rect, s: &str) {
    ui.painter().text(r.center(), Align2::CENTER_CENTER, s, body(13.0), t.sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1536), "1.50 KB");
        assert_eq!(bytes(16 << 30), "16.0 GB");
        assert_eq!(rate(100), "0 KB/s");
        assert_eq!(bits(125_000), "1.00 Mbps");
        assert_eq!(bit_rate(1_000_000_000), "1 Gbps");
        assert_eq!(bit_rate(2_500_000_000), "2.50 Gbps");
        assert_eq!(pct(0.01), "0%");
        assert_eq!(pct(9.96), "10.0%");
        assert_eq!(duration(std::time::Duration::from_secs(90061)), "1d 1h 1m");
    }

    #[test]
    fn axis_maximum() {
        assert_eq!(nice_max(0.0, 100.0), 100.0);
        assert_eq!(nice_max(130.0, 1.0), 200.0);
        assert_eq!(nice_max(2.0, 1.0), 2.0);
        assert_eq!(nice_max(700.0, 1.0), 1000.0);
    }
}
