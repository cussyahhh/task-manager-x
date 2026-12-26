//! Process enumeration.
//!
//! A single NtQuerySystemInformation call returns every process with its times, memory and I/O
//! counters, so a refresh does not open a handle per process. Things that never change (name, path,
//! user) are looked up once per process and shared between snapshots through an `Arc`.

use super::gpu::ProcGpu;
use super::win::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, PWSTR};

/// PIDs are reused, so a process is identified by PID plus creation time.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct ProcKey {
    pub pid: u32,
    pub created: i64,
}

#[derive(Debug, Default)]
pub struct ProcInfo {
    pub key: ProcKey,
    pub ppid: u32,
    pub session: u32,
    pub name: String,
    pub name_lower: String,
    /// Empty when Windows does not disclose it.
    pub path: String,
    pub user: Arc<str>,
    pub kind: UserKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UserKind {
    /// Runs as the signed-in user.
    #[default]
    User,
    /// Runs as Windows itself or a service account.
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    #[default]
    Running,
    Suspended,
    NotResponding,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Suspended => "Suspended",
            Self::NotResponding => "Not responding",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProcRow {
    pub info: Arc<ProcInfo>,
    /// Share of the whole CPU, 0..=100.
    pub cpu: f32,
    /// Private working set: RAM only this process uses. Same figure as Task Manager's Memory column.
    pub mem: u64,
    pub working_set: u64,
    pub commit: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    pub gpu: f32,
    pub gpu_mem: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub threads: u32,
    pub handles: u32,
    pub cpu_time: i64,
    pub status: Status,
    pub has_window: bool,
}

/// SYSTEM_PROCESS_INFORMATION, x64.
#[repr(C)]
struct Spi {
    next: u32,
    threads: u32,
    ws_private: i64,
    hard_faults: u32,
    threads_peak: u32,
    cycles: u64,
    created: i64,
    user: i64,
    kernel: i64,
    name: UNICODE_STRING,
    base_priority: i32,
    pid: usize,
    ppid: usize,
    handles: u32,
    session: u32,
    unique_key: usize,
    peak_virtual: usize,
    virtual_size: usize,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    quotas: [usize; 4],
    pagefile: usize,
    peak_pagefile: usize,
    private_pages: usize,
    ops: [i64; 3],
    read_bytes: i64,
    write_bytes: i64,
    other_bytes: i64,
}

/// SYSTEM_THREAD_INFORMATION, x64.
#[repr(C)]
struct Sti {
    times: [i64; 3],
    wait_time: u32,
    start: usize,
    client: [usize; 2],
    priority: i32,
    base_priority: i32,
    switches: u32,
    state: u32,
    wait_reason: u32,
}

const _: () = assert!(size_of::<Spi>() == 256 && size_of::<Sti>() == 80);

struct Prev {
    info: Arc<ProcInfo>,
    cpu: i64,
    read: i64,
    write: i64,
    tick: u32,
}

pub struct ProcCollector {
    buf: Vec<u64>,
    prev: HashMap<ProcKey, Prev>,
    last: Option<Instant>,
    tick: u32,
    logical: f32,
    windows: HashMap<u32, bool>,
    users: UserCache,
    drives: Vec<(String, String)>,
}

/// Account lookups are slow, so each SID is resolved once.
#[derive(Default)]
struct UserCache {
    by_sid: HashMap<Vec<u8>, (Arc<str>, UserKind)>,
    /// Fallback for processes we may not open, from the session service.
    by_pid: HashMap<u32, (Arc<str>, UserKind)>,
    me: Vec<u8>,
}

fn token_user(h: HANDLE) -> Option<Vec<u8>> {
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(h, TOKEN_QUERY, &mut tok).ok()?;
        let tok = Handle(tok);
        let mut buf = [0u64; 16];
        let mut len = 0;
        GetTokenInformation(tok.0, TokenUser, Some(buf.as_mut_ptr() as *mut _), size_of_val(&buf) as u32, &mut len)
            .ok()?;
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        Some(sid_bytes(tu.User.Sid))
    }
}

unsafe fn sid_bytes(sid: PSID) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(sid.0 as *const u8, GetLengthSid(sid) as usize).to_vec() }
}

impl UserCache {
    fn new() -> Self {
        Self { me: token_user(unsafe { GetCurrentProcess() }).unwrap_or_default(), ..Default::default() }
    }

    fn resolve(&mut self, sid: Vec<u8>) -> (Arc<str>, UserKind) {
        if let Some(v) = self.by_sid.get(&sid) {
            return v.clone();
        }
        let (mut name, mut dom) = ([0u16; 256], [0u16; 256]);
        let (mut nl, mut dl) = (256, 256);
        let mut usage = SID_NAME_USE::default();
        let ok = unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                PSID(sid.as_ptr() as *mut _),
                Some(PWSTR(name.as_mut_ptr())),
                &mut nl,
                Some(PWSTR(dom.as_mut_ptr())),
                &mut dl,
                &mut usage,
            )
            .is_ok()
        };
        // Authority 5 with a first sub-authority of 21 is a real local or domain account.
        let person = sid == self.me || (sid.len() > 12 && sid[7] == 5 && sid[8] == 21);
        let kind = if person { UserKind::User } else { UserKind::System };
        let v: (Arc<str>, _) = (if ok { from_wide(&name) } else { String::new() }.into(), kind);
        self.by_sid.insert(sid, v.clone());
        v
    }

    fn load_sessions(&mut self) {
        self.by_pid.clear();
        unsafe {
            let (mut info, mut n) = (std::ptr::null_mut(), 0);
            if WTSEnumerateProcessesW(None, 0, 1, &mut info, &mut n).is_err() {
                return;
            }
            for p in std::slice::from_raw_parts(info, n as usize) {
                if !p.pUserSid.0.is_null() && IsValidSid(p.pUserSid).as_bool() {
                    let u = self.resolve(sid_bytes(p.pUserSid));
                    self.by_pid.insert(p.ProcessId, u);
                }
            }
            WTSFreeMemory(info as *mut _);
        }
    }
}

/// Maps `\Device\HarddiskVolume3` style prefixes to drive letters.
fn drive_map() -> Vec<(String, String)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let d = format!("{}:", (b'A' + i) as char);
            let w = wide(&d);
            let mut buf = [0u16; 512];
            let n = unsafe { QueryDosDeviceW(PCWSTR(w.as_ptr()), Some(&mut buf)) };
            (n > 0).then(|| (from_wide(&buf) + "\\", d + "\\"))
        })
        .collect()
}

pub fn dos_path(nt: &str, drives: &[(String, String)]) -> String {
    for (dev, letter) in drives {
        if let Some(rest) = nt.strip_prefix(dev.as_str()) {
            return format!("{letter}{rest}");
        }
    }
    match nt.strip_prefix(r"\Device\Mup\") {
        Some(rest) => format!(r"\\{rest}"),
        None if nt.starts_with(r"\SystemRoot\") => nt.replacen(r"\SystemRoot", r"C:\Windows", 1),
        None => nt.to_owned(),
    }
}

/// Image path of any process, including ones we are not allowed to open.
fn image_path(pid: u32, drives: &[(String, String)]) -> String {
    #[repr(C)]
    struct Info {
        pid: usize,
        name: UNICODE_STRING,
    }
    let mut buf = [0u16; 1024];
    let mut i = Info {
        pid: pid as usize,
        name: UNICODE_STRING { Length: 0, MaximumLength: 2048, Buffer: PWSTR(buf.as_mut_ptr()) },
    };
    let r = unsafe { NtQuerySystemInformation(88, &mut i as *mut _ as *mut u8, size_of::<Info>() as u32, &mut 0) };
    if r < 0 || i.name.Length == 0 {
        return String::new();
    }
    let path = dos_path(&String::from_utf16_lossy(&buf[..i.name.Length as usize / 2]), drives);
    // Kernel-only processes such as "vmmem" report a bare name instead of a file.
    if path.contains('\\') { path } else { String::new() }
}

/// PID -> is hung, for every process owning a normal visible window.
fn window_owners(map: &mut HashMap<u32, bool>) {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let map = &mut *(l.0 as *mut HashMap<u32, bool>);
            if !IsWindowVisible(h).as_bool()
                || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid())
                || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
                || GetWindowTextLengthW(h) == 0
            {
                return true.into();
            }
            let mut cloaked = 0u32;
            _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if cloaked == 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let hung = IsHungAppWindow(h).as_bool();
                map.entry(pid).and_modify(|v| *v |= hung).or_insert(hung);
            }
        }
        true.into()
    }
    map.clear();
    unsafe { _ = EnumWindows(Some(cb), LPARAM(map as *mut _ as isize)) };
}

impl ProcCollector {
    pub fn new(logical: usize) -> Self {
        Self {
            buf: vec![0; 128 * 1024],
            prev: HashMap::new(),
            last: None,
            tick: 0,
            logical: logical.max(1) as f32,
            windows: HashMap::new(),
            users: UserCache::new(),
            drives: drive_map(),
        }
    }

    /// The raw system call on its own, for benchmarks. Returns the number of bytes used.
    pub fn query(&mut self) -> usize {
        loop {
            let mut ret = 0;
            let len = (self.buf.len() * 8) as u32;
            let r = unsafe { NtQuerySystemInformation(5, self.buf.as_mut_ptr() as *mut u8, len, &mut ret) };
            if r == NT_LENGTH_MISMATCH {
                // Leave headroom so a handful of new processes does not force another round.
                self.buf.resize(ret.max(len) as usize / 8 + 16 * 1024, 0);
                continue;
            }
            return if r >= 0 { ret as usize } else { 0 };
        }
    }

    /// Refills `out` in place, reusing its allocation.
    pub fn sample(&mut self, out: &mut Vec<ProcRow>, gpu: &HashMap<u32, ProcGpu>, net: &HashMap<u32, (u64, u64)>) {
        if self.query() == 0 {
            return;
        }
        let now = Instant::now();
        let secs = self.last.map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        self.last = Some(now);
        self.tick = self.tick.wrapping_add(1);
        window_owners(&mut self.windows);
        out.clear();
        let mut sessions_loaded = false;

        let mut p = self.buf.as_ptr() as *const u8;
        loop {
            let s = unsafe { &*(p as *const Spi) };
            let key = ProcKey { pid: s.pid as u32, created: s.created };
            if key.pid != 0 {
                let cpu = s.user + s.kernel;
                if !self.prev.contains_key(&key) {
                    let info = Self::describe(s, key, &self.drives, &mut self.users, &mut sessions_loaded);
                    let v = Prev { info: Arc::new(info), cpu, read: s.read_bytes, write: s.write_bytes, tick: 0 };
                    self.prev.insert(key, v);
                }
                let pr = self.prev.get_mut(&key).unwrap();
                let rate = |a: i64, b: i64| if secs > 0.0 { ((a - b).max(0) as f64 / secs) as u64 } else { 0 };
                let threads = unsafe { std::slice::from_raw_parts(p.add(256) as *const Sti, s.threads as usize) };
                let suspended = !threads.is_empty() && threads.iter().all(|t| t.state == 5 && t.wait_reason == 5);
                let win = self.windows.get(&key.pid).copied();
                let g = gpu.get(&key.pid).copied().unwrap_or_default();
                let n = net.get(&key.pid).copied().unwrap_or_default();
                out.push(ProcRow {
                    info: pr.info.clone(),
                    cpu: if secs > 0.0 {
                        ((cpu - pr.cpu).max(0) as f64 / (secs * 1e7) * 100.0 / self.logical as f64).min(100.0) as f32
                    } else {
                        0.0
                    },
                    mem: s.ws_private.max(0) as u64,
                    working_set: s.ws as u64,
                    commit: s.private_pages as u64,
                    read_bps: rate(s.read_bytes, pr.read),
                    write_bps: rate(s.write_bytes, pr.write),
                    gpu: g.util,
                    gpu_mem: g.dedicated,
                    net_rx: n.0,
                    net_tx: n.1,
                    threads: s.threads,
                    handles: s.handles,
                    cpu_time: cpu,
                    status: match (suspended, win) {
                        (true, _) => Status::Suspended,
                        (_, Some(true)) => Status::NotResponding,
                        _ => Status::Running,
                    },
                    has_window: win.is_some(),
                });
                (pr.cpu, pr.read, pr.write, pr.tick) = (cpu, s.read_bytes, s.write_bytes, self.tick);
            }
            if s.next == 0 {
                break;
            }
            p = unsafe { p.add(s.next as usize) };
        }
        let tick = self.tick;
        self.prev.retain(|_, v| v.tick == tick);
    }

    fn describe(
        s: &Spi,
        key: ProcKey,
        drives: &[(String, String)],
        users: &mut UserCache,
        sessions_loaded: &mut bool,
    ) -> ProcInfo {
        let name = if s.name.Buffer.is_null() {
            "System".to_owned()
        } else {
            let n = s.name.Length as usize / 2;
            unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(s.name.Buffer.0, n)) }
        };
        let sid = unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, key.pid).ok().map(Handle).and_then(|h| token_user(h.0))
        };
        let (user, kind) = match sid {
            Some(sid) => users.resolve(sid),
            None => {
                // One bulk query covers every process we were refused, at most once per refresh.
                if !std::mem::replace(sessions_loaded, true) {
                    users.load_sessions();
                }
                users.by_pid.get(&key.pid).cloned().unwrap_or((
                    if key.pid == 4 || s.session == 0 { "SYSTEM".into() } else { "".into() },
                    UserKind::System,
                ))
            }
        };
        ProcInfo {
            key,
            ppid: s.ppid as u32,
            session: s.session,
            name_lower: name.to_lowercase(),
            path: if key.pid == 4 { String::new() } else { image_path(key.pid, drives) },
            name,
            user,
            kind,
        }
    }
}

/// Parent links, ignoring a "parent" that started after its child: that PID was reused.
pub fn parent_index(rows: &[ProcRow]) -> Vec<Option<usize>> {
    let by_pid: HashMap<u32, usize> = rows.iter().enumerate().map(|(i, r)| (r.info.key.pid, i)).collect();
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let p = *by_pid.get(&r.info.ppid)?;
            (p != i && rows[p].info.key.created <= r.info.key.created).then_some(p)
        })
        .collect()
}

/// `root` followed by all of its descendants, parents before children.
pub fn tree_of(rows: &[ProcRow], root: ProcKey) -> Vec<ProcKey> {
    let parents = parent_index(rows);
    let mut out = vec![root];
    let mut seen: HashSet<ProcKey> = out.iter().copied().collect();
    let mut i = 0;
    while i < out.len() {
        for (c, p) in parents.iter().enumerate() {
            if p.is_some_and(|p| rows[p].info.key == out[i]) && seen.insert(rows[c].info.key) {
                out.push(rows[c].info.key);
            }
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, ppid: u32, created: i64) -> ProcRow {
        let info = ProcInfo { key: ProcKey { pid, created }, ppid, ..Default::default() };
        ProcRow { info: Arc::new(info), ..Default::default() }
    }

    #[test]
    fn tree_ignores_reused_parent_pid() {
        // 30 claims parent 20, but 20 started later, so it is an unrelated process.
        let rows = [row(10, 0, 1), row(20, 10, 5), row(30, 20, 3), row(40, 20, 6)];
        let t: Vec<u32> = tree_of(&rows, rows[0].info.key).iter().map(|k| k.pid).collect();
        assert_eq!(t, [10, 20, 40]);
    }

    #[test]
    fn tree_survives_cycles() {
        let rows = [row(10, 20, 1), row(20, 10, 1)];
        assert_eq!(tree_of(&rows, rows[0].info.key).len(), 2);
    }

    #[test]
    fn nt_paths() {
        let d = [(r"\Device\HarddiskVolume3\".to_owned(), r"C:\".to_owned())];
        assert_eq!(dos_path(r"\Device\HarddiskVolume3\a\b.exe", &d), r"C:\a\b.exe");
        assert_eq!(dos_path(r"\Device\HarddiskVolume30\b.exe", &d), r"\Device\HarddiskVolume30\b.exe");
        assert_eq!(dos_path(r"\Device\Mup\srv\s\b.exe", &d), r"\\srv\s\b.exe");
    }

    #[test]
    fn finds_this_process() {
        let mut c = ProcCollector::new(4);
        let mut v = Vec::new();
        c.sample(&mut v, &HashMap::new(), &HashMap::new());
        let me = v.iter().find(|r| r.info.key.pid == std::process::id()).expect("own process listed");
        assert!(me.mem > 0 && me.working_set >= me.mem);
        assert_eq!(me.info.kind, UserKind::User);
        assert!(!me.info.user.is_empty());
        let exe = std::env::current_exe().unwrap();
        assert!(me.info.path.eq_ignore_ascii_case(exe.to_str().unwrap()), "{} vs {exe:?}", me.info.path);
    }
}
