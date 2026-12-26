use super::table::{Column, Table, row_bg};
use super::*;
use crate::app::{Action, App, Confirm, Dialog, ICON};
use crate::system::startup::{Entry, Source};
use crate::system::win::is_elevated;

pub struct State {
    pub loading: bool,
    loaded: bool,
    list: Vec<Entry>,
    rows: Vec<usize>,
    search: String,
    sort: (usize, bool),
    widths: [f32; 5],
    sel: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            loading: false,
            loaded: false,
            list: vec![],
            rows: vec![],
            search: String::new(),
            // Enabled entries first: they are the ones that slow down sign-in.
            sort: (2, false),
            widths: [260.0, 190.0, 110.0, 200.0, 420.0],
            sel: None,
        }
    }
}

fn id(e: &Entry) -> String {
    format!("{:?}|{}|{}", e.source, e.id, e.command)
}

impl State {
    pub fn set(&mut self, v: Vec<Entry>) {
        self.list = v;
        self.loaded = true;
        self.filter();
    }

    fn filter(&mut self) {
        let q = self.search.trim().to_lowercase();
        self.rows = (0..self.list.len()).filter(|i| q.is_empty() || self.list[*i].search.contains(&q)).collect();
        let (l, (c, desc)) = (&self.list, self.sort);
        self.rows.sort_by(|a, b| {
            let (a, b) = (&l[*a], &l[*b]);
            let o = match c {
                1 => a.publisher.to_lowercase().cmp(&b.publisher.to_lowercase()),
                2 => b.enabled.cmp(&a.enabled),
                3 => a.source.label().cmp(b.source.label()),
                4 => a.path.cmp(&b.path),
                _ => std::cmp::Ordering::Equal,
            };
            let o = o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if desc { o.reverse() } else { o }
        });
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    if !app.startup.loaded && !app.startup.loading {
        app.load_startup();
    }
    let mut st = std::mem::take(&mut app.startup);
    let sel = st.sel.as_ref().and_then(|s| st.list.iter().find(|e| id(e) == *s)).cloned();
    ui.horizontal(|ui| {
        let on = st.list.iter().filter(|e| e.enabled).count();
        let sub = if st.loaded { format!("{on} of {} enabled", st.list.len()) } else { String::new() };
        let w = (ui.available_width() - 520.0).max(220.0);
        ui.allocate_ui(vec2(w, 34.0), |ui| page_title(ui, &t, "Startup apps", &sub));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if sel.as_ref().is_some_and(|e| !e.enabled) { "Enable" } else { "Disable" };
            let ok = sel.as_ref().is_some_and(|e| e.source != Source::Package);
            if button(ui, &t, label, Kind::Normal, ok).clicked() {
                ask(app, sel.as_ref().unwrap());
            }
            let has = sel.as_ref().is_some_and(|e| !e.path.is_empty());
            if button(ui, &t, "Open file location", Kind::Normal, has).clicked() {
                app.act(Action::Reveal(sel.as_ref().unwrap().path.clone()));
            }
            let w = (ui.available_width() - 8.0).clamp(120.0, 240.0);
            if search(ui, &t, &mut st.search, "Name or publisher", w, app.focus_search).changed() {
                st.filter();
            }
        });
    });
    ui.add_space(4.0);
    let titles = ["Name", "Publisher", "Status", "Starts from", "Program"];
    let cols: Vec<Column> = titles.iter().zip(st.widths).map(|(n, w)| Column::new(n, w)).collect();
    let row_h = if app.settings.compact { 26.0 } else { 34.0 };
    let mut want = Vec::new();
    let mut knobs: Vec<(Rect, usize)> = Vec::new();
    let clip = ui.available_rect_before_wrap();
    let out = {
        let (st, icons) = (&st, &app.icons);
        Table { id: "startup", cols: &cols, sort: st.sort, rows: st.rows.len(), row_h, reveal: None }.show(ui, &t, |p, r, i| {
            let e = &st.list[st.rows[i]];
            row_bg(p, r, &t, st.sel.as_deref() == Some(&id(e)));
            let c = r.cell(0);
            icons.paint(p, pos2(c.left() + ICON / 2.0, c.center().y), &e.path, &t);
            want.push(e.path.clone());
            text(p, Rect::from_min_max(pos2(c.left() + 28.0, c.top()), c.max), &e.name, body(13.0), t.text, Align::Min);
            text(p, r.cell(1), if e.publisher.is_empty() { NONE } else { &e.publisher }, body(13.0), t.sub, Align::Min);
            let s = r.cell(2);
            if e.source == Source::Package {
                text(p, s, if e.enabled { "On" } else { "Off" }, body(13.0), if e.enabled { t.text } else { t.weak }, Align::Min);
            } else {
                knobs.push((Rect::from_min_size(pos2(s.left(), s.center().y - 10.0), vec2(40.0, 20.0)), st.rows[i]));
            }
            text(p, r.cell(3), e.source.label(), body(13.0), t.sub, Align::Min);
            let c = r.cell(4);
            if e.invalid {
                p.text(pos2(c.left() + 7.0, c.center().y), Align2::CENTER_CENTER, glyph::WARN, icon(13.0), t.warn);
                let c = Rect::from_min_max(pos2(c.left() + 22.0, c.top()), c.max);
                text(p, c, &format!("Missing: {}", e.path), body(13.0), t.warn, Align::Min);
            } else {
                text(p, c, if e.path.is_empty() { NONE } else { &e.path }, body(13.0), t.sub, Align::Min);
            }
        })
    };
    let head = Rect::from_min_max(pos2(clip.left(), clip.top() + 34.0), clip.max);
    for (r, i) in knobs.into_iter().filter(|(r, _)| head.contains_rect(*r)) {
        let e = &st.list[i];
        let resp = ui.interact(r, Id::new(("startup-knob", id(e))), Sense::click());
        toggle_at(ui, &t, r, resp.id, e.enabled, resp.hovered());
        if resp.clicked() {
            ask(app, e);
        }
    }
    if let Some(i) = out.sort {
        st.sort = if st.sort.0 == i { (i, !st.sort.1) } else { (i, false) };
        st.filter();
    }
    if let Some((i, w)) = out.resized {
        st.widths[i] = w;
    }
    if let Some(i) = out.clicked.map(|c| c.0).or(out.secondary).or(out.double) {
        st.sel = Some(id(&st.list[st.rows[i]]));
    }
    if let (Some(b), Some(e)) = (&out.body, st.sel.as_ref().and_then(|s| st.list.iter().find(|e| id(e) == *s)).cloned()) {
        Popup::context_menu(b).show(|ui| {
            ui.set_min_width(200.0);
            if e.source == Source::Package {
                if ui.button("Change in Windows Settings").clicked() {
                    app.act(Action::Open("ms-settings:startupapps".into()));
                }
            } else if ui.button(if e.enabled { "Disable" } else { "Enable" }).clicked() {
                ask(app, &e);
            }
            if ui.add_enabled(!e.path.is_empty(), Button::new("Open file location")).clicked() {
                app.act(Action::Reveal(e.path.clone()));
            }
            if ui.button("Copy command").clicked() {
                ui.ctx().copy_text(e.command.clone());
            }
        });
    }
    if st.rows.is_empty() {
        centered_note(ui, &t, clip, if st.loaded { "No startup app matches." } else { "Reading startup apps..." });
    }
    for p in want {
        app.want_meta(&p);
    }
    app.startup.loading |= st.loading;
    st.loading = app.startup.loading;
    app.startup = st;
}

fn ask(app: &mut App, e: &Entry) {
    let on = !e.enabled;
    let scope = if e.source.needs_admin() { "for everyone who uses this PC" } else { "for you" };
    app.dialog = Some(Dialog::Confirm(Confirm {
        title: format!("{} {} at startup?", if on { "Enable" } else { "Disable" }, e.name),
        text: format!(
            "This changes a registry value that tells Windows whether to start it {scope}. The program itself and its startup \
             entry are not removed."
        ),
        warning: (e.source.needs_admin() && !is_elevated())
            .then(|| "This entry applies to all users, so it needs administrator rights.".into()),
        button: if on { "Enable".into() } else { "Disable".into() },
        danger: false,
        action: Action::StartupSet(e.clone(), on),
    }));
}
