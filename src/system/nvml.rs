//! Minimal binding to the NVIDIA Management Library.
//!
//! `nvml.dll` ships with every NVIDIA driver, so nothing extra has to be installed. It is loaded at
//! run time from System32 only: machines without an NVIDIA GPU simply get no NVML data. Every
//! reading is optional because support differs between GPUs and driver versions.

use std::ffi::{CStr, c_char, c_void};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::*;
use windows::core::{PCSTR, w};

type Dev = *mut c_void;
type Ret = i32;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MemoryV2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FanRpm {
    version: u32,
    fan: u32,
    speed: u32,
}

macro_rules! api {
    ($($field:ident = $sym:literal : fn($($a:ty),*);)*) => {
        #[allow(non_snake_case)]
        struct Api { $($field: Option<unsafe extern "C" fn($($a),*) -> Ret>,)* }
        impl Api {
            unsafe fn load(m: HMODULE) -> Self {
                unsafe { Self { $($field: GetProcAddress(m, PCSTR(concat!($sym, "\0").as_ptr()))
                    .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($a),*) -> Ret>(f)),)* } }
            }
        }
    };
}

api! {
    init = "nvmlInit_v2": fn();
    shutdown = "nvmlShutdown": fn();
    count = "nvmlDeviceGetCount_v2": fn(*mut u32);
    by_index = "nvmlDeviceGetHandleByIndex_v2": fn(u32, *mut Dev);
    name = "nvmlDeviceGetName": fn(Dev, *mut c_char, u32);
    driver = "nvmlSystemGetDriverVersion": fn(*mut c_char, u32);
    util = "nvmlDeviceGetUtilizationRates": fn(Dev, *mut Utilization);
    mem = "nvmlDeviceGetMemoryInfo_v2": fn(Dev, *mut MemoryV2);
    temp = "nvmlDeviceGetTemperature": fn(Dev, u32, *mut u32);
    clock = "nvmlDeviceGetClockInfo": fn(Dev, u32, *mut u32);
    max_clock = "nvmlDeviceGetMaxClockInfo": fn(Dev, u32, *mut u32);
    power = "nvmlDeviceGetPowerUsage": fn(Dev, *mut u32);
    limit = "nvmlDeviceGetEnforcedPowerLimit": fn(Dev, *mut u32);
    fan = "nvmlDeviceGetFanSpeed": fn(Dev, *mut u32);
    fan_rpm = "nvmlDeviceGetFanSpeedRPM": fn(Dev, *mut FanRpm);
    pstate = "nvmlDeviceGetPerformanceState": fn(Dev, *mut u32);
    pcie_gen = "nvmlDeviceGetCurrPcieLinkGeneration": fn(Dev, *mut u32);
    pcie_width = "nvmlDeviceGetCurrPcieLinkWidth": fn(Dev, *mut u32);
}

#[derive(Clone, Debug, Default)]
pub struct NvReading {
    pub util: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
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
}

pub struct Nvml {
    lib: HMODULE,
    api: Api,
    pub devices: Vec<(String, usize)>,
    pub driver: Option<String>,
}
unsafe impl Send for Nvml {}

fn text(f: impl FnOnce(*mut c_char, u32) -> Ret) -> Option<String> {
    let mut b = [0 as c_char; 96];
    (f(b.as_mut_ptr(), 96) == 0).then(|| unsafe { CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned() })
}

impl Nvml {
    pub fn load() -> Option<Self> {
        unsafe {
            let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let api = Api::load(lib);
            if api.init.is_none_or(|f| f() != 0) {
                _ = FreeLibrary(lib);
                return None;
            }
            let mut n = 0;
            if let Some(f) = api.count {
                f(&mut n);
            }
            let mut devices = Vec::new();
            for i in 0..n {
                let mut d: Dev = std::ptr::null_mut();
                if api.by_index.is_some_and(|f| f(i, &mut d) == 0) {
                    let name = api.name.and_then(|f| text(|p, l| f(d, p, l))).unwrap_or_default();
                    devices.push((name, d as usize));
                }
            }
            let driver = api.driver.and_then(|f| text(|p, l| f(p, l)));
            Some(Self { lib, api, devices, driver })
        }
    }

    pub fn read(&self, dev: usize) -> NvReading {
        let d = dev as Dev;
        let a = &self.api;
        fn u(f: Option<unsafe extern "C" fn(Dev, *mut u32) -> Ret>, d: Dev) -> Option<u32> {
            let mut v = 0;
            f.filter(|f| unsafe { f(d, &mut v) } == 0).map(|_| v)
        }
        let kinded = |f: Option<unsafe extern "C" fn(Dev, u32, *mut u32) -> Ret>, k: u32| {
            let mut v = 0;
            f.filter(|f| unsafe { f(d, k, &mut v) } == 0).map(|_| v)
        };
        let mut r = NvReading::default();
        let mut ut = Utilization::default();
        if a.util.is_some_and(|f| unsafe { f(d, &mut ut) } == 0) {
            r.util = Some(ut.gpu as f32);
        }
        let mut m = MemoryV2 { version: size_of::<MemoryV2>() as u32 | (2 << 24), ..Default::default() };
        if a.mem.is_some_and(|f| unsafe { f(d, &mut m) } == 0) {
            (r.vram_used, r.vram_total) = (Some(m.used), Some(m.total));
        }
        r.temp_c = kinded(a.temp, 0).map(|v| v as f32);
        r.core_mhz = kinded(a.clock, 0);
        r.mem_mhz = kinded(a.clock, 2);
        r.core_max_mhz = kinded(a.max_clock, 0);
        r.power_w = u(a.power, d).map(|v| v as f32 / 1000.0);
        r.power_limit_w = u(a.limit, d).map(|v| v as f32 / 1000.0);
        r.fan_pct = u(a.fan, d);
        let mut fan = FanRpm { version: size_of::<FanRpm>() as u32 | (1 << 24), ..Default::default() };
        if a.fan_rpm.is_some_and(|f| unsafe { f(d, &mut fan) } == 0) {
            r.fan_rpm = Some(fan.speed);
        }
        r.pstate = u(a.pstate, d).filter(|p| *p <= 15);
        r.pcie = u(a.pcie_gen, d).zip(u(a.pcie_width, d));
        r
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            if let Some(f) = self.api.shutdown {
                f();
            }
            _ = FreeLibrary(self.lib);
        }
    }
}
