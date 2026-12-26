//! The data handed from the collector thread to the UI.

use crate::system::{
    cpu::CpuSample, disk::DiskSample, disk::Volume, gpu::GpuSample, memory::MemSample, network::NetSample,
    processes::ProcRow, win::Key,
};
use std::time::Duration;

/// Everything known at one instant. Boxes of these are recycled between the two threads, so a
/// steady-state refresh reuses its vectors instead of allocating new ones.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub seq: u64,
    pub uptime: Duration,
    pub cpu: CpuSample,
    pub mem: MemSample,
    pub gpus: Vec<GpuSample>,
    pub disks: Vec<DiskSample>,
    pub volumes: Vec<Volume>,
    pub nets: Vec<NetSample>,
    pub procs: Vec<ProcRow>,
    /// Whether `procs` was refreshed for this snapshot.
    pub procs_fresh: bool,
    /// Whether the per-process GPU columns hold real readings yet.
    pub proc_gpu: bool,
    /// Same for the network columns, which need administrator rights.
    pub proc_net: bool,
    pub cost: Duration,
    pub proc_cost: Duration,
}

impl Snapshot {
    /// Copies `from` into the existing allocations.
    pub fn assign(&mut self, from: &Snapshot) {
        let Snapshot { cpu, mem, gpus, disks, volumes, nets, procs, .. } = self;
        cpu.cores.clone_from(&from.cpu.cores);
        let cores = std::mem::take(&mut cpu.cores);
        *cpu = CpuSample { cores, ..from.cpu };
        *mem = from.mem.clone();
        gpus.clone_from(&from.gpus);
        disks.clone_from(&from.disks);
        volumes.clone_from(&from.volumes);
        nets.clone_from(&from.nets);
        procs.clone_from(&from.procs);
        (self.seq, self.uptime, self.cost, self.proc_cost) = (from.seq, from.uptime, from.cost, from.proc_cost);
        (self.procs_fresh, self.proc_gpu, self.proc_net) = (from.procs_fresh, from.proc_gpu, from.proc_net);
    }
}

/// A program file's display details, filled in by the background worker.
#[derive(Clone, Debug, Default)]
pub struct FileMeta {
    pub path: String,
    pub description: String,
    pub company: String,
    pub version: String,
    pub icon: Option<Vec<u8>>,
}

/// Windows marks a counter-less machine this way; kept here so the UI can explain missing data.
pub fn counters_disabled() -> bool {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    Key::open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services\PerfOS\Performance")
        .and_then(|k| k.dword("Disable Performance Counters"))
        .is_some_and(|v| v != 0)
}
