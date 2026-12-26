use super::{line, text};
use crate::app::{App, Page};
use crate::system::win::is_elevated;
use crate::theme::{body, bold, glyph, icon};
use egui::*;

pub fn show(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = app.theme.clone();
    let wide = r.width() > 100.0;
    let p = ui.painter().clone();
    p.rect_filled(r, 0, t.side);
    p.vline(p.round_to_pixel_center(r.right()), r.y_range(), Stroke::new(1.0_f32, t.stroke));
    let mut y = 12.0;
    if wide {
        text(&p, line(r.shrink2(vec2(18.0, 0.0)), y, 26.0), "Task Manager X", bold(14.5), t.text, Align::Min);
        y += 38.0;
    }
    for (i, (page, name, g)) in Page::ALL.into_iter().enumerate() {
        // Settings sits apart from the monitoring pages.
        if page == Page::Settings {
            y += 9.0;
            p.hline(r.shrink2(vec2(14.0, 0.0)).x_range(), p.round_to_pixel_center(r.top() + y), Stroke::new(1.0_f32, t.stroke));
            y += 9.0;
        }
        let b = line(r.shrink2(vec2(8.0, 0.0)), y, 36.0);
        y += 39.0;
        let resp = ui.interact(b, Id::new(("nav", i)), Sense::click());
        let on = app.page == page;
        if on {
            p.rect_filled(b, 6, t.raised);
            p.rect_filled(Rect::from_min_size(pos2(b.left(), b.center().y - 8.0), vec2(3.0, 16.0)), 2, t.accent);
        } else if resp.hovered() {
            p.rect_filled(b, 6, t.hover);
        }
        let gx = if wide { b.left() + 20.0 } else { b.center().x };
        p.text(pos2(gx, b.center().y), Align2::CENTER_CENTER, g, icon(16.0), if on { t.accent } else { t.sub });
        if wide {
            let tr = Rect::from_min_max(pos2(b.left() + 38.0, b.top()), b.max);
            text(&p, tr, name, body(13.0), if on || resp.hovered() { t.text } else { t.sub }, Align::Min);
        }
        if resp.clicked() {
            app.go(page);
        }
        if !wide {
            resp.on_hover_text(name);
        }
    }

    // Privilege state, with the way to change it.
    let b = Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - 46.0), pos2(r.right() - 8.0, r.bottom() - 10.0));
    let elevated = is_elevated();
    let resp = ui.interact(b, Id::new("elevate"), if elevated { Sense::hover() } else { Sense::click() });
    if !elevated && resp.hovered() {
        p.rect_filled(b, 6, t.hover);
    }
    let gx = if wide { b.left() + 20.0 } else { b.center().x };
    p.text(pos2(gx, b.center().y), Align2::CENTER_CENTER, glyph::SHIELD, icon(15.0), if elevated { t.good } else { t.weak });
    if wide {
        let tr = Rect::from_min_max(pos2(b.left() + 38.0, b.top()), b.max);
        let s = if elevated { "Administrator" } else { "Run as administrator" };
        text(&p, tr, s, body(12.5), t.sub, Align::Min);
    }
    if resp.clicked() {
        app.elevate();
    }
    resp.on_hover_text(if elevated {
        "Running with administrator rights"
    } else {
        "Restart with administrator rights to manage services, change entries for all users, end protected programs and \
         see network use per process"
    });
}
