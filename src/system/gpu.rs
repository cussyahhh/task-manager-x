//! GPUs of any vendor through DXGI and the Windows GPU counters, with NVML on top for NVIDIA.

use super::nvml::Nvml;
use super::win::*;
use std::collections::HashMap;
use windows::Win32::Graphics::Dxgi::*;

pub const HOTSPOT_UNAVAILABLE: &str =
    "NVIDIA does not publish a hotspot sensor through NVML, and no supported interface exposes it for this GPU.";

#[derive(Clone, Debug, Default)]
pub struct GpuSample {
    pub name: String,
    pub nvidia: bool,
    pub driver: Option<String>,
    pub util: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: u64,
    pub shared_used: Option<u64>,
    pub shared_total: u64,
    pub temp_c: Option<f32>,
    pub core_mhz: Option<u32>,
    pub core_max_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub fan_pct: Option<u32>,
    pub fan_rpm: Option<u32>,
    pub pstate: Option<u32>,
    pub pcie: Option<(u32, u32)>,
    /// Busiest engines by type, such as "3D" or "Video Decode".
    pub engines: Vec<(String, f32)>,
}

impl GpuSample {
    pub fn vram_pct(&self) -> Option<f32> {
        self.vram_used.filter(|_| self.vram_total > 0).map(|u| 100.0 * u as f32 / self.vram_total as f32)
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct ProcGpu {
    pub util: f32,
    pub dedicated: u64,
    pub shared: u64,
}

struct Adapter {
    base: GpuSample,
    luid: u64,
    nv: Option<usize>,
}

pub struct GpuCollector {
    adapters: Vec<Adapter>,
    nvml: Option<Nvml>,
    pdh: Option<PdhGpu>,
}

struct PdhGpu {
    pdh: Pdh,
    engine: Option<Counter>,
    dedicated: Option<Counter>,
    shared: Option<Counter>,
    proc_dedicated: Option<Counter>,
    proc_shared: Option<Counter>,
    /// (pid, luid, engine type hash) -> utilization, reused between ticks
    per_engine: HashMap<(u32, u64, u32), f32>,
    adapter_engine: HashMap<(u64, u32), f32>,
    collected_once: bool,
}

/// Fields of a counter instance such as
/// `pid_1234_luid_0x00000000_0x0000D3A1_phys_0_eng_3_engtype_VideoDecode`.
#[derive(Debug, PartialEq, Default)]
pub struct Instance {
    pub pid: Option<u32>,
    pub luid: u64,
    pub engine: u32,
    pub kind: String,
}

pub fn parse_instance(name: &str) -> Option<Instance> {
    let mut out = Instance::default();
    let after = |key: &str| name.find(key).map(|i| &name[i + key.len()..]);
    let num = |s: &str| s.split('_').next().and_then(|v| v.parse::<u32>().ok());
    if let Some(pid) = name.strip_prefix("pid_") {
        out.pid = Some(num(pid)?);
    }
    let mut parts = after("luid_")?.split('_');
    let hex = |s: Option<&str>| u64::from_str_radix(s?.trim_start_matches("0x"), 16).ok();
    out.luid = (hex(parts.next())? << 32) | hex(parts.next())?;
    out.engine = after("_eng_").and_then(num).unwrap_or(0);
    out.kind = after("engtype_").unwrap_or("").to_owned();
    Some(out)
}

fn list_adapters() -> Vec<Adapter> {
    let mut out: Vec<Adapter> = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        for i in 0.. {
            let Ok(a) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let luid = ((d.AdapterLuid.HighPart as u32 as u64) << 32) | d.AdapterLuid.LowPart as u64;
            if out.iter().any(|a| a.luid == luid) {
                continue;
            }
            out.push(Adapter {
                luid,
                nv: None,
                base: GpuSample {
                    name: from_wide(&d.Description).trim().to_owned(),
                    nvidia: d.VendorId == 0x10DE,
                    vram_total: d.DedicatedVideoMemory as u64,
                    shared_total: d.SharedSystemMemory as u64,
                    ..Default::default()
                },
            });
        }
    }
    // The discrete GPU first, whichever adapter drives the desktop.
    out.sort_by_key(|a| std::cmp::Reverse(a.base.vram_total));
    out
}

impl PdhGpu {
    fn new() -> Option<Self> {
        let pdh = Pdh::new()?;
        Some(Self {
            engine: pdh.add(r"\GPU Engine(*)\Utilization Percentage"),
            dedicated: pdh.add(r"\GPU Adapter Memory(*)\Dedicated Usage"),
            shared: pdh.add(r"\GPU Adapter Memory(*)\Shared Usage"),
            proc_dedicated: pdh.add(r"\GPU Process Memory(*)\Dedicated Usage"),
            proc_shared: pdh.add(r"\GPU Process Memory(*)\Shared Usage"),
            pdh,
            per_engine: HashMap::new(),
            adapter_engine: HashMap::new(),
            collected_once: false,
        })
    }
}

impl Default for GpuCollector {
    fn default() -> Self {
        let mut adapters = list_adapters();
        let nvml = Nvml::load();
        if let Some(nv) = &nvml {
            let mut free: Vec<_> = nv.devices.clone();
            for a in adapters.iter_mut().filter(|a| a.base.nvidia) {
                if let Some(i) = free.iter().position(|(n, _)| *n == a.base.name) {
                    a.nv = Some(free.remove(i).1);
                    a.base.driver = nv.driver.clone();
                }
            }
        }
        Self { adapters, nvml, pdh: PdhGpu::new() }
    }
}

impl GpuCollector {
    /// `windows_counters` also refreshes shared memory, engine load and the per-process figures.
    /// It is by far the most expensive reading in the app, so callers skip it when nothing shows it.
    pub fn sample(&mut self, out: &mut Vec<GpuSample>, procs: Option<&mut HashMap<u32, ProcGpu>>, windows_counters: bool) {
        out.resize_with(self.adapters.len(), Default::default);
        for (a, o) in self.adapters.iter().zip(out.iter_mut()) {
            if o.name != a.base.name || o.vram_total == 0 {
                *o = a.base.clone();
            }
            if let (Some(nv), Some(dev)) = (&self.nvml, a.nv) {
                let r = nv.read(dev);
                o.driver.clone_from(&a.base.driver);
                o.util = r.util;
                o.vram_used = r.vram_used;
                if let Some(t) = r.vram_total {
                    o.vram_total = t;
                }
                (o.temp_c, o.core_mhz, o.core_max_mhz, o.mem_mhz) = (r.temp_c, r.core_mhz, r.core_max_mhz, r.mem_mhz);
                (o.power_w, o.power_limit_w, o.fan_pct, o.fan_rpm) = (r.power_w, r.power_limit_w, r.fan_pct, r.fan_rpm);
                (o.pstate, o.pcie) = (r.pstate, r.pcie);
            }
        }
        // Without NVML the main GPU has no other source of load and memory use.
        if !windows_counters && self.adapters.first().is_none_or(|a| a.nv.is_some()) {
            for (_, o) in self.adapters.iter().zip(out).filter(|(a, _)| a.nv.is_none()) {
                // An old reading must not pass for a current one.
                (o.util, o.vram_used, o.shared_used) = (None, None, None);
                o.engines.clear();
            }
            return;
        }
        let Some(p) = &mut self.pdh else { return };
        if !p.pdh.collect() {
            return;
        }
        let first = !std::mem::replace(&mut p.collected_once, true);

        let mut mem = |c: Option<Counter>, set: fn(&mut GpuSample, u64)| {
            let Some(c) = c else { return };
            p.pdh.each(c, |name, v| {
                if let Some(i) = parse_instance(&String::from_utf16_lossy(name))
                    && let Some(k) = self.adapters.iter().position(|a| a.luid == i.luid)
                {
                    set(&mut out[k], v as u64);
                }
            });
        };
        mem(p.shared, |g, v| g.shared_used = Some(v));
        mem(p.dedicated, |g, v| {
            // NVML's figure also counts driver allocations, so it wins when present.
            if g.temp_c.is_none() {
                g.vram_used = Some(v);
            }
        });

        // Engine load is a rate and needs two collections.
        if !first && let Some(c) = p.engine {
            let (mut per, mut adp) = (std::mem::take(&mut p.per_engine), std::mem::take(&mut p.adapter_engine));
            per.clear();
            adp.clear();
            let mut kinds: Vec<(u64, u32, String)> = Vec::new();
            p.pdh.each(c, |name, v| {
                if v <= 0.0 {
                    return;
                }
                let Some(i) = parse_instance(&String::from_utf16_lossy(name)) else { return };
                *per.entry((i.pid.unwrap_or(0), i.luid, i.engine)).or_default() += v as f32;
                *adp.entry((i.luid, i.engine)).or_default() += v as f32;
                if !kinds.iter().any(|k| k.0 == i.luid && k.1 == i.engine) {
                    kinds.push((i.luid, i.engine, i.kind));
                }
            });
            for (a, o) in self.adapters.iter().zip(out.iter_mut()) {
                o.engines.clear();
                for (_, eng, kind) in kinds.iter().filter(|k| k.0 == a.luid) {
                    let v = adp.get(&(a.luid, *eng)).copied().unwrap_or(0.0).min(100.0);
                    let label = engine_label(kind);
                    match o.engines.iter_mut().find(|e| e.0 == label) {
                        Some(e) => e.1 = e.1.max(v),
                        None => o.engines.push((label, v)),
                    }
                }
                o.engines.sort_by(|a, b| b.1.total_cmp(&a.1));
                if a.nv.is_none() {
                    o.util = Some(o.engines.first().map_or(0.0, |e| e.1));
                }
            }
            p.per_engine = per;
            p.adapter_engine = adp;
        }

        if let Some(map) = procs {
            map.clear();
            for (&(pid, _, _), &v) in &p.per_engine {
                let e = map.entry(pid).or_default();
                e.util = e.util.max(v.min(100.0));
            }
            for (c, shared) in [(p.proc_dedicated, false), (p.proc_shared, true)] {
                let Some(c) = c else { continue };
                p.pdh.each(c, |name, v| {
                    if v <= 0.0 {
                        return;
                    }
                    if let Some(Instance { pid: Some(pid), .. }) = parse_instance(&String::from_utf16_lossy(name)) {
                        let e = map.entry(pid).or_default();
                        *(if shared { &mut e.shared } else { &mut e.dedicated }) += v as u64;
                    }
                });
            }
        }
    }
}

fn engine_label(k: &str) -> String {
    match k {
        "VideoDecode" => "Video decode".into(),
        "VideoEncode" => "Video encode".into(),
        "VideoProcessing" => "Video processing".into(),
        "" => "Other".into(),
        k => k.replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_instance() {
        let i = parse_instance("pid_1234_luid_0x00000001_0x0000D3A1_phys_0_eng_3_engtype_VideoDecode").unwrap();
        assert_eq!(i, Instance { pid: Some(1234), luid: 0x1_0000_D3A1, engine: 3, kind: "VideoDecode".into() });
    }

    #[test]
    fn parses_adapter_instance() {
        let i = parse_instance("luid_0x00000000_0x0000D3A1_phys_0").unwrap();
        assert_eq!((i.pid, i.luid), (None, 0xD3A1));
        assert!(parse_instance("garbage").is_none());
    }
}
