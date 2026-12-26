//! CPU load, clock and package power.
//!
//! Load comes from per-core idle/kernel/user time. The clock is the base clock scaled by the
//! "% Processor Performance" counter, which is what Windows itself reports. Package power comes from
//! the "Energy Meter" counters, which Windows 11 feeds from the CPU's own RAPL energy registers.
//! There is no documented user-mode source for the CPU die temperature; see `TEMP_UNAVAILABLE`.

use super::win::*;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::*;

pub const TEMP_UNAVAILABLE: &str = "Windows has no supported way to read the CPU temperature. Reading the Ryzen sensor \
     needs a kernel driver, which this app does not install.";

#[derive(Clone, Debug, Default)]
pub struct CpuInfo {
    pub model: String,
    pub logical: usize,
    pub physical: usize,
    pub base_mhz: u32,
    /// (level, total bytes)
    pub caches: Vec<(u8, u64)>,
    pub virtualization: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct CpuSample {
    /// 0..=100
    pub total: f32,
    pub kernel: f32,
    pub cores: Vec<f32>,
    pub mhz: Option<f32>,
    pub package_w: Option<f32>,
}

pub fn info() -> CpuInfo {
    let mut i = CpuInfo::default();
    if let Some(k) = Key::open(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") {
        i.model = k.string("ProcessorNameString").unwrap_or_default();
        i.base_mhz = k.dword("~MHz").unwrap_or(0);
    }
    unsafe {
        let mut len = 0;
        _ = GetLogicalProcessorInformationEx(RelationAll, None, &mut len);
        let mut buf = vec![0u64; len as usize / 8 + 1];
        if GetLogicalProcessorInformationEx(RelationAll, Some(buf.as_mut_ptr() as *mut _), &mut len).is_ok() {
            let base = buf.as_ptr() as *const u8;
            let mut off = 0usize;
            while off < len as usize {
                let e = &*(base.add(off) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX);
                match e.Relationship {
                    RelationProcessorCore => {
                        i.physical += 1;
                        i.logical += e.Anonymous.Processor.GroupMask[0].Mask.count_ones() as usize;
                    }
                    RelationCache => {
                        let (lvl, size) = (e.Anonymous.Cache.Level, e.Anonymous.Cache.CacheSize as u64);
                        match i.caches.iter_mut().find(|c| c.0 == lvl) {
                            Some(c) => c.1 += size,
                            None => i.caches.push((lvl, size)),
                        }
                    }
                    _ => {}
                }
                off += (e.Size as usize).max(8);
            }
        }
        use windows::Win32::System::Threading::*;
        i.virtualization = Some(IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED).as_bool());
        // With Hyper-V running the firmware flag reads false although virtualization is on.
        if Key::open(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Virtualization").is_some()
            && std::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0
        {
            i.virtualization = Some(true);
        }
    }
    i.caches.sort();
    i
}

/// SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CoreTimes {
    idle: i64,
    kernel: i64, // includes idle
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

pub struct CpuCollector {
    now: Vec<CoreTimes>,
    prev: Vec<CoreTimes>,
}

impl CpuCollector {
    pub fn new(logical: usize) -> Self {
        let n = logical.max(1);
        let mut s = Self { now: vec![CoreTimes::default(); n], prev: vec![CoreTimes::default(); n] };
        s.read();
        s
    }

    fn read(&mut self) -> bool {
        std::mem::swap(&mut self.now, &mut self.prev);
        let bytes: usize = std::mem::size_of_val(&self.now[..]);
        let mut ret = 0;
        unsafe { NtQuerySystemInformation(8, self.now.as_mut_ptr() as *mut u8, bytes as u32, &mut ret) >= 0 }
    }

    /// Fills load figures; clock and power are filled in by `CpuCounters`.
    pub fn sample(&mut self, out: &mut CpuSample) {
        if !self.read() {
            return;
        }
        out.cores.clear();
        let (mut all, mut idle, mut kern) = (0i64, 0i64, 0i64);
        for (n, p) in self.now.iter().zip(&self.prev) {
            let t = (n.kernel - p.kernel) + (n.user - p.user);
            let i = n.idle - p.idle;
            out.cores.push(if t > 0 { (100.0 * (t - i) as f32 / t as f32).clamp(0.0, 100.0) } else { 0.0 });
            all += t;
            idle += i;
            kern += (n.kernel - p.kernel) - i;
        }
        if all > 0 {
            out.total = (100.0 * (all - idle) as f32 / all as f32).clamp(0.0, 100.0);
            out.kernel = (100.0 * kern as f32 / all as f32).clamp(0.0, 100.0);
        }
    }
}

/// Clock and power, read through PDH.
pub struct CpuCounters {
    pdh: Pdh,
    perf: Option<Counter>,
    power: Option<Counter>,
    base_mhz: f32,
}

impl CpuCounters {
    pub fn new(base_mhz: u32) -> Option<Self> {
        let pdh = Pdh::new()?;
        let perf = pdh.add(r"\Processor Information(_Total)\% Processor Performance");
        let power = pdh.add(r"\Energy Meter(*)\Power");
        pdh.collect();
        Some(Self { pdh, perf, power, base_mhz: base_mhz as f32 })
    }

    pub fn sample(&mut self, out: &mut CpuSample) {
        if !self.pdh.collect() {
            return;
        }
        out.mhz = self.perf.and_then(|c| self.pdh.value(c)).filter(|v| *v > 0.0).map(|v| v as f32 / 100.0 * self.base_mhz);
        out.package_w = None;
        if let Some(c) = self.power {
            let mut mw = 0.0;
            self.pdh.each(c, |name, v| {
                // One "..._PKG" instance per socket; the per-core ones are already included in it.
                if name.len() > 4 && name[name.len() - 4..].iter().zip("_PKG".encode_utf16()).all(|(a, b)| *a == b) {
                    mw += v;
                }
            });
            if mw > 0.0 {
                out.package_w = Some((mw / 1000.0) as f32);
            }
        }
    }
}
