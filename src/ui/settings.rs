use super::overview::CARDS;
use super::processes::Col;
use super::*;
use crate::app::{Action, App, Confirm, Dialog};
use crate::settings::{HISTORIES, INTERVALS};

fn row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 50.0), Sense::hover());
    let i = r.shrink2(vec2(16.0, 0.0));
    let l = Rect::from_min_max(i.min, pos2(i.right() - 250.0, i.bottom()));
    text(ui.painter(), line(l, 7.0, 18.0), title, body(13.5), t.text, Align::Min);
    text(ui.painter(), line(l, 25.0, 17.0), desc, body(12.0), t.sub, Align::Min);
    ui.scope_builder(UiBuilder::new().max_rect(i).layout(Layout::right_to_left(Align::Center)), control);
}

fn group(ui: &mut Ui, t: &Theme, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).font(bold(13.5)));
    let w = ui.available_width();
    Frame::new().fill(t.card).stroke(Stroke::new(1.0_f32, t.stroke)).corner_radius(10).inner_margin(Margin::symmetric(0, 5)).show(ui, |ui| {
        ui.set_width(w - 2.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

fn switch(ui: &mut Ui, t: &Theme, title: &str, desc: &str, v: &mut bool) {
    row(ui, t, title, desc, |ui| {
        if toggle(ui, t, *v).clicked() {
            *v = !*v;
        }
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    page_title(ui, &t, "Settings", "Changes apply right away");
    let before = app.settings.clone();
    let mut s = app.settings.clone();
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.set_max_width((ui.available_width() - 6.0).min(860.0));
        group(ui, &t, "Appearance", |ui| {
            row(ui, &t, "Theme", "Colors for the whole app", |ui| {
                if let Some(i) = segmented(ui, &t, &["Dark", "Light"], usize::from(!s.dark)) {
                    s.dark = i == 0;
                }
            });
            switch(ui, &t, "Compact mode", "Smaller rows and an icon-only sidebar", &mut s.compact);
            switch(ui, &t, "Always on top", "Keep this window above others", &mut s.always_on_top);
        });
        group(ui, &t, "Monitoring", |ui| {
            row(ui, &t, "Refresh every", "Shorter intervals use slightly more processor time", |ui| {
                let i = INTERVALS.iter().position(|x| x.0 == s.interval_ms).unwrap_or(1);
                if let Some(n) = segmented(ui, &t, &INTERVALS.map(|x| x.1), i) {
                    s.interval_ms = INTERVALS[n].0;
                }
            });
            row(ui, &t, "Chart history", "How far back the charts go", |ui| {
                let i = HISTORIES.iter().position(|x| x.0 == s.history_secs).unwrap_or(0);
                if let Some(n) = segmented(ui, &t, &HISTORIES.map(|x| x.1), i) {
                    s.history_secs = HISTORIES[n].0;
                }
            });
            switch(ui, &t, "Monitor in the background", "Keep recording charts while the window is hidden", &mut s.background);
        });
        group(ui, &t, "Window and startup", |ui| {
            let mut login = app.launch_at_login;
            switch(ui, &t, "Start with Windows", "Opens in the notification area when you sign in", &mut login);
            if login != app.launch_at_login {
                app.dialog = Some(Dialog::Confirm(Confirm {
                    title: if login { "Start with Windows?".into() } else { "Stop starting with Windows?".into() },
                    text: format!(
                        "This {} the TaskManagerX value {} your user's Run key in the registry.",
                        if login { "adds" } else { "removes" },
                        if login { "to" } else { "from" }
                    ),
                    warning: None,
                    button: if login { "Turn on".into() } else { "Turn off".into() },
                    danger: false,
                    action: Action::LaunchAtLogin(login),
                }));
            }
            switch(ui, &t, "Start minimized", "Open to the taskbar instead of a window", &mut s.start_minimized);
            switch(ui, &t, "Minimize to notification area", "Hide from the taskbar when minimized", &mut s.minimize_to_tray);
            switch(ui, &t, "Close to notification area", "The close button hides the window instead of exiting", &mut s.close_to_tray);
        });
        group(ui, &t, "Overview cards", |ui| {
            chips(ui, &t, CARDS.iter().map(|c| c.1), |i| !before.hidden_cards.iter().any(|h| h == CARDS[i].0), |i| {
                let k = CARDS[i].0;
                match s.hidden_cards.iter().position(|h| h == k) {
                    Some(p) => _ = s.hidden_cards.remove(p),
                    None => s.hidden_cards.push(k.into()),
                }
            });
        });
        group(ui, &t, "Process columns", |ui| {
            let cols = &Col::ALL[1..];
            chips(ui, &t, cols.iter().map(|c| c.title()), |i| !before.hidden_cols.contains(&cols[i]), |i| {
                match s.hidden_cols.iter().position(|h| *h == cols[i]) {
                    Some(p) => _ = s.hidden_cols.remove(p),
                    None => s.hidden_cols.push(cols[i]),
                }
            });
        });
        ui.add_space(8.0);
        let about = format!(
            "Task Manager X {} \u{B7} last frame {:.1} ms \u{B7} last refresh {:.1} ms",
            env!("CARGO_PKG_VERSION"),
            app.last_frame.as_secs_f32() * 1e3,
            app.snap.cost.as_secs_f32() * 1e3
        );
        ui.label(RichText::new(about).font(body(12.0)).color(t.weak));
        ui.add_space(10.0);
    });
    if s != before {
        let top = s.always_on_top;
        app.settings = s;
        if top != before.always_on_top {
            app.set_on_top(top);
        }
        app.settings_changed();
    }
}

fn chips(ui: &mut Ui, t: &Theme, names: impl Iterator<Item = &'static str>, on: impl Fn(usize) -> bool, mut flip: impl FnMut(usize)) {
    Frame::new().inner_margin(Margin::symmetric(14, 7)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (i, n) in names.enumerate() {
                let on = on(i);
                let g = ui.painter().layout_no_wrap(n.to_owned(), body(12.5), if on { t.text } else { t.sub });
                let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 40.0, 28.0), Sense::click());
                let fill = if on { t.selected } else if resp.hovered() { t.hover } else { t.card };
                let p = ui.painter();
                p.rect(r, 14, fill, Stroke::new(1.0_f32, if on { t.accent.gamma_multiply(0.6) } else { t.stroke }), StrokeKind::Inside);
                let c = pos2(r.left() + 16.0, r.center().y);
                if on {
                    p.text(c, Align2::CENTER_CENTER, glyph::CHECK, icon(11.0), t.accent);
                } else {
                    p.circle_stroke(c, 4.0, Stroke::new(1.0_f32, t.weak));
                }
                p.galley(pos2(r.left() + 28.0, r.center().y - g.size().y / 2.0), g, t.text);
                if resp.clicked() {
                    flip(i);
                }
            }
        });
    });
}
