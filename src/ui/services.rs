use super::table::{Column, Table, row_bg};
use super::*;
use crate::app::{Action, App, Confirm, Dialog};
use crate::system::services::{Service, Start, State as Run, is_critical};
use crate::system::win::is_elevated;

pub struct State {
    pub loading: bool,
    /// Service being started or stopped right now.
    pub busy: Option<String>,
    loaded: bool,
    list: Vec<Service>,
    rows: Vec<usize>,
    search: String,
    filter: usize,
    sort: (usize, bool),
    widths: [f32; 6],
    sel: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            loading: false,
            busy: None,
            loaded: false,
            list: vec![],
            rows: vec![],
            search: String::new(),
            filter: 0,
            sort: (0, false),
            widths: [280.0, 190.0, 96.0, 160.0, 70.0, 420.0],
            sel: None,
        }
    }
}

impl State {
    pub fn set(&mut self, v: Vec<Service>) {
        self.list = v;
        self.loaded = true;
        self.refilter();
    }

    fn refilter(&mut self) {
        let q = self.search.trim().to_lowercase();
        let l = &self.list;
        self.rows = (0..l.len())
            .filter(|i| {
                let s = &l[*i];
                (q.is_empty() || s.search.contains(&q) || (s.pid != 0 && s.pid.to_string() == q))
                    && match self.filter {
                        1 => s.state != Run::Stopped,
                        2 => s.state == Run::Stopped,
                        _ => true,
                    }
            })
            .collect();
        let (c, desc) = self.sort;
        // The list arrives sorted by display name and the sort is stable, so ties stay alphabetical.
        self.rows.sort_by(|a, b| {
            let (a, b) = (&l[*a], &l[*b]);
            let o = match c {
                1 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                2 => a.state.cmp(&b.state),
                3 => a.start.cmp(&b.start),
                4 => a.pid.cmp(&b.pid),
                5 => a.description.cmp(&b.description),
                _ => a.display.to_lowercase().cmp(&b.display.to_lowercase()),
            };
            if desc { o.reverse() } else { o }
        });
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    if !app.services.loaded && !app.services.loading {
        app.load_services();
    }
    let mut st = std::mem::take(&mut app.services);
    let sel = st.sel.as_ref().and_then(|s| st.list.iter().find(|e| e.name == *s)).cloned();
    ui.horizontal(|ui| {
        let on = st.list.iter().filter(|e| e.state == Run::Running).count();
        let sub = if st.loaded { format!("{on} of {} running", st.list.len()) } else { String::new() };
        let w = (ui.available_width() - 620.0).max(130.0);
        ui.allocate_ui(vec2(w, 34.0), |ui| page_title(ui, &t, "Services", &sub));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_button(ui, &t, glyph::REFRESH, "Refresh (F5)").clicked() {
                app.services.loading = st.loading;
                app.load_services();
                st.loading = true;
            }
            let run = sel.as_ref().map(|s| s.state);
            let idle = st.busy.is_none();
            if button(ui, &t, "Restart", Kind::Normal, idle && run == Some(Run::Running)).clicked() {
                ask(app, sel.as_ref().unwrap(), Do::Restart);
            }
            if button(ui, &t, "Stop", Kind::Normal, idle && matches!(run, Some(Run::Running | Run::Paused))).clicked() {
                ask(app, sel.as_ref().unwrap(), Do::Stop);
            }
            let can = sel.as_ref().is_some_and(|s| s.state == Run::Stopped && s.start != Start::Disabled);
            if button(ui, &t, "Start", Kind::Normal, idle && can).clicked() {
                ask(app, sel.as_ref().unwrap(), Do::Start);
            }
            if let Some(i) = segmented(ui, &t, &["All", "Running", "Stopped"], st.filter) {
                st.filter = i;
                st.refilter();
            }
            let w = (ui.available_width() - 8.0).clamp(110.0, 220.0);
            if search(ui, &t, &mut st.search, "Name or description", w, app.focus_search).changed() {
                st.refilter();
            }
        });
    });
    ui.add_space(4.0);
    let mut area = ui.available_rect_before_wrap();
    // Details of the selected service sit below the list.
    let panel_h = if sel.is_some() { 104.0 } else { 0.0 };
    let panel = Rect::from_min_max(pos2(area.left(), area.bottom() - panel_h), area.max);
    area.max.y -= if sel.is_some() { panel_h + 10.0 } else { 0.0 };

    let titles = ["Name", "Service", "Status", "Startup type", "PID", "Description"];
    let cols: Vec<Column> = titles
        .iter()
        .zip(st.widths)
        .enumerate()
        .map(|(i, (n, w))| if i == 4 { Column::new(n, w).right() } else { Column::new(n, w) })
        .collect();
    let row_h = if app.settings.compact { 23.0 } else { 29.0 };
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt("services-table"));
    let out = {
        let st = &st;
        Table { id: "services", cols: &cols, sort: st.sort, rows: st.rows.len(), row_h, reveal: None }.show(&mut child, &t, |p, r, i| {
            let s = &st.list[st.rows[i]];
            row_bg(p, r, &t, st.sel.as_deref() == Some(&s.name));
            text(p, r.cell(0), &s.display, body(13.0), t.text, Align::Min);
            text(p, r.cell(1), &s.name, body(13.0), t.sub, Align::Min);
            let c = r.cell(2);
            let busy = st.busy.as_deref() == Some(&s.name);
            let (dot, label) = match s.state {
                _ if busy => (t.warn, "Working..."),
                Run::Running => (t.good, "Running"),
                Run::Stopped => (t.weak, "Stopped"),
                x => (t.warn, x.label()),
            };
            p.circle_filled(pos2(c.left() + 4.0, c.center().y), 3.5, dot);
            let c = Rect::from_min_max(pos2(c.left() + 14.0, c.top()), c.max);
            text(p, c, label, body(13.0), if s.state == Run::Stopped && !busy { t.sub } else { t.text }, Align::Min);
            text(p, r.cell(3), s.start.label(), body(13.0), if s.start == Start::Disabled { t.weak } else { t.sub }, Align::Min);
            if s.pid != 0 {
                text(p, r.cell(4), &s.pid.to_string(), body(13.0), t.sub, Align::Max);
            }
            text(p, r.cell(5), &s.description, body(13.0), t.sub, Align::Min);
        })
    };
    if let Some(i) = out.sort {
        st.sort = if st.sort.0 == i { (i, !st.sort.1) } else { (i, false) };
        st.refilter();
    }
    if let Some((i, w)) = out.resized {
        st.widths[i] = w;
    }
    if let Some(i) = out.clicked.map(|c| c.0).or(out.secondary) {
        st.sel = Some(st.list[st.rows[i]].name.clone());
    }
    if let (Some(b), Some(s)) = (&out.body, st.sel.as_ref().and_then(|s| st.list.iter().find(|e| e.name == *s)).cloned()) {
        let idle = st.busy.is_none();
        Popup::context_menu(b).show(|ui| {
            ui.set_min_width(190.0);
            if ui.add_enabled(idle && s.state == Run::Stopped && s.start != Start::Disabled, Button::new("Start")).clicked() {
                ask(app, &s, Do::Start);
            }
            if ui.add_enabled(idle && s.state == Run::Running, Button::new("Stop")).clicked() {
                ask(app, &s, Do::Stop);
            }
            if ui.add_enabled(idle && s.state == Run::Running, Button::new("Restart")).clicked() {
                ask(app, &s, Do::Restart);
            }
            ui.menu_button("Startup type", |ui| start_types(app, ui, &s));
            ui.separator();
            if ui.button("Copy service name").clicked() {
                ui.ctx().copy_text(s.name.clone());
            }
        });
    }
    if st.rows.is_empty() {
        centered_note(ui, &t, area, if st.loaded { "No service matches." } else { "Reading services..." });
    }
    if let Some(s) = &sel {
        card(ui.painter(), panel, &t);
        let i = panel.shrink2(vec2(16.0, 10.0));
        let left = Rect::from_min_max(i.min, pos2(i.right() - 220.0, i.bottom()));
        text(ui.painter(), line(left, 0.0, 22.0), &s.display, bold(13.5), t.text, Align::Min);
        let g = ui.painter().layout(
            if s.description.is_empty() { "No description".into() } else { s.description.clone() },
            body(12.5),
            t.sub,
            left.width(),
        );
        ui.painter().with_clip_rect(line(left, 24.0, 60.0)).galley(pos2(left.left(), left.top() + 25.0), g, t.sub);
        let right = Rect::from_min_max(pos2(i.right() - 200.0, i.top()), i.max);
        text(ui.painter(), line(right, 0.0, 20.0), "Startup type", body(12.0), t.sub, Align::Min);
        let at = Rect::from_min_max(pos2(right.left(), right.top() + 24.0), right.max);
        ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
            ComboBox::from_id_salt(("start-type", &s.name))
                .width(190.0)
                .selected_text(s.start.label())
                .show_ui(ui, |ui| start_types(app, ui, s));
        });
    }
    app.services.loading |= st.loading;
    st.loading = app.services.loading;
    st.busy = st.busy.or(app.services.busy.take());
    app.services = st;
}

fn start_types(app: &mut App, ui: &mut Ui, s: &Service) {
    for k in Start::SETTABLE {
        if ui.selectable_label(s.start == k, k.label()).clicked() && s.start != k {
            ask(app, s, Do::Type(k));
            ui.close();
        }
    }
}

#[derive(Clone, Copy)]
enum Do {
    Start,
    Stop,
    Restart,
    Type(Start),
}

fn ask(app: &mut App, s: &Service, d: Do) {
    let n = s.name.clone();
    let (title, text, button, action) = match d {
        Do::Start => (format!("Start {}?", s.display), "It keeps running until it is stopped or finishes.".into(), "Start", Action::ServiceStart(n)),
        Do::Stop => (format!("Stop {}?", s.display), "Features that rely on it will stop working until it runs again.".into(), "Stop", Action::ServiceStop(n)),
        Do::Restart => (format!("Restart {}?", s.display), "Features that rely on it pause for a moment.".into(), "Restart", Action::ServiceRestart(n)),
        Do::Type(k) => (
            format!("Change how {} starts?", s.display),
            format!("Startup type changes from {} to {}. It takes effect the next time Windows starts.", s.start.label(), k.label()),
            "Change",
            Action::ServiceStartType(n, k),
        ),
    };
    let harmful = matches!(d, Do::Stop | Do::Restart | Do::Type(Start::Disabled | Start::Manual));
    let mut w = Vec::new();
    if harmful && is_critical(&s.name) {
        w.push("Windows relies on this service. Changing it can cut your network, sound or security, or stop Windows from starting properly.");
    }
    if !is_elevated() {
        w.push("Most service changes need administrator rights. If this one does, you can restart as administrator afterwards.");
    }
    app.dialog = Some(Dialog::Confirm(Confirm {
        title,
        text,
        warning: (!w.is_empty()).then(|| w.join("\n\n")),
        button: button.into(),
        danger: harmful && is_critical(&s.name),
        action,
    }));
}
