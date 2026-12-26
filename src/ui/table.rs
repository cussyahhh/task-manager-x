//! A virtualized table: only visible rows are laid out, so thousands cost the same as thirty.

use super::text;
use crate::theme::{Theme, bold, glyph, icon};
use egui::emath::GuiRounding;
use egui::*;

pub struct Column {
    pub title: &'static str,
    pub width: f32,
    pub right: bool,
    /// Extra line above the title, such as the machine-wide total.
    pub total: String,
    pub tip: &'static str,
}

impl Column {
    pub fn new(title: &'static str, width: f32) -> Self {
        Self { title, width, right: false, total: String::new(), tip: "" }
    }
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }
}

#[derive(Default)]
pub struct TableOut {
    /// Header clicked.
    pub sort: Option<usize>,
    /// (column, new width)
    pub resized: Option<(usize, f32)>,
    /// Row under the pointer when it was clicked, and the pointer's offset inside that row.
    pub clicked: Option<(usize, Pos2)>,
    pub double: Option<usize>,
    pub secondary: Option<usize>,
    pub body: Option<Response>,
    pub visible_rows: usize,
}

pub struct Table<'a> {
    pub id: &'static str,
    pub cols: &'a [Column],
    pub sort: (usize, bool),
    pub rows: usize,
    pub row_h: f32,
    /// Scroll so that this row is visible.
    pub reveal: Option<usize>,
}

/// Where each cell of one row goes.
pub struct RowRect {
    pub rect: Rect,
    pub hovered: bool,
    xs: Vec<(f32, f32)>,
}

impl RowRect {
    pub fn cell(&self, col: usize) -> Rect {
        let (x, w) = self.xs[col];
        Rect::from_min_size(pos2(x + 8.0, self.rect.top()), vec2(w - 16.0, self.rect.height()))
    }
    pub fn full_cell(&self, col: usize) -> Rect {
        let (x, w) = self.xs[col];
        Rect::from_min_size(pos2(x, self.rect.top()), vec2(w, self.rect.height()))
    }
}

impl Table<'_> {
    pub fn show(self, ui: &mut Ui, t: &Theme, mut draw: impl FnMut(&Painter, &RowRect, usize)) -> TableOut {
        let mut out = TableOut::default();
        let outer = ui.available_rect_before_wrap();
        super::card(ui.painter(), outer, t);
        let area = outer.shrink(1.0);
        let head_h = if self.cols.iter().any(|c| !c.total.is_empty()) { 46.0 } else { 32.0 };
        let head = Rect::from_min_size(area.min, vec2(area.width(), head_h));
        let body = Rect::from_min_max(pos2(area.left(), head.bottom()), area.max);
        let used: f32 = self.cols.iter().map(|c| c.width).sum();
        // The last column takes up the slack so rows always reach the right edge.
        let slack = (area.width() - used).max(0.0);
        let total_w = used + slack;
        let width_of = |i: usize| self.cols[i].width + if i + 1 == self.cols.len() { slack } else { 0.0 };

        let mut child = ui.new_child(UiBuilder::new().max_rect(body).id_salt(self.id));
        child.set_clip_rect(body.intersect(ui.clip_rect()));
        let mut scroll = ScrollArea::both().id_salt(self.id).auto_shrink(false);
        if let Some(row) = self.reveal {
            let id = child.make_persistent_id(Id::new(self.id));
            let y = scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.offset.y);
            let (top, bottom) = (row as f32 * self.row_h, (row + 1) as f32 * self.row_h);
            if top < y {
                scroll = scroll.vertical_scroll_offset(top);
            } else if bottom > y + body.height() - 8.0 {
                scroll = scroll.vertical_scroll_offset(bottom - body.height() + 8.0);
            }
        }
        let so = scroll.show_viewport(&mut child, |ui, view| {
            let origin = ui.max_rect().min;
            ui.set_min_size(vec2(total_w, self.rows as f32 * self.row_h));
            let clip = ui.clip_rect();
            let resp = ui.interact(clip, ui.id().with("rows"), Sense::click());
            let row_at = |p: Pos2| {
                let i = ((p.y - origin.y) / self.row_h).floor();
                (i >= 0.0 && (i as usize) < self.rows).then_some(i as usize)
            };
            let hover = resp.hover_pos().and_then(row_at);
            let first = (view.top() / self.row_h).floor().max(0.0) as usize;
            let last = ((view.bottom() / self.row_h).ceil() as usize).min(self.rows);
            out.visible_rows = last.saturating_sub(first);
            let mut xs = Vec::with_capacity(self.cols.len());
            let mut x = origin.x;
            for i in 0..self.cols.len() {
                xs.push((x, width_of(i)));
                x += width_of(i);
            }
            let mut row = RowRect { rect: Rect::NOTHING, hovered: false, xs };
            for i in first..last {
                let y = (origin.y + i as f32 * self.row_h).round_to_pixels(ui.pixels_per_point());
                row.rect = Rect::from_min_size(pos2(clip.left().max(origin.x), y), vec2(clip.width(), self.row_h));
                row.hovered = hover == Some(i);
                draw(ui.painter(), &row, i);
            }
            if let Some(p) = resp.interact_pointer_pos()
                && let Some(i) = row_at(p)
            {
                if resp.clicked() {
                    out.clicked = Some((i, pos2(p.x - origin.x, p.y - origin.y - i as f32 * self.row_h)));
                }
                if resp.double_clicked() {
                    out.double = Some(i);
                }
                if resp.secondary_clicked() {
                    out.secondary = Some(i);
                }
            }
            out.body = Some(resp);
        });

        // The header is drawn last but follows the horizontal scroll position.
        let p = ui.painter().with_clip_rect(head.intersect(ui.clip_rect()));
        p.hline(area.x_range(), p.round_to_pixel_center(head.bottom()), Stroke::new(1.0_f32, t.stroke));
        let mut x = head.left() - so.state.offset.x;
        for (i, c) in self.cols.iter().enumerate() {
            let w = width_of(i);
            let cell = Rect::from_min_size(pos2(x, head.top()), vec2(w, head_h));
            let hit = cell.shrink2(vec2(4.0, 0.0)).intersect(head);
            if hit.width() > 1.0 {
                let r = ui.interact(hit, ui.id().with((self.id, "h", i)), Sense::click());
                if r.hovered() {
                    p.rect_filled(cell.shrink2(vec2(2.0, 3.0)), 5, t.hover);
                }
                let mut inner = cell.shrink2(vec2(8.0, 0.0));
                let sorted = self.sort.0 == i;
                if sorted {
                    let g = if self.sort.1 { glyph::DOWN } else { glyph::UP };
                    let gx = if c.right { inner.left() + 5.0 } else { inner.right() - 5.0 };
                    p.text(pos2(gx, cell.bottom() - 15.0), Align2::CENTER_CENTER, g, icon(8.0), t.accent);
                    if c.right { inner.min.x += 14.0 } else { inner.max.x -= 14.0 }
                }
                let align = if c.right { Align::Max } else { Align::Min };
                if !c.total.is_empty() {
                    text(&p, super::line(inner, 5.0, 20.0), &c.total, bold(14.0), t.text, align);
                }
                let col = if sorted { t.text } else { t.sub };
                let ty = head_h - 26.0;
                text(&p, super::line(inner, ty, 22.0), c.title, crate::theme::body(12.0), col, align);
                if r.clicked() {
                    out.sort = Some(i);
                }
                if !c.tip.is_empty() {
                    r.on_hover_text(c.tip);
                }
            }
            x += w;
            let grip = Rect::from_center_size(pos2(x, head.center().y), vec2(8.0, head_h)).intersect(head);
            if i + 1 < self.cols.len() && grip.width() > 1.0 {
                let r = ui.interact(grip, ui.id().with((self.id, "g", i)), Sense::drag());
                let on = r.hovered() || r.dragged();
                p.vline(p.round_to_pixel_center(x), head.shrink(9.0).y_range(), Stroke::new(1.0_f32, if on { t.accent } else { t.stroke }));
                if on {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                if r.dragged() {
                    out.resized = Some((i, (c.width + r.drag_delta().x).clamp(48.0, 900.0)));
                }
            }
        }
        ui.advance_cursor_after_rect(outer);
        out
    }
}

/// Standard row background.
pub fn row_bg(p: &Painter, r: &RowRect, t: &Theme, selected: bool) {
    if selected {
        p.rect_filled(r.rect, 0, t.selected);
    } else if r.hovered {
        p.rect_filled(r.rect, 0, t.hover);
    }
}
