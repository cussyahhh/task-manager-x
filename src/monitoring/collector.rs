//! The background thread that owns every collector.
//!
//! The UI says what it is showing and how often it wants data; the collector does only that work and
//! sleeps in between. Finished snapshots are swapped through a one-slot mailbox, so neither thread
//! ever waits for the other to finish its work.

use super::metrics::Snapshot;
use crate::system::{cpu, disk, etw_net::NetTrace, gpu, memory, network, processes, win::is_elevated};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the UI currently needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Demand {
    pub interval: Duration,
    /// Process list wanted.
    pub processes: bool,
    /// Per-process GPU and network columns wanted.
    pub process_details: bool,
    /// Windows GPU counters wanted for shared memory and engine load.
    pub gpu_details: bool,
    /// Stop collecting entirely.
    pub paused: bool,
}

pub enum Msg {
    Demand(Demand),
    /// Collect right away, for example after ending a process.
    Now,
    Quit,
}

#[derive(Default)]
struct Mailbox {
    ready: Option<Box<Snapshot>>,
    spare: Option<Box<Snapshot>>,
}

pub struct Collector {
    tx: Sender<Msg>,
    mail: Arc<Mutex<Mailbox>>,
    demand: Demand,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Collector {
    /// `wake` is called from the collector thread whenever a snapshot is ready.
    pub fn spawn(demand: Demand, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let mail = Arc::new(Mutex::new(Mailbox::default()));
        let m = mail.clone();
        let thread = std::thread::Builder::new()
            .name("collector".into())
            .stack_size(512 * 1024)
            .spawn(move || run(rx, m, demand, wake))
            .expect("the collector thread could not start");
        Self { tx, mail, demand, thread: Some(thread) }
    }

    pub fn set_demand(&mut self, d: Demand) {
        if d != self.demand {
            self.demand = d;
            _ = self.tx.send(Msg::Demand(d));
        }
    }

    pub fn refresh_now(&self) {
        _ = self.tx.send(Msg::Now);
    }

    /// Exchanges the UI's snapshot for the newest one. Returns whether there was a newer one.
    pub fn take(&self, current: &mut Box<Snapshot>) -> bool {
        let mut m = self.mail.lock().unwrap();
        let Some(new) = m.ready.take() else { return false };
        m.spare = Some(std::mem::replace(current, new));
        true
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        _ = self.tx.send(Msg::Quit);
        if let Some(t) = self.thread.take() {
            _ = t.join();
        }
    }
}

struct Sources {
    cpu: cpu::CpuCollector,
    mem: memory::MemCollector,
    disk: disk::DiskCollector,
    net: network::NetCollector,
    procs: processes::ProcCollector,
    /// Slower to open than everything else together, so they start after the first snapshot is out.
    late: Option<Late>,
    proc_gpu: HashMap<u32, gpu::ProcGpu>,
    proc_net: HashMap<u32, (u64, u64)>,
    trace: Option<NetTrace>,
    trace_failed: bool,
    last_rescan: Instant,
}

struct Late {
    cpu: Option<cpu::CpuCounters>,
    mem: Option<memory::MemCounters>,
    gpu: gpu::GpuCollector,
    gpu_rounds: u32,
}

const RESCAN: Duration = Duration::from_secs(5);

fn run(rx: Receiver<Msg>, mail: Arc<Mutex<Mailbox>>, mut demand: Demand, wake: impl Fn()) {
    let info = cpu::info();
    let mut src = Sources {
        cpu: cpu::CpuCollector::new(info.logical),
        mem: Default::default(),
        disk: Default::default(),
        net: Default::default(),
        procs: processes::ProcCollector::new(info.logical),
        late: None,
        proc_gpu: HashMap::new(),
        proc_net: HashMap::new(),
        trace: None,
        trace_failed: false,
        last_rescan: Instant::now(),
    };
    src.net.rescan();
    let mut snap = Box::<Snapshot>::default();
    let mut seq = 0u64;
    let mut warmup = 2;
    // The first list goes out before any rate can be known, so the window never opens empty.
    let mut next = Instant::now();

    loop {
        let wait = if demand.paused { Duration::from_secs(3600) } else { next.saturating_duration_since(Instant::now()) };
        match rx.recv_timeout(wait) {
            Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Msg::Demand(d)) => {
                // Show fresh data at once when a page needs something new or the app comes back.
                let more = (d.processes && !demand.processes)
                    || (d.process_details && !demand.process_details)
                    || (d.gpu_details && !demand.gpu_details)
                    || (demand.paused && !d.paused);
                demand = d;
                next = if more { Instant::now() } else { next.min(Instant::now() + d.interval) };
                continue;
            }
            Ok(Msg::Now) => {}
            Err(RecvTimeoutError::Timeout) if demand.paused => continue,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let t0 = Instant::now();
        src.collect(&mut snap, &demand);
        seq += 1;
        snap.seq = seq;
        snap.cost = t0.elapsed();
        {
            let mut m = mail.lock().unwrap();
            // Reuse whichever snapshot is free: the one the UI returned, or one it never picked up.
            let unread = m.ready.take();
            let mut free = m.spare.take().or(unread).unwrap_or_default();
            std::mem::swap(&mut free, &mut snap);
            // Collectors update in place, so carry over what this round may not refresh.
            snap.assign(&free);
            m.ready = Some(free);
        }
        wake();

        if src.late.is_none() {
            src.late = Some(Late {
                cpu: cpu::CpuCounters::new(info.base_mhz),
                mem: memory::MemCounters::new(),
                gpu: Default::default(),
                gpu_rounds: 0,
            });
        }
        // Two quick rounds at the start turn counters into rates without a one second wait.
        next = if warmup > 0 {
            warmup -= 1;
            Instant::now() + Duration::from_millis(250)
        } else {
            t0 + demand.interval
        };
    }
}

impl Sources {
    fn collect(&mut self, s: &mut Snapshot, d: &Demand) {
        s.uptime = Duration::from_millis(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() });
        self.cpu.sample(&mut s.cpu);
        self.mem.sample(&mut s.mem);
        if self.last_rescan.elapsed() > RESCAN {
            self.last_rescan = Instant::now();
            self.disk.rescan();
            self.net.rescan();
        }
        self.disk.sample(&mut s.disks);
        if s.volumes != self.disk.volumes {
            s.volumes.clone_from(&self.disk.volumes);
        }
        self.net.sample(&mut s.nets);

        // The network trace runs only while its column can be seen.
        if !d.process_details {
            self.trace = None;
            self.proc_net.clear();
        } else if self.trace.is_none() && !self.trace_failed && is_elevated() {
            self.trace = NetTrace::start().ok();
            self.trace_failed = self.trace.is_none();
        }
        if let Some(t) = &mut self.trace {
            t.rates(&mut self.proc_net);
        }
        s.proc_net = self.trace.is_some();

        if let Some(l) = &mut self.late {
            if let Some(c) = &mut l.cpu {
                c.sample(&mut s.cpu);
            }
            if let Some(m) = &mut l.mem {
                m.sample(&mut s.mem);
            }
            let counters = d.gpu_details || d.process_details;
            l.gpu.sample(&mut s.gpus, d.process_details.then_some(&mut self.proc_gpu), counters);
            l.gpu_rounds = if d.process_details { l.gpu_rounds + 1 } else { 0 };
            s.proc_gpu = l.gpu_rounds > 1;
        }

        s.procs_fresh = d.processes || s.procs.is_empty();
        if s.procs_fresh {
            let t = Instant::now();
            self.procs.sample(&mut s.procs, &self.proc_gpu, &self.proc_net);
            s.proc_cost = t.elapsed();
        }
    }
}
