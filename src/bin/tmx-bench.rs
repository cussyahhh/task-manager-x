//! Repeatable measurements of Task Manager X, next to Windows Task Manager.
//!
//!   tmx-bench [--runs N] [--seconds N] [--load N] [--cold] [--out file.md] [--only x|windows]
//!
//! Task Manager always runs as administrator, and Windows lets only administrators close it again. From
//! a normal prompt the comparison is therefore limited to a Task Manager that is already open.
//! `--cold` empties Windows' file cache before the first launch of each app and needs the same rights.

use std::fmt::Write as _;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use tmx::app::{App, Notify};
use tmx::settings::Settings;
use tmx::system::win::{Handle, is_elevated};
use tmx::system::*;
use tmx::ui::{bytes, duration};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// Median, 95th percentile and maximum.
fn stats(v: &mut [f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(f64::total_cmp);
    (v[v.len() / 2], v[(v.len() * 95 / 100).min(v.len() - 1)], v[v.len() - 1])
}

fn repeat(n: usize, mut f: impl FnMut()) -> Vec<f64> {
    (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            ms(t.elapsed())
        })
        .collect()
}

// ---- windows and processes of the measured app --------------------------------------------------

struct Find {
    class: Option<&'static str>,
    title: &'static str,
    pid: u32,
    out: Option<(HWND, u32)>,
}

unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
    let f = unsafe { &mut *(p.0 as *mut Find) };
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if (f.pid != 0 && pid != f.pid) || !IsWindowVisible(h).as_bool() {
            return true.into();
        }
        let mut cloaked = 0u32;
        _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        let mut b = [0u16; 64];
        let n = match f.class {
            Some(_) => GetClassNameW(h, &mut b),
            None => GetWindowTextW(h, &mut b),
        };
        if cloaked == 0 && String::from_utf16_lossy(&b[..n as usize]) == f.class.unwrap_or(f.title) {
            f.out = Some((h, pid));
            return false.into();
        }
    }
    true.into()
}

fn find(class: Option<&'static str>, title: &'static str, pid: u32) -> Option<(HWND, u32)> {
    let mut f = Find { class, title, pid, out: None };
    unsafe { _ = EnumWindows(Some(each), LPARAM(&mut f as *mut _ as isize)) };
    f.out
}

struct Usage {
    private_ws: u64,
    ws: u64,
    commit: u64,
}

fn open(pid: u32) -> Option<Handle> {
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid).ok().map(Handle) }
}

fn usage(h: &Handle) -> Usage {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
    unsafe { _ = GetProcessMemoryInfo(h.0, &mut m as *mut _ as *mut _, size_of_val(&m) as u32) };
    Usage {
        private_ws: m.PrivateWorkingSetSize as u64,
        ws: m.WorkingSetSize as u64,
        commit: m.PrivateUsage as u64,
    }
}

/// Processor cycles a process has used. Windows' processor times only advance in steps of 15.6 ms, which is
/// too coarse for an app that needs a few milliseconds per second.
fn cycles(h: &Handle) -> u64 {
    let mut c = 0;
    unsafe { _ = QueryProcessCycleTime(h.0, &mut c) };
    c
}

/// Whether the window is in full view with the pointer elsewhere. Pointing at a window makes it redraw,
/// and a covered one may stop drawing, so neither counts.
fn undisturbed(h: HWND) -> bool {
    let (mut r, mut c) = (RECT::default(), POINT::default());
    unsafe {
        if GetWindowRect(h, &mut r).is_err() || GetCursorPos(&mut c).is_err() {
            return false;
        }
        let inside = (r.left..r.right).contains(&c.x) && (r.top..r.bottom).contains(&c.y);
        let at = |i: i32, j: i32| POINT { x: r.left + (r.right - r.left) * i / 6, y: r.top + (r.bottom - r.top) * j / 6 };
        !inside && (0..25).all(|k| GetAncestor(WindowFromPoint(at(k % 5 + 1, k / 5 + 1)), GA_ROOT) == h)
    }
}

/// Share of one core used over `secs` undisturbed seconds, and how many seconds had to be left out.
fn processor_use(run: &Running, secs: u64) -> Option<(f64, u64)> {
    let tsc = || unsafe { std::arch::x86_64::_rdtsc() };
    let (mut used, mut passed, mut good, mut skipped) = (0, 0, 0, 0);
    while good < secs {
        let (a, t) = (cycles(&run.process), tsc());
        let mut clean = true;
        for _ in 0..20 {
            clean &= undisturbed(run.hwnd);
            std::thread::sleep(Duration::from_millis(50));
        }
        if clean {
            used += cycles(&run.process) - a;
            passed += tsc() - t;
            good += 1;
        } else {
            skipped += 1;
            if run.exited() || skipped > secs * 4 {
                return None;
            }
        }
    }
    Some((100.0 * used as f64 / passed as f64, skipped))
}

/// How long the window takes to answer an empty message, every 20 ms.
fn answer_times(h: HWND, d: Duration) -> Vec<f64> {
    let end = Instant::now() + d;
    let mut v = vec![];
    while Instant::now() < end {
        if !undisturbed(h) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let t = Instant::now();
        let r = unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 2000, None) };
        if r.0 != 0 {
            v.push(ms(t.elapsed()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    v
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    X,
    Windows,
}

struct Running {
    hwnd: HWND,
    process: Handle,
    child: Option<Child>,
    shown: Duration,
}

impl Target {
    fn window(self, pid: u32) -> Option<(HWND, u32)> {
        match self {
            Self::X => find(None, "Task Manager X", pid),
            Self::Windows => find(Some("TaskManagerWindow"), "", 0),
        }
    }

    fn start(self) -> Option<Running> {
        let exe = match self {
            Self::X => std::env::current_exe().ok()?.with_file_name("TaskManagerX.exe"),
            Self::Windows => r"C:\Windows\System32\Taskmgr.exe".into(),
        };
        let t = Instant::now();
        let mut c = Command::new(exe);
        if self == Self::X {
            c.args(["--page", "Processes"]);
        }
        let child = c.spawn().ok()?;
        let pid = child.id();
        while t.elapsed() < Duration::from_secs(20) {
            if let Some((hwnd, pid)) = self.window(pid) {
                return Some(Running { hwnd, shown: t.elapsed(), process: open(pid)?, child: Some(child) });
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        None
    }

    /// An instance that is already open, which is left alone afterwards.
    fn existing(self) -> Option<Running> {
        let (hwnd, pid) = self.window(0)?;
        Some(Running { hwnd, process: open(pid)?, child: None, shown: Duration::ZERO })
    }
}

impl Running {
    fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_OBJECT_0 }
    }

    fn stop(self) {
        if let Some(mut c) = self.child {
            unsafe {
                _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                if WaitForSingleObject(self.process.0, 5000) != WAIT_OBJECT_0 {
                    _ = c.kill();
                }
            }
            _ = c.wait();
        }
    }
}

/// Drops cached files so the next launch reads from disk.
fn empty_file_cache() -> bool {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlAdjustPrivilege(privilege: u32, enable: u8, thread: u8, old: *mut u8) -> i32;
        fn NtSetSystemInformation(class: u32, data: *const u32, len: u32) -> i32;
    }
    const SE_PROFILE_SINGLE_PROCESS: u32 = 13;
    const MEMORY_LIST: u32 = 80;
    const PURGE_STANDBY: u32 = 4;
    let mut old = 0;
    unsafe {
        RtlAdjustPrivilege(SE_PROFILE_SINGLE_PROCESS, 1, 0, &mut old) == 0
            && NtSetSystemInformation(MEMORY_LIST, &PURGE_STANDBY, 4) == 0
    }
}

#[derive(Default)]
struct Result {
    cold: Option<f64>,
    warm: Vec<f64>,
    private_ws: u64,
    ws: u64,
    commit: u64,
    cpu: Option<(f64, u64)>,
    loaded: Option<(u64, Option<(f64, u64)>)>,
    answer: Option<(f64, f64, f64)>,
}

struct Opt {
    runs: usize,
    seconds: u64,
    load: usize,
    cold: bool,
}

fn measure(t: Target, o: &Opt) -> Option<Result> {
    let mut r = Result::default();
    // Task Manager can only be closed, and so launched repeatedly, from an elevated prompt.
    let launch = t == Target::X || is_elevated();
    if launch && t.window(0).is_some() {
        eprintln!("Close {} first.", if t == Target::X { "Task Manager X" } else { "Task Manager" });
        return None;
    }
    let mut run = if launch {
        if o.cold && empty_file_cache() {
            let a = t.start()?;
            r.cold = Some(ms(a.shown));
            std::thread::sleep(Duration::from_secs(1));
            a.stop();
        }
        // The first warm launch only fills the cache.
        for i in 0..=o.runs {
            let a = t.start()?;
            if i > 0 {
                r.warm.push(ms(a.shown));
            }
            std::thread::sleep(Duration::from_millis(700));
            a.stop();
            std::thread::sleep(Duration::from_millis(300));
        }
        t.start()?
    } else {
        t.existing()?
    };
    std::thread::sleep(Duration::from_secs(5));
    r.cpu = processor_use(&run, o.seconds);
    let u = usage(&run.process);
    if run.exited() {
        eprintln!("The measured app was closed.");
        return None;
    }
    (r.private_ws, r.ws, r.commit) = (u.private_ws, u.ws, u.commit);
    let mut v = answer_times(run.hwnd, Duration::from_secs(4));
    r.answer = (v.len() >= 50).then(|| stats(&mut v));
    if o.load > 0 {
        let mut kids = spawn_load(o.load);
        // Long enough for both apps to have taken in the new processes.
        std::thread::sleep(Duration::from_secs(6));
        let cpu = processor_use(&run, o.seconds);
        let private_ws = usage(&run.process).private_ws;
        r.loaded = (!run.exited()).then_some((private_ws, cpu));
        kids.iter_mut().for_each(|k| _ = k.kill());
        kids.iter_mut().for_each(|k| _ = k.wait());
        std::thread::sleep(Duration::from_secs(2));
    }
    if !launch {
        run.child = None;
    }
    run.stop();
    Some(r)
}

/// Idle copies of this program, which exist only to lengthen the process list.
fn spawn_load(n: usize) -> Vec<Child> {
    // Without a console, so that each copy adds exactly one process.
    const DETACHED: u32 = 0x8;
    let exe = std::env::current_exe().unwrap();
    (0..n).filter_map(|_| Command::new(&exe).arg("--idle").creation_flags(DETACHED).spawn().ok()).collect()
}

// ---- cost of each reading ------------------------------------------------------------------------

fn readings(md: &mut String, load: usize) {
    let n = 200;
    let info = cpu::info();
    let mut cpu_c = cpu::CpuCollector::new(info.logical);
    let (mut cpu_s, mut mem_s) = Default::default();
    let mut mem_c = memory::MemCollector::default();
    let mut disk_c = disk::DiskCollector::default();
    let mut net_c = network::NetCollector::default();
    let (mut disks, mut nets, mut gpus, mut rows) = (vec![], vec![], vec![], vec![]);
    disk_c.rescan();
    net_c.rescan();
    let mut gpu_c = gpu::GpuCollector::default();
    let mut proc_c = processes::ProcCollector::new(info.logical);
    let mut per = Default::default();
    let none = Default::default();
    proc_c.sample(&mut rows, &Default::default(), &none);
    gpu_c.sample(&mut gpus, Some(&mut per), true);
    let line = |md: &mut String, name: &str, mut v: Vec<f64>| {
        let (a, b, c) = stats(&mut v);
        _ = writeln!(md, "| {name} | {a:.2} ms | {b:.2} ms | {c:.2} ms |");
    };
    _ = writeln!(md, "\n## Cost of each reading\n\n{n} readings each, in this process.\n\n| Reading | Median | 95% | Worst |\n|---|---|---|---|");
    line(md, "Processor load, all cores", repeat(n, || cpu_c.sample(&mut cpu_s)));
    line(md, "Memory", repeat(n, || mem_c.sample(&mut mem_s)));
    line(md, "Disks", repeat(n, || disk_c.sample(&mut disks)));
    line(md, "Network adapters", repeat(n, || net_c.sample(&mut nets)));
    line(md, "GPU through NVML (or DXGI only)", repeat(n, || gpu_c.sample(&mut gpus, None, false)));
    line(md, "GPU with Windows counters, per process", repeat(n, || gpu_c.sample(&mut gpus, Some(&mut per), true)));
    proc_c.sample(&mut rows, &per, &none);
    let label = format!("Process list, {} processes", rows.len());
    line(md, &label, repeat(n, || proc_c.sample(&mut rows, &per, &none)));
    if load > 0 {
        let mut kids = spawn_load(load);
        std::thread::sleep(Duration::from_secs(1));
        proc_c.sample(&mut rows, &per, &none);
        let label = format!("Process list, {} processes", rows.len());
        line(md, &label, repeat(n, || proc_c.sample(&mut rows, &per, &none)));
        kids.iter_mut().for_each(|k| _ = k.kill());
        kids.iter_mut().for_each(|k| _ = k.wait());
    }
}

/// Lays out and draws real pages without a window.
fn frames(md: &mut String) {
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
    let (w, h) = (1180usize, 780usize);
    _ = writeln!(
        md,
        "\n## Time to draw one frame\n\n{w} x {h} pixels on live data, with the pointer moving over the page. A 144 Hz monitor allows \
         6.9 ms.\n\n| Page | Median | 95% | Worst |\n|---|---|---|---|"
    );
    for page in ["Overview", "Processes", "Performance"] {
        let ctx = egui::Context::default();
        tmx::theme::install_fonts(&ctx);
        let mut app = App::new(Settings::default(), ctx.clone(), Some(page), false, Notify::new(|_| {}));
        let mut render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut buf = vec![0u32; w * h];
        let start = Instant::now();
        let mut v = vec![];
        for i in 0..400 {
            let t = Instant::now();
            app.receive();
            let y = 60.0 + (i % 200) as f32 * 3.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32))),
                time: Some(start.elapsed().as_secs_f64()),
                events: vec![egui::Event::PointerMoved(egui::pos2(500.0, y))],
                ..Default::default()
            };
            let out = ctx.run_ui(raw, |ui| app.ui(ui));
            let jobs = ctx.tessellate(out.shapes, 1.0);
            buf.fill(0);
            let mut target = BufferMutRef::new(bytemuck::cast_slice_mut(&mut buf), w, h);
            render.render(&mut target, &jobs, &out.textures_delta, 1.0);
            if i >= 100 {
                v.push(ms(t.elapsed()));
            }
            std::thread::sleep(Duration::from_millis(7));
        }
        let (a, b, c) = stats(&mut v);
        _ = writeln!(md, "| {page} | {a:.2} ms | {b:.2} ms | {c:.2} ms |");
    }
}

/// Moves data over a local connection and checks that the network trace attributes it to this process.
fn network_trace(md: &mut String) {
    use std::io::{Read, Write};
    let Ok(mut trace) = etw_net::NetTrace::start() else {
        _ = writeln!(md, "\nPer-process network trace: could not be started.");
        return;
    };
    let mut rates = std::collections::HashMap::new();
    trace.rates(&mut rates);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let sink = std::thread::spawn(move || {
        let mut b = vec![0; 65536];
        let mut c = l.accept().unwrap().0;
        while c.read(&mut b).is_ok_and(|n| n > 0) {}
    });
    let mut c = std::net::TcpStream::connect(addr).unwrap();
    let block = vec![1u8; 65536];
    let t = Instant::now();
    let mut sent = 0u64;
    while t.elapsed() < Duration::from_secs(2) {
        c.write_all(&block).unwrap();
        sent += block.len() as u64;
        std::thread::sleep(Duration::from_millis(5));
    }
    trace.rates(&mut rates);
    drop(c);
    _ = sink.join();
    let got = rates.get(&std::process::id()).map_or(0, |r| r.1);
    let real = (sent as f64 / t.elapsed().as_secs_f64()) as u64;
    _ = writeln!(md, "\nPer-process network trace: sent {}/s over a local connection, trace reported {}/s.", bytes(real), bytes(got));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--idle") {
        std::thread::sleep(Duration::from_secs(600));
        return;
    }
    let num = |k: &str, d: u64| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(d);
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned());
    let o = Opt {
        runs: num("--runs", 7) as usize,
        seconds: num("--seconds", 10),
        load: num("--load", 300) as usize,
        cold: args.iter().any(|a| a == "--cold"),
    };
    let (sys, cpu, mut mem) = (sysinfo::read(), cpu::info(), Default::default());
    memory::MemCollector::default().sample(&mut mem);
    let mut gpus = vec![];
    gpu::GpuCollector::default().sample(&mut gpus, None, false);
    let ram: u64 = sys.modules.iter().map(|m| m.bytes).sum();
    let tm = shell::version_info(r"C:\Windows\System32\Taskmgr.exe").unwrap_or_default().version;

    let mut md = String::from("# Benchmark results\n\nWritten by `tmx-bench`. [Method and limits](BENCHMARKS.md).\n\n| | |\n|---|---|\n");
    let gpu = gpus.first().map_or(String::new(), |g| format!("{} (driver {})", g.name, g.driver.as_deref().unwrap_or("unknown")));
    let speed = sys.modules.iter().filter_map(|m| m.mts).min().unwrap_or(0);
    for (k, v) in [
        ("Processor", cpu.model.trim().to_owned()),
        ("Memory", format!("{} at {speed} MT/s", bytes(ram))),
        ("Graphics", gpu),
        ("Windows", format!("{} {}", sys.os, sys.os_version)),
        ("Task Manager X", env!("CARGO_PKG_VERSION").to_owned()),
        ("Windows Task Manager", tm),
        ("Processes running", mem.processes.to_string()),
        ("Uptime", duration(Duration::from_millis(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }))),
        ("Rights", if is_elevated() { "Administrator (both apps)" } else { "Standard user (Task Manager elevates itself)" }.to_owned()),
    ] {
        _ = writeln!(md, "| {k} | {v} |");
    }

    let only = get("--only");
    let want = |k: &str| only.as_deref().is_none_or(|o| o == k);
    let x = want("x").then(|| measure(Target::X, &o)).flatten();
    let w = want("windows").then(|| measure(Target::Windows, &o)).flatten();
    let cell = |r: &Option<Result>, f: &dyn Fn(&Result) -> Option<String>| r.as_ref().and_then(f).unwrap_or_else(|| "not measured".into());
    _ = writeln!(md, "\n## Side by side\n\n| | Task Manager X | Windows Task Manager |\n|---|---|---|");
    let mut row = |name: &str, f: &dyn Fn(&Result) -> Option<String>| _ = writeln!(md, "| {name} | {} | {} |", cell(&x, f), cell(&w, f));
    row("Cold start to visible window", &|r| r.cold.map(|c| format!("{c:.0} ms")));
    row("Warm start to visible window, median", &|r| {
        let (m, _, max) = stats(&mut r.warm.clone());
        (!r.warm.is_empty()).then(|| format!("{m:.0} ms (slowest {max:.0} ms)"))
    });
    row("Memory, private working set", &|r| Some(bytes(r.private_ws)));
    row("Memory, committed", &|r| Some(bytes(r.commit)));
    row("Memory, whole working set", &|r| Some(bytes(r.ws)));
    row("Processor use, share of one core", &|r| r.cpu.map(|c| format!("{:.2}%", c.0)));
    row("Time to answer a message, median", &|r| r.answer.map(|a| format!("{:.2} ms", a.0)));
    row("Time to answer a message, 95%", &|r| r.answer.map(|a| format!("{:.2} ms", a.1)));
    row("Time to answer a message, worst", &|r| r.answer.map(|a| format!("{:.1} ms", a.2)));
    let extra = format!("Memory with {} more processes", o.load);
    row(&extra, &|r| r.loaded.map(|l| bytes(l.0)));
    let extra = format!("Processor use with {} more processes", o.load);
    row(&extra, &|r| Some(format!("{:.2}%", r.loaded?.1?.0)));
    row("Seconds left out as disturbed", &|r| Some((r.cpu?.1 + r.loaded.map_or(Some(0), |l| Some(l.1?.1))?).to_string()));

    if want("x") {
        readings(&mut md, o.load);
        frames(&mut md);
        if is_elevated() {
            network_trace(&mut md);
        }
    }
    println!("{md}");
    if let Some(f) = get("--out") {
        std::fs::write(&f, &md).unwrap_or_else(|e| eprintln!("{f}: {e}"));
    }
}
