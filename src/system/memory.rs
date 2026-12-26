//! Physical memory, commit charge and cache.

use super::win::*;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pressure {
    #[default]
    Low,
    Moderate,
    High,
}

#[derive(Clone, Debug, Default)]
pub struct MemSample {
    pub total: u64,
    pub available: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    /// Standby plus modified pages, the same definition Task Manager uses.
    pub cached: Option<u64>,
    pub modified: Option<u64>,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    /// Pages read from disk per second to resolve hard faults.
    pub hard_faults: Option<f32>,
    pub pressure: Pressure,
    pub processes: u32,
    pub threads: u32,
    pub handles: u32,
}

impl MemSample {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
    pub fn used_pct(&self) -> f32 {
        if self.total == 0 { 0.0 } else { 100.0 * self.used() as f32 / self.total as f32 }
    }
    pub fn commit_pct(&self) -> f32 {
        if self.commit_limit == 0 { 0.0 } else { 100.0 * self.commit as f32 / self.commit_limit as f32 }
    }
}

pub fn installed_bytes() -> Option<u64> {
    let mut kb = 0;
    unsafe { GetPhysicallyInstalledSystemMemory(&mut kb).ok()? };
    Some(kb * 1024)
}

/// Windows' own low-memory signal, plus plain thresholds for the step before it.
pub fn pressure(low_signal: bool, avail: u64, total: u64, commit: u64, limit: u64) -> Pressure {
    let avail_pct = if total > 0 { avail as f64 / total as f64 } else { 1.0 };
    let commit_pct = if limit > 0 { commit as f64 / limit as f64 } else { 0.0 };
    if low_signal || avail_pct < 0.05 || commit_pct > 0.95 {
        Pressure::High
    } else if avail_pct < 0.15 || commit_pct > 0.85 {
        Pressure::Moderate
    } else {
        Pressure::Low
    }
}

pub struct MemCollector {
    low: Option<Handle>,
}

impl Default for MemCollector {
    fn default() -> Self {
        Self { low: unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification).ok().map(Handle) } }
    }
}

impl MemCollector {
    pub fn sample(&mut self, out: &mut MemSample) {
        unsafe {
            let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() {
                out.total = m.ullTotalPhys;
                out.available = m.ullAvailPhys;
            }
            let mut p = PERFORMANCE_INFORMATION::default();
            let cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
            if GetPerformanceInfo(&mut p, cb).is_ok() {
                let pg = p.PageSize as u64;
                out.commit = p.CommitTotal as u64 * pg;
                out.commit_limit = p.CommitLimit as u64 * pg;
                out.commit_peak = p.CommitPeak as u64 * pg;
                out.paged_pool = p.KernelPaged as u64 * pg;
                out.nonpaged_pool = p.KernelNonpaged as u64 * pg;
                out.processes = p.ProcessCount;
                out.threads = p.ThreadCount;
                out.handles = p.HandleCount;
            }
            let mut low = windows::core::BOOL(0);
            if let Some(h) = &self.low {
                _ = QueryMemoryResourceNotification(HANDLE(h.0.0), &mut low);
            }
            out.pressure = pressure(low.as_bool(), out.available, out.total, out.commit, out.commit_limit);
        }
    }
}

/// Cache breakdown and paging rate, only exposed as performance counters.
pub struct MemCounters {
    pdh: Pdh,
    standby: [Option<Counter>; 3],
    modified: Option<Counter>,
    faults: Option<Counter>,
}

impl MemCounters {
    pub fn new() -> Option<Self> {
        let pdh = Pdh::new()?;
        let s = Self {
            standby: [
                pdh.add(r"\Memory\Standby Cache Reserve Bytes"),
                pdh.add(r"\Memory\Standby Cache Normal Priority Bytes"),
                pdh.add(r"\Memory\Standby Cache Core Bytes"),
            ],
            modified: pdh.add(r"\Memory\Modified Page List Bytes"),
            faults: pdh.add(r"\Memory\Pages Input/sec"),
            pdh,
        };
        s.pdh.collect();
        Some(s)
    }

    pub fn sample(&mut self, out: &mut MemSample) {
        if !self.pdh.collect() {
            return;
        }
        let get = |c: Option<Counter>| c.and_then(|c| self.pdh.value(c));
        let standby = self.standby.iter().map(|c| get(*c)).try_fold(0.0, |a, v| v.map(|v| a + v));
        out.modified = get(self.modified).map(|v| v as u64);
        out.cached = standby.zip(out.modified).map(|(s, m)| s as u64 + m);
        out.hard_faults = get(self.faults).map(|v| v as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_levels() {
        assert_eq!(pressure(false, 50, 100, 10, 100), Pressure::Low);
        assert_eq!(pressure(false, 10, 100, 10, 100), Pressure::Moderate);
        assert_eq!(pressure(false, 50, 100, 90, 100), Pressure::Moderate);
        assert_eq!(pressure(false, 4, 100, 10, 100), Pressure::High);
        assert_eq!(pressure(true, 50, 100, 10, 100), Pressure::High);
    }

    #[test]
    fn live_sample_is_consistent() {
        let mut m = MemSample::default();
        MemCollector::default().sample(&mut m);
        assert!(m.total > 0 && m.available < m.total);
        assert!(m.commit > 0 && m.commit < m.commit_limit);
        assert!(m.processes > 0 && m.threads > m.processes);
    }
}
