//! The process list: grouped by app, flat, or as a tree.
//!
//! The visible order is rebuilt only when new data arrives or the user changes something, and text
//! is only formatted for rows on screen.

use super::table::{Column, Table, row_bg};
use super::*;
use crate::app::{Action, App, Confirm, Dialog, ICON};
use crate::system::actions::{self, ActionTarget, Risk};
use crate::system::processes::{ProcInfo, ProcKey, ProcRow, Status, UserKind, parent_index, tree_of};
use crate::system::services::Service;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Col {
    Name,
    Pid,
    Status,
    Cpu,
    Mem,
    MemPct,
    Gpu,
    GpuMem,
    Disk,
    Net,
    User,
    Parent,
    Started,
    Threads,
    Handles,
    Path,
}

impl Col {
    pub const ALL: [Col; 16] = [
        Col::Name, Col::Pid, Col::Status, Col::Cpu, Col::Mem, Col::MemPct, Col::Gpu, Col::GpuMem, Col::Disk, Col::Net,
        Col::User, Col::Parent, Col::Started, Col::Threads, Col::Handles, Col::Path,
    ];
    pub const HIDDEN_BY_DEFAULT: &[Col] = &[Col::Threads, Col::Handles];

    /// (settings key, title, default width, right aligned)
    fn spec(self) -> (&'static str, &'static str, f32, bool) {
        match self {
            Self::Name => ("name", "Name", 270.0, false),
            Self::Pid => ("pid", "PID", 64.0, true),
            Self::Status => ("status", "Status", 100.0, false),
            Self::Cpu => ("cpu", "CPU", 70.0, true),
            Self::Mem => ("mem", "Memory", 86.0, true),
            Self::MemPct => ("mempct", "Memory %", 80.0, true),
            Self::Gpu => ("gpu", "GPU", 66.0, true),
            Self::GpuMem => ("gpumem", "GPU memory", 92.0, true),
            Self::Disk => ("disk", "Disk", 90.0, true),
            Self::Net => ("net", "Network", 90.0, true),
            Self::User => ("user", "User", 110.0, false),
            Self::Parent => ("parent", "Parent", 140.0, false),
            Self::Started => ("started", "Started", 120.0, false),
            Self::Threads => ("threads", "Threads", 70.0, true),
            Self::Handles => ("handles", "Handles", 74.0, true),
            Self::Path => ("path", "Path", 420.0, false),
        }
    }
    pub fn key(self) -> &'static str {
        self.spec().0
    }
    pub fn title(self) -> &'static str {
        self.spec().1
    }
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == k)
    }
    /// Numbers are most useful largest first, names from A to Z.
    fn descending_first(self) -> bool {
        !matches!(self, Self::Name | Self::Status | Self::User | Self::Parent | Self::Path | Self::Pid)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Apps,
    List,
    Tree,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    All,
    User,
    System,
}

#[derive(Clone, PartialEq, Debug)]
enum Sel {
    Proc(ProcKey),
    Group(String),
}

struct Group {
    key: String,
    sum: ProcRow,
    members: Vec<usize>,
    section: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Section(usize, usize),
    Group(usize),
    /// (index into the snapshot, depth, has children)
    Proc(usize, u16, bool),
}

pub struct State {
    pub search: String,
    pub dirty: bool,
    view: View,
    filter: Filter,
    sort: (Col, bool),
    widths: [f32; 16],
    rows: Vec<Row>,
    /// Process behind each index used in `rows`, to carry the order over to newer data.
    keys: Vec<ProcKey>,
    groups: Vec<Group>,
    parents: Vec<Option<usize>>,
    open_groups: HashSet<String>,
    closed_tree: HashSet<ProcKey>,
    sel: Option<Sel>,
    menu: Option<Sel>,
    reveal: bool,
    /// Service names by PID, to tell the many svchost.exe apart.
    services: HashMap<u32, String>,
    services_asked: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            search: String::new(),
            dirty: true,
            view: View::Apps,
            filter: Filter::All,
            sort: (Col::Cpu, true),
            widths: Col::ALL.map(|c| c.spec().2),
            rows: vec![],
            keys: vec![],
            groups: vec![],
            parents: vec![],
            open_groups: HashSet::new(),
            closed_tree: HashSet::new(),
            sel: None,
            menu: None,
            reveal: false,
            services: HashMap::new(),
            services_asked: false,
        }
    }
}

impl State {
    pub fn set_services(&mut self, v: &[Service]) {
        self.services.clear();
        for s in v.iter().filter(|s| s.pid != 0) {
            let e = self.services.entry(s.pid).or_default();
            if !e.is_empty() {
                e.push_str(", ");
            }
            e.push_str(&s.name);
        }
        self.dirty = true;
    }
}

fn compare<'a>(a: &ProcRow, b: &ProcRow, col: Col, parent: impl Fn(&ProcRow) -> &'a str) -> Ordering {
    let f = |x: f32, y: f32| x.total_cmp(&y);
    match col {
        Col::Name => a.info.name_lower.cmp(&b.info.name_lower),
        Col::Pid => a.info.key.pid.cmp(&b.info.key.pid),
        Col::Status => a.status.cmp(&b.status),
        Col::Cpu => f(a.cpu, b.cpu),
        Col::Mem | Col::MemPct => a.mem.cmp(&b.mem),
        Col::Gpu => f(a.gpu, b.gpu),
        Col::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
        Col::Disk => (a.read_bps + a.write_bps).cmp(&(b.read_bps + b.write_bps)),
        Col::Net => (a.net_rx + a.net_tx).cmp(&(b.net_rx + b.net_tx)),
        Col::User => a.info.user.cmp(&b.info.user),
        Col::Parent => parent(a).cmp(parent(b)),
        Col::Started => a.info.key.created.cmp(&b.info.key.created),
        Col::Threads => a.threads.cmp(&b.threads),
        Col::Handles => a.handles.cmp(&b.handles),
        Col::Path => a.info.path.cmp(&b.info.path),
    }
}

/// Adds `r` to a running total. Percentages of the same GPU can overlap, so they are capped.
fn add(sum: &mut ProcRow, r: &ProcRow) {
    sum.cpu += r.cpu;
    sum.mem += r.mem;
    sum.read_bps += r.read_bps;
    sum.write_bps += r.write_bps;
    sum.gpu = (sum.gpu + r.gpu).min(100.0);
    sum.gpu_mem += r.gpu_mem;
    sum.net_rx += r.net_rx;
    sum.net_tx += r.net_tx;
    sum.threads += r.threads;
    sum.handles += r.handles;
    sum.has_window |= r.has_window;
    if r.status == Status::NotResponding || (sum.status == Status::Suspended && r.status == Status::Running) {
        sum.status = r.status;
    }
}

fn group_key(i: &ProcInfo) -> &str {
    if i.path.is_empty() { &i.name } else { &i.path }
}

pub struct AppTotal {
    pub info: Arc<ProcInfo>,
    pub cpu: f32,
    pub mem: u64,
    pub count: usize,
}

pub fn totals_by_app(rows: &[ProcRow]) -> Vec<AppTotal> {
    let mut by: HashMap<&str, usize> = HashMap::with_capacity(rows.len());
    let mut out: Vec<AppTotal> = Vec::new();
    for r in rows {
        let i = *by.entry(group_key(&r.info)).or_insert_with(|| {
            out.push(AppTotal { info: r.info.clone(), cpu: 0.0, mem: 0, count: 0 });
            out.len() - 1
        });
        out[i].cpu += r.cpu;
        out[i].mem += r.mem;
        out[i].count += 1;
    }
    out
}

const SECTIONS: [&str; 3] = ["Apps", "Background processes", "Windows processes"];

fn rebuild(st: &mut State, procs: &[ProcRow], describe: impl Fn(&str) -> Option<String>) {
    st.dirty = false;
    st.rows.clear();
    st.groups.clear();
    st.parents = parent_index(procs);
    st.keys = procs.iter().map(|p| p.info.key).collect();
    let q = st.search.trim().to_lowercase();
    let services = &st.services;
    let keep = |r: &ProcRow| {
        let side = match st.filter {
            Filter::All => true,
            Filter::User => r.info.kind == UserKind::User,
            Filter::System => r.info.kind == UserKind::System,
        };
        side && (q.is_empty()
            || r.info.name_lower.contains(&q)
            || r.info.key.pid.to_string().starts_with(&q)
            || r.info.path.to_lowercase().contains(&q)
            || r.info.user.to_lowercase().contains(&q)
            || describe(&r.info.path).is_some_and(|d| d.to_lowercase().contains(&q))
            || services.get(&r.info.key.pid).is_some_and(|s| s.to_lowercase().contains(&q)))
    };
    let mut names: HashMap<ProcKey, &str> = HashMap::new();
    if st.sort.0 == Col::Parent {
        let named = procs.iter().zip(&st.parents).filter_map(|(r, p)| Some((r.info.key, procs[(*p)?].info.name_lower.as_str())));
        names.extend(named);
    }
    let pname = |r: &ProcRow| names.get(&r.info.key).copied().unwrap_or("");
    let (col, desc) = st.sort;
    let order = |a: &ProcRow, b: &ProcRow| {
        let o = compare(a, b, col, pname);
        // Ties keep a fixed order, so idle rows don't shuffle on every refresh.
        (if desc { o.reverse() } else { o })
            .then_with(|| b.mem.cmp(&a.mem).then(a.info.key.cmp(&b.info.key)))
    };
    match st.view {
        View::List => {
            let mut v: Vec<usize> = (0..procs.len()).filter(|i| keep(&procs[*i])).collect();
            v.sort_by(|a, b| order(&procs[*a], &procs[*b]));
            st.rows.extend(v.into_iter().map(|i| Row::Proc(i, 0, false)));
        }
        View::Tree => {
            // A match keeps its ancestors visible so its place in the tree stays clear.
            let mut show = vec![false; procs.len()];
            for (i, p) in procs.iter().enumerate() {
                if keep(p) {
                    let mut c = Some(i);
                    while let Some(k) = c.filter(|k| !show[*k]) {
                        show[k] = true;
                        c = st.parents[k];
                    }
                }
            }
            let mut kids: Vec<Vec<usize>> = vec![vec![]; procs.len()];
            let mut roots = vec![];
            for i in (0..procs.len()).filter(|i| show[*i]) {
                match st.parents[i] {
                    Some(p) => kids[p].push(i),
                    None => roots.push(i),
                }
            }
            let sort = |v: &mut Vec<usize>| v.sort_by(|a, b| order(&procs[*b], &procs[*a]));
            sort(&mut roots);
            kids.iter_mut().for_each(sort);
            let mut stack: Vec<(usize, u16)> = roots.into_iter().map(|i| (i, 0)).collect();
            while let Some((i, d)) = stack.pop() {
                st.rows.push(Row::Proc(i, d, !kids[i].is_empty()));
                if !st.closed_tree.contains(&procs[i].info.key) || !q.is_empty() {
                    stack.extend(kids[i].iter().map(|k| (*k, d + 1)));
                }
            }
        }
        View::Apps => {
            let mut by: HashMap<&str, usize> = HashMap::new();
            for (i, r) in procs.iter().enumerate().filter(|(_, r)| keep(r)) {
                let k = group_key(&r.info);
                match by.get(k) {
                    Some(&g) => {
                        let g: &mut Group = &mut st.groups[g];
                        add(&mut g.sum, r);
                        g.members.push(i);
                    }
                    None => {
                        by.insert(k, st.groups.len());
                        st.groups.push(Group { key: k.to_owned(), sum: r.clone(), members: vec![i], section: 0 });
                    }
                }
            }
            for g in &mut st.groups {
                let win = g.sum.info.path.to_lowercase().starts_with(r"c:\windows\") || g.sum.info.path.is_empty();
                g.section = if g.sum.has_window { 0 } else if win { 2 } else { 1 };
                g.members.sort_by(|a, b| order(&procs[*a], &procs[*b]));
            }
            let mut idx: Vec<usize> = (0..st.groups.len()).collect();
            idx.sort_by(|a, b| {
                let (a, b) = (&st.groups[*a], &st.groups[*b]);
                a.section.cmp(&b.section).then_with(|| {
                    if col == Col::Name {
                        // Sort by the name that is displayed, which is the description when there is one.
                        let n = |g: &Group| describe(&g.sum.info.path).unwrap_or_else(|| g.sum.info.name.clone()).to_lowercase();
                        let o = n(a).cmp(&n(b));
                        if desc { o.reverse() } else { o }
                    } else {
                        order(&a.sum, &b.sum)
                    }
                })
            });
            let mut last = usize::MAX;
            for i in idx {
                let g = &st.groups[i];
                if g.section != last {
                    last = g.section;
                    let n = st.groups.iter().filter(|x| x.section == last).map(|x| x.members.len()).sum();
                    st.rows.push(Row::Section(last, n));
                }
                if g.members.len() == 1 {
                    st.rows.push(Row::Proc(g.members[0], 0, false));
                    continue;
                }
                st.rows.push(Row::Group(i));
                if st.open_groups.contains(&g.key) {
                    st.rows.extend(g.members.iter().map(|m| Row::Proc(*m, 1, false)));
                }
            }
        }
    }
}

fn row_sel(st: &State, procs: &[ProcRow], r: Row) -> Option<Sel> {
    match r {
        Row::Section(..) => None,
        Row::Group(g) => Some(Sel::Group(st.groups[g].key.clone())),
        Row::Proc(i, ..) => Some(Sel::Proc(procs[i].info.key)),
    }
}

/// Processes a selection stands for.
fn members<'a>(procs: &'a [ProcRow], s: &Sel) -> Vec<&'a ProcRow> {
    match s {
        Sel::Proc(k) => procs.iter().filter(|p| p.info.key == *k).collect(),
        Sel::Group(g) => procs.iter().filter(|p| group_key(&p.info) == g).collect(),
    }
}

fn started(ft: i64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    use windows::Win32::System::SystemInformation::GetLocalTime;
    if ft <= 0 {
        return String::new();
    }
    let f = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    let (mut u, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&f, &mut u).is_err() || SystemTimeToTzSpecificLocalTime(None, &u, &mut l).is_err() {
            return String::new();
        }
        let now = GetLocalTime();
        if (now.wYear, now.wMonth, now.wDay) == (l.wYear, l.wMonth, l.wDay) {
            format!("Today {:02}:{:02}", l.wHour, l.wMinute)
        } else {
            format!("{}-{:02}-{:02} {:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute)
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = app.theme.clone();
    if !std::mem::replace(&mut app.procs.services_asked, true) {
        app.load_services();
    }
    let mut st = std::mem::take(&mut app.procs);
    toolbar(app, &mut st, ui, &t);
    ui.add_space(4.0);

    // Holding Ctrl freezes the order, so a moving row can be clicked.
    let frozen = ui.input(|i| i.modifiers.ctrl) && !st.rows.is_empty() && app.dialog.is_none();
    if st.dirty && !frozen {
        rebuild(&mut st, &app.snap.procs, |p| app.icons.description(p).map(str::to_owned));
    } else if st.dirty {
        // Row indices refer to the previous snapshot, so map them to the same processes in this one.
        remap(&mut st, &app.snap.procs);
    }
    table(app, &mut st, ui, &t);
    keyboard(app, &mut st, ui);
    // `rebuild` may be needed again by something that happened inside this frame.
    st.dirty |= app.procs.dirty && !app.procs.rows.is_empty();
    app.procs = st;
}

/// Keeps the order on screen but points every row at fresh data.
fn remap(st: &mut State, procs: &[ProcRow]) {
    if st.keys.iter().eq(procs.iter().map(|p| &p.info.key)) {
        return;
    }
    let now: HashMap<ProcKey, usize> = procs.iter().enumerate().map(|(i, p)| (p.info.key, i)).collect();
    let keys = std::mem::replace(&mut st.keys, procs.iter().map(|p| p.info.key).collect());
    st.rows.retain_mut(|r| match r {
        Row::Proc(i, ..) => now.get(&keys[*i]).map(|n| *i = *n).is_some(),
        _ => true,
    });
    for g in &mut st.groups {
        g.members = g.members.iter().filter_map(|i| now.get(&keys[*i]).copied()).collect();
        let mut m = g.members.iter().map(|i| &procs[*i]);
        if let Some(first) = m.next() {
            g.sum = first.clone();
            m.for_each(|r| add(&mut g.sum, r));
        }
    }
    st.parents = parent_index(procs);
}

fn toolbar(app: &mut App, st: &mut State, ui: &mut Ui, t: &Theme) {
    ui.horizontal(|ui| {
        let title_w = ui.available_width().min(1000.0) * 0.2;
        ui.allocate_ui(vec2(title_w.max(110.0), 34.0), |ui| page_title(ui, t, "Processes", ""));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let list = st.sel.as_ref().map(|s| members(&app.snap.procs, s)).unwrap_or_default();
            let label = if list.len() > 1 { format!("End {} processes", list.len()) } else { "End process".into() };
            let kind = if list.is_empty() { Kind::Normal } else { Kind::Danger };
            if wide_button(ui, t, &label, kind, !list.is_empty(), 128.0).clicked() {
                let s = st.sel.clone().unwrap();
                ask_end(app, &s, false);
            }
            let w = (ui.available_width() - 330.0).clamp(130.0, 300.0);
            let r = search(ui, t, &mut st.search, "Name, PID, path or user", w, app.focus_search);
            st.dirty |= r.changed();
            if let Some(i) = segmented(ui, t, &["All", "User", "System"], st.filter as usize) {
                st.filter = [Filter::All, Filter::User, Filter::System][i];
                st.dirty = true;
            }
            if let Some(i) = segmented(ui, t, &["Apps", "List", "Tree"], st.view as usize) {
                st.view = [View::Apps, View::List, View::Tree][i];
                st.dirty = true;
            }
        });
    });
}

fn heat(t: &Theme, c: Color32, frac: f32) -> Option<Color32> {
    (frac > 0.004).then(|| c.gamma_multiply((0.07 + frac.sqrt() * 0.34).min(0.42) * if t.dark { 1.0 } else { 0.75 }))
}

fn table(app: &mut App, st: &mut State, ui: &mut Ui, t: &Theme) {
    let cols: Vec<Col> = Col::ALL.into_iter().filter(|c| !app.settings.hidden_cols.contains(c)).collect();
    let snap = &app.snap;
    let gpu = snap.gpus.first();
    let columns: Vec<Column> = cols
        .iter()
        .map(|c| {
            let (_, title, _, right) = c.spec();
            let mut k = Column::new(title, st.widths[*c as usize]);
            k.right = right;
            k.total = match c {
                Col::Cpu => pct(snap.cpu.total),
                Col::Mem => pct(snap.mem.used_pct()),
                Col::Gpu => opt(gpu.and_then(|g| g.util), pct),
                Col::GpuMem => opt(gpu.and_then(|g| g.vram_pct()), pct),
                Col::Disk => opt(snap.disks.iter().filter_map(|d| d.active).reduce(f32::max), pct),
                Col::Net => bits(snap.nets.iter().map(|n| n.rx_bps + n.tx_bps).max().unwrap_or(0)),
                _ => String::new(),
            };
            k.tip = match c {
                Col::Mem => "RAM only this process uses",
                Col::Disk => "Everything the process reads and writes, including files served from memory",
                Col::Net if !snap.proc_net => "Windows only shares network use per process with administrators",
                Col::GpuMem => "Dedicated GPU memory",
                _ => "",
            };
            k
        })
        .collect();
    let sort_i = cols.iter().position(|c| *c == st.sort.0).unwrap_or(usize::MAX);
    let row_h = if app.settings.compact { 23.0 } else { 29.0 };
    let reveal = std::mem::take(&mut st.reveal)
        .then(|| st.rows.iter().position(|r| row_sel(st, &snap.procs, *r) == st.sel))
        .flatten();

    let mut want: Vec<Arc<ProcInfo>> = Vec::new();
    let (icons, procs, st_ref) = (&app.icons, &snap.procs, &*st);
    let total_mem = snap.mem.total.max(1) as f32;
    let vram = gpu.map_or(1, |g| g.vram_total.max(1)) as f32;
    let tbl = Table { id: "procs", cols: &columns, sort: (sort_i, st.sort.1), rows: st.rows.len(), row_h, reveal };
    let out = tbl.show(ui, t, |p, r, i| {
        let row = st_ref.rows[i];
        let (d, depth, kids, group) = match row {
            Row::Section(s, n) => {
                let c = r.rect.shrink2(vec2(12.0, 0.0));
                text(p, c, &format!("{} ({n})", SECTIONS[s]), bold(12.5), t.accent, Align::Min);
                return;
            }
            Row::Group(g) => (&st_ref.groups[g].sum, 0, true, Some(&st_ref.groups[g])),
            Row::Proc(i, d, k) => (&procs[i], d, k, None),
        };
        let selected = match (&st_ref.sel, group) {
            (Some(Sel::Group(k)), Some(g)) => *k == g.key,
            (Some(Sel::Proc(k)), None) => *k == d.info.key,
            _ => false,
        };
        row_bg(p, r, t, selected);
        want.push(d.info.clone());
        for (ci, c) in cols.iter().enumerate() {
            let cell = r.cell(ci);
            if !p.clip_rect().intersects(cell) {
                continue;
            }
            let num = |s: &str, tint: Option<Color32>, dim: bool| {
                if let (Some(bg), false) = (tint, selected) {
                    p.rect_filled(r.full_cell(ci), 0, bg);
                }
                text(p, cell, s, body(13.0), if dim { t.weak } else { t.text }, Align::Max);
            };
            let left = |s: &str, col: Color32| {
                text(p, cell, s, body(13.0), col, Align::Min);
            };
            match c {
                Col::Name => {
                    let x = cell.left() + depth as f32 * 18.0;
                    if kids {
                        let open = match group {
                            Some(g) => st_ref.open_groups.contains(&g.key),
                            None => !st_ref.closed_tree.contains(&d.info.key),
                        };
                        let g = if open { glyph::DOWN } else { glyph::RIGHT };
                        p.text(pos2(x + 5.0, cell.center().y), Align2::CENTER_CENTER, g, icon(9.0), t.sub);
                    }
                    icons.paint(p, pos2(x + 25.0, cell.center().y), &d.info.path, t);
                    let mut tr = Rect::from_min_max(pos2(x + 41.0, cell.top()), cell.max);
                    // Members of an open group repeat the group's name, so they show the file name instead.
                    let desc = icons.description(&d.info.path).filter(|_| group.is_some() || (depth == 0 && st_ref.view == View::Apps));
                    let w = text(p, tr, desc.unwrap_or(&d.info.name), body(13.0), t.text, Align::Min);
                    tr.min.x += w + 7.0;
                    if let Some(g) = group {
                        text(p, tr, &format!("({})", g.members.len()), body(12.0), t.weak, Align::Min);
                    } else if let Some(s) = st_ref.services.get(&d.info.key.pid) {
                        text(p, tr, s, body(12.0), t.weak, Align::Min);
                    }
                }
                Col::Pid if group.is_some() => {}
                Col::Pid => num(&d.info.key.pid.to_string(), None, false),
                Col::Status => {
                    let col = match d.status {
                        Status::Running => t.sub,
                        Status::Suspended => t.warn,
                        Status::NotResponding => t.bad,
                    };
                    left(d.status.label(), col)
                }
                Col::Cpu => num(&pct(d.cpu), heat(t, t.cpu, d.cpu / 100.0), d.cpu < 0.05),
                Col::Mem => num(&bytes(d.mem), heat(t, t.mem, d.mem as f32 / total_mem), false),
                Col::MemPct => num(&pct(d.mem as f32 / total_mem * 100.0), None, false),
                Col::Gpu if !snap.proc_gpu => num(NONE, None, true),
                Col::Gpu => num(&pct(d.gpu), heat(t, t.gpu, d.gpu / 100.0), d.gpu < 0.05),
                Col::GpuMem if !snap.proc_gpu => num(NONE, None, true),
                Col::GpuMem => num(&bytes(d.gpu_mem), heat(t, t.vram, d.gpu_mem as f32 / vram), d.gpu_mem == 0),
                Col::Disk => {
                    let v = d.read_bps + d.write_bps;
                    num(&rate(v), heat(t, t.disk, v as f32 / 5e8), v < 1024)
                }
                Col::Net if !snap.proc_net => num(NONE, None, true),
                Col::Net => {
                    let v = d.net_rx + d.net_tx;
                    num(&bits(v), heat(t, t.net, v as f32 / 1.25e8), v < 125)
                }
                Col::User => left(if d.info.user.is_empty() { NONE } else { &d.info.user }, t.sub),
                Col::Parent => {
                    if let Row::Proc(i, ..) = row
                        && let Some(q) = st_ref.parents.get(i).copied().flatten().and_then(|q| procs.get(q))
                    {
                        left(&format!("{} ({})", q.info.name, q.info.key.pid), t.sub)
                    }
                }
                Col::Started if group.is_some() => {}
                Col::Started => left(&started(d.info.key.created), t.sub),
                Col::Threads => num(&d.threads.to_string(), None, false),
                Col::Handles => num(&d.handles.to_string(), None, false),
                Col::Path => left(if d.info.path.is_empty() { NONE } else { &d.info.path }, t.sub),
            }
        }
    });

    if st.rows.is_empty() {
        centered_note(ui, t, ui.min_rect().translate(vec2(0.0, 60.0)), if snap.procs.is_empty() { "Reading processes..." } else { "No process matches." });
    }
    if let Some(i) = out.sort {
        let c = cols[i];
        st.sort = if st.sort.0 == c { (c, !st.sort.1) } else { (c, c.descending_first()) };
        st.dirty = true;
        ui.ctx().request_repaint();
    }
    if let Some((i, w)) = out.resized {
        st.widths[cols[i] as usize] = w;
    }
    if let Some((i, pos)) = out.clicked {
        let depth = if let Row::Proc(_, d, _) = st.rows[i] { d } else { 0 };
        let arrow = pos.x < 26.0 + depth as f32 * 18.0;
        let sel = row_sel(st, &app.snap.procs, st.rows[i]);
        if arrow {
            flip(st, &app.snap.procs, i);
        }
        st.sel = sel;
        if let Some(b) = &out.body {
            b.request_focus();
        }
    }
    if let Some(i) = out.double {
        match st.rows[i] {
            Row::Proc(p, ..) => app.dialog = Some(details(app, p)),
            _ => flip(st, &app.snap.procs, i),
        }
    }
    if let Some(i) = out.secondary {
        st.menu = row_sel(st, &app.snap.procs, st.rows[i]);
        st.sel = st.menu.clone();
    }
    if let Some(b) = &out.body
        && let Some(target) = st.menu.clone()
    {
        Popup::context_menu(b).show(|ui| menu(app, st, ui, &target));
    }
    for i in want {
        app.want_meta(&i.path);
    }
}

fn flip(st: &mut State, procs: &[ProcRow], i: usize) {
    match st.rows[i] {
        Row::Group(g) => {
            let k = st.groups[g].key.clone();
            if !st.open_groups.remove(&k) {
                st.open_groups.insert(k);
            }
        }
        Row::Proc(p, _, true) => {
            let k = procs[p].info.key;
            if !st.closed_tree.remove(&k) {
                st.closed_tree.insert(k);
            }
        }
        _ => return,
    }
    st.dirty = true;
}

fn keyboard(app: &mut App, st: &mut State, ui: &mut Ui) {
    if app.dialog.is_some() || Popup::is_any_open(ui.ctx()) || ui.ctx().text_edit_focused() {
        return;
    }
    let press = |k| ui.input(|i| i.key_pressed(k));
    let page = 20;
    let step: i32 = if press(Key::ArrowDown) {
        1
    } else if press(Key::ArrowUp) {
        -1
    } else if press(Key::PageDown) {
        page
    } else if press(Key::PageUp) {
        -page
    } else {
        0
    };
    let cur = st.sel.as_ref().and_then(|s| st.rows.iter().position(|r| row_sel(st, &app.snap.procs, *r).as_ref() == Some(s)));
    if step != 0 && !st.rows.is_empty() {
        let n = st.rows.len() as i32;
        let mut i = cur.map_or(0, |c| c as i32 + step).clamp(0, n - 1);
        // Section headings can't be selected.
        while (0..n).contains(&i) && matches!(st.rows[i as usize], Row::Section(..)) {
            i += step.signum();
        }
        if (0..n).contains(&i) {
            st.sel = row_sel(st, &app.snap.procs, st.rows[i as usize]);
            st.reveal = true;
            ui.ctx().request_repaint();
        }
    }
    let Some(i) = cur else { return };
    let open = match st.rows[i] {
        Row::Group(g) => Some(st.open_groups.contains(&st.groups[g].key)),
        Row::Proc(p, _, true) => Some(!st.closed_tree.contains(&app.snap.procs[p].info.key)),
        _ => None,
    };
    if (press(Key::ArrowRight) && open == Some(false)) || (press(Key::ArrowLeft) && open == Some(true)) {
        flip(st, &app.snap.procs, i);
        ui.ctx().request_repaint();
    }
    let sel = st.sel.clone().unwrap();
    if press(Key::Delete) {
        ask_end(app, &sel, false);
    }
    if press(Key::Enter) {
        match st.rows[i] {
            Row::Proc(p, ..) => app.dialog = Some(details(app, p)),
            _ => flip(st, &app.snap.procs, i),
        }
    }
    if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
        copy(app, ui.ctx(), &sel);
    }
}

fn target(r: &ProcRow) -> ActionTarget {
    (r.info.name.clone(), r.info.key)
}

/// Every way of ending something passes through here, and always asks first.
fn ask_end(app: &mut App, sel: &Sel, tree: bool) {
    let procs = &app.snap.procs;
    let mut list = members(procs, sel);
    if tree && let Some(root) = list.first().map(|r| r.info.key) {
        let keys = tree_of(procs, root);
        list = keys.iter().filter_map(|k| procs.iter().find(|p| p.info.key == *k)).collect();
    }
    let Some(first) = list.first() else { return };
    let name = match sel {
        Sel::Group(_) => app.icons.description(&first.info.path).unwrap_or(&first.info.name).to_owned(),
        Sel::Proc(_) => first.info.name.clone(),
    };
    let risks: Vec<Risk> = list.iter().map(|r| actions::risk(&r.info.name_lower, r.info.key)).collect();
    if let Some(i) = risks.iter().position(|r| *r == Risk::Vital) {
        let v = &list[i].info.name;
        app.dialog = Some(Dialog::Notice {
            title: format!("{name} can't be ended"),
            text: if list.len() > 1 && *v != name {
                format!("It includes {v}, which Windows needs to keep running. Ending it would crash or restart your PC.")
            } else {
                "Windows needs it to keep running. Ending it would crash or restart your PC.".into()
            },
        });
        return;
    }
    let mut warning = None;
    if risks.contains(&Risk::Important) {
        warning = Some("This is part of Windows. Ending it can close other things or make Windows unstable until you restart.".into());
    }
    if list.iter().any(|r| r.info.key.pid == std::process::id()) {
        warning = Some("This includes Task Manager X itself, which will close.".into());
    }
    let n = list.len();
    app.dialog = Some(Dialog::Confirm(Confirm {
        title: if n > 1 { format!("End {name} and its {n} processes?") } else { format!("End {name}?") },
        text: "Unsaved work in it will be lost.".into(),
        warning,
        button: if n > 1 { format!("End {n} processes") } else { "End process".into() },
        danger: true,
        action: Action::End(list.into_iter().map(target).collect()),
    }));
}

fn menu(app: &mut App, st: &mut State, ui: &mut Ui, sel: &Sel) {
    let t = app.theme.clone();
    ui.set_min_width(210.0);
    let list = members(&app.snap.procs, sel);
    let Some(first) = list.first().map(|r| (*r).clone()) else {
        ui.label(RichText::new("This process has ended").color(t.sub));
        return;
    };
    let single = matches!(sel, Sel::Proc(_));
    let has_path = !first.info.path.is_empty();
    let item = |ui: &mut Ui, on: bool, s: &str| ui.add_enabled(on, Button::new(s).frame_when_inactive(false)).clicked();
    ui.spacing_mut().item_spacing.y = 1.0;
    let mut done = false;
    if item(ui, true, if single { "End process" } else { "End all of its processes" }) {
        ask_end(app, sel, false);
        done = true;
    }
    if single {
        if item(ui, true, "End process tree") {
            ask_end(app, sel, true);
            done = true;
        }
        let risk = actions::risk(&first.info.name_lower, first.info.key);
        let why = actions::restart_blocker(&first.info.path, first.info.kind == UserKind::User, risk);
        let r = ui.add_enabled(why.is_none(), Button::new("Restart process").frame_when_inactive(false));
        if r.clicked() {
            app.dialog = Some(Dialog::Confirm(Confirm {
                title: format!("Restart {}?", first.info.name),
                text: "It is ended and started again with the same command line. Unsaved work in it will be lost.".into(),
                warning: None,
                button: "Restart process".into(),
                danger: true,
                action: Action::Restart(target(&first), first.info.path.clone()),
            }));
            done = true;
        }
        if let Some(w) = why {
            r.on_disabled_hover_text(format!("Can't be restarted here: {w}"));
        }
        ui.separator();
        if first.status == Status::Suspended {
            if item(ui, true, "Resume") {
                app.act(Action::Resume(target(&first)));
                done = true;
            }
        } else if item(ui, risk != Risk::Vital, "Suspend") {
            app.dialog = Some(Dialog::Confirm(Confirm {
                title: format!("Suspend {}?", first.info.name),
                text: "It stops responding until you resume it from this menu.".into(),
                warning: (risk == Risk::Important).then(|| "This is part of Windows. Suspending it can freeze your desktop.".into()),
                button: "Suspend".into(),
                danger: risk == Risk::Important,
                action: Action::Suspend(target(&first)),
            }));
            done = true;
        }
        ui.menu_button("Priority", |ui| {
            let now = actions::priority(first.info.key);
            for (label, p) in actions::PRIORITIES {
                let mark = if now == Some(p.0) { format!("{label}  (current)") } else { label.to_owned() };
                if item(ui, risk != Risk::Vital, &mark) {
                    app.act(Action::Priority(target(&first), label, p));
                    ui.close();
                }
            }
        });
    } else {
        let Sel::Group(k) = sel else { return };
        let open = st.open_groups.contains(k);
        if item(ui, true, if open { "Collapse" } else { "Expand" }) {
            if !st.open_groups.remove(k) {
                st.open_groups.insert(k.clone());
            }
            st.dirty = true;
            done = true;
        }
    }
    ui.separator();
    if item(ui, has_path, "Open file location") {
        app.act(Action::Reveal(first.info.path.clone()));
        done = true;
    }
    if item(ui, true, "Copy details") {
        copy(app, ui.ctx(), sel);
        done = true;
    }
    if item(ui, has_path, "File properties") {
        app.act(Action::FileProperties(first.info.path.clone()));
        done = true;
    }
    if single && item(ui, true, "Process details") {
        if let Some(i) = app.snap.procs.iter().position(|p| p.info.key == first.info.key) {
            app.dialog = Some(details(app, i));
        }
        done = true;
    }
    if done {
        ui.close();
    }
}

fn copy(app: &mut App, ctx: &Context, sel: &Sel) {
    let mut s = String::from("Name\tPID\tCPU\tMemory\tStatus\tUser\tPath\r\n");
    let v = members(&app.snap.procs, sel);
    for r in &v {
        s += &format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\r\n",
            r.info.name,
            r.info.key.pid,
            pct(r.cpu),
            bytes(r.mem),
            r.status.label(),
            r.info.user,
            r.info.path
        );
    }
    let n = v.len();
    ctx.copy_text(s);
    app.toast(if n == 1 { "Copied process details".into() } else { format!("Copied {n} processes") }, false, false);
}

pub struct Details {
    key: ProcKey,
    command: Option<String>,
    parent: String,
    children: usize,
}

fn details(app: &App, i: usize) -> Dialog {
    let procs = &app.snap.procs;
    let parents = parent_index(procs);
    let key = procs[i].info.key;
    Dialog::Process(Box::new(Details {
        key,
        command: actions::command_line(key),
        parent: parents[i].map_or_else(
            || format!("{} (ended)", procs[i].info.ppid),
            |p| format!("{} ({})", procs[p].info.name, procs[p].info.key.pid),
        ),
        children: parents.iter().filter(|p| **p == Some(i)).count(),
    }))
}

/// Returns whether to close.
pub fn details_ui(app: &mut App, ui: &mut Ui, d: &Details) -> bool {
    let t = app.theme.clone();
    ui.set_width(540.0);
    let Some(r) = app.snap.procs.iter().find(|p| p.info.key == d.key).cloned() else {
        ui.label(RichText::new("This process has ended").font(bold(17.0)));
        ui.add_space(10.0);
        return button(ui, &t, "Close", Kind::Primary, true).clicked();
    };
    let meta = app.icons.map.get(&r.info.path).cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        let (ic, _) = ui.allocate_exact_size(vec2(ICON + 4.0, 24.0), Sense::hover());
        app.icons.paint(ui.painter(), ic.center(), &r.info.path, &t);
        ui.label(RichText::new(&r.info.name).font(bold(17.0)));
        ui.label(RichText::new(&meta.description).color(t.sub));
    });
    ui.add_space(6.0);
    let threads = Duration100(r.cpu_time);
    kv_grid(
        ui,
        &t,
        &[
            kv("PID", d.key.pid.to_string()),
            kv("Status", r.status.label()),
            kv("CPU", pct(r.cpu)),
            kv("Memory", bytes(r.mem)),
            kv("Working set", bytes(r.working_set)),
            kv("Committed", bytes(r.commit)),
            kv("CPU time", threads.text()),
            kv("Threads", r.threads.to_string()),
            kv("Handles", r.handles.to_string()),
        ],
    );
    ui.add_space(2.0);
    let line_item = |ui: &mut Ui, k: &str, v: &str| {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(100.0, 18.0), Layout::left_to_right(Align::Min), |ui| {
                ui.set_min_width(100.0);
                ui.label(RichText::new(k).color(t.sub));
            });
            let v = if v.is_empty() { NONE } else { v };
            ui.add(Label::new(v).wrap().selectable(true));
        });
    };
    ScrollArea::vertical().max_height(230.0).auto_shrink([false, true]).show(ui, |ui| {
        line_item(ui, "Path", &r.info.path);
        line_item(ui, "Command line", d.command.as_deref().unwrap_or(""));
        line_item(ui, "Publisher", &meta.company);
        line_item(ui, "Version", &meta.version);
        line_item(ui, "User", &r.info.user);
        line_item(ui, "Parent", &d.parent);
        line_item(ui, "Child processes", &d.children.to_string());
        line_item(ui, "Started", &started(d.key.created));
    });
    ui.add_space(12.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let close = button(ui, &t, "Close", Kind::Primary, true).clicked();
        if button(ui, &t, "Open file location", Kind::Normal, !r.info.path.is_empty()).clicked() {
            app.act(Action::Reveal(r.info.path.clone()));
        }
        if button(ui, &t, "End process", Kind::Normal, true).clicked() {
            ask_end(app, &Sel::Proc(d.key), false);
        }
        close
    })
    .inner
}

/// Time in 100 ns units.
struct Duration100(i64);
impl Duration100 {
    fn text(&self) -> String {
        let s = self.0 / 10_000_000;
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, ppid: u32, name: &str, path: &str, cpu: f32, win: bool) -> ProcRow {
        let info = ProcInfo {
            key: ProcKey { pid, created: pid as i64 },
            ppid,
            name: name.into(),
            name_lower: name.to_lowercase(),
            path: path.into(),
            ..Default::default()
        };
        ProcRow { info: Arc::new(info), cpu, mem: 100, has_window: win, ..Default::default() }
    }

    fn sample() -> Vec<ProcRow> {
        vec![
            row(10, 0, "shell.exe", r"C:\Windows\shell.exe", 1.0, false),
            row(20, 10, "app.exe", r"D:\app.exe", 2.0, true),
            row(21, 20, "app.exe", r"D:\app.exe", 5.0, false),
            row(30, 10, "tool.exe", r"D:\tool.exe", 9.0, false),
        ]
    }

    fn pids(st: &State, p: &[ProcRow]) -> Vec<u32> {
        st.rows.iter().filter_map(|r| if let Row::Proc(i, ..) = r { Some(p[*i].info.key.pid) } else { None }).collect()
    }

    #[test]
    fn list_sorts_and_filters() {
        let p = sample();
        let mut st = State { view: View::List, ..Default::default() };
        rebuild(&mut st, &p, |_| None);
        assert_eq!(pids(&st, &p), [30, 21, 20, 10]);
        st.sort = (Col::Pid, false);
        st.search = "APP".into();
        rebuild(&mut st, &p, |_| None);
        assert_eq!(pids(&st, &p), [20, 21]);
    }

    #[test]
    fn groups_add_up_and_expand() {
        let p = sample();
        let mut st = State::default();
        rebuild(&mut st, &p, |_| None);
        assert_eq!(st.rows[0], Row::Section(0, 2));
        assert!(matches!(st.rows[1], Row::Group(g) if st.groups[g].sum.cpu == 7.0));
        assert_eq!(pids(&st, &p), [30, 10]);
        st.open_groups.insert(r"D:\app.exe".into());
        rebuild(&mut st, &p, |_| None);
        assert_eq!(pids(&st, &p), [21, 20, 30, 10]);
    }

    #[test]
    fn frozen_order_follows_processes() {
        let mut p = sample();
        let mut st = State { view: View::List, ..Default::default() };
        rebuild(&mut st, &p, |_| None);
        p.remove(1);
        p.reverse();
        remap(&mut st, &p);
        assert_eq!(pids(&st, &p), [30, 21, 10]);
    }

    #[test]
    fn tree_nests_and_keeps_ancestors() {
        let p = sample();
        let mut st = State { view: View::Tree, sort: (Col::Pid, false), ..Default::default() };
        rebuild(&mut st, &p, |_| None);
        assert_eq!(st.rows, [Row::Proc(0, 0, true), Row::Proc(1, 1, true), Row::Proc(2, 2, false), Row::Proc(3, 1, false)]);
        st.search = "21".into();
        rebuild(&mut st, &p, |_| None);
        assert_eq!(pids(&st, &p), [10, 20, 21]);
        st.search.clear();
        st.closed_tree.insert(p[1].info.key);
        rebuild(&mut st, &p, |_| None);
        assert_eq!(pids(&st, &p), [10, 20, 30]);
    }
}
