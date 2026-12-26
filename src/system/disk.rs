//! Physical disks and the volumes on them.
//!
//! Throughput and busy time come from IOCTL_DISK_PERFORMANCE on a handle opened without read or
//! write access, which needs no administrator rights and costs a few microseconds per disk.

use super::win::*;
use std::time::Instant;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;

use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    pub letter: String,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    pub disk: Option<u32>,
    pub kind: &'static str,
}

#[derive(Clone, Debug, Default)]
pub struct DiskSample {
    pub number: u32,
    pub model: String,
    pub kind: &'static str,
    pub capacity: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    /// Share of time with at least one request outstanding, 0..=100.
    pub active: Option<f32>,
    pub letters: String,
}

struct Disk {
    handle: Handle,
    number: u32,
    model: String,
    kind: &'static str,
    capacity: u64,
    letters: String,
    prev: Option<(DISK_PERFORMANCE, Instant)>,
}

pub struct DiskCollector {
    disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
}

fn open(path: &str) -> Option<Handle> {
    let p = wide(path);
    unsafe {
        CreateFileW(
            PCWSTR(p.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()
        .map(Handle)
    }
}

fn ioctl<I, O: Default>(h: &Handle, code: u32, input: Option<&I>) -> Option<O> {
    let mut out = O::default();
    let mut n = 0;
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            input.map(|i| i as *const I as *const _),
            input.map_or(0, |_| size_of::<I>() as u32),
            Some(&mut out as *mut O as *mut _),
            size_of::<O>() as u32,
            Some(&mut n),
            None,
        )
        .ok()?;
    }
    Some(out)
}

fn describe(h: &Handle) -> (String, &'static str) {
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut buf = [0u64; 128];
    let mut n = 0;
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&q as *const _ as *const _),
            size_of_val(&q) as u32,
            Some(buf.as_mut_ptr() as *mut _),
            size_of_val(&buf) as u32,
            Some(&mut n),
            None,
        )
        .is_ok()
    };
    if !ok {
        return (String::new(), "Disk");
    }
    let d = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
    let bytes: &[u8] = bytemuck::cast_slice(&buf);
    let text = |off: u32| {
        if off == 0 || off as usize >= bytes.len() {
            return String::new();
        }
        let s = &bytes[off as usize..];
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        String::from_utf8_lossy(&s[..end]).trim().to_owned()
    };
    let (vendor, product) = (text(d.VendorIdOffset), text(d.ProductIdOffset));
    let model = if vendor.is_empty() || vendor.eq_ignore_ascii_case("nvme") || product.starts_with(&vendor) {
        product
    } else {
        format!("{vendor} {product}")
    };
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let spins = ioctl::<_, DEVICE_SEEK_PENALTY_DESCRIPTOR>(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q))
        .map(|p| p.IncursSeekPenalty);
    let kind = match (d.BusType, spins) {
        (BusTypeNvme, _) => "NVMe SSD",
        (BusTypeUsb, _) => "USB drive",
        (BusTypeFileBackedVirtual | BusTypeVirtual, _) => "Virtual disk",
        (_, Some(true)) => "HDD",
        (_, Some(false)) => "SSD",
        _ => "Disk",
    };
    (model, kind)
}

pub fn volumes() -> Vec<Volume> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let c = (b'A' + i as u8) as char;
        let root = wide(&format!("{c}:\\"));
        let root = PCWSTR(root.as_ptr());
        let kind = match unsafe { GetDriveTypeW(root) } {
            2 => "Removable",
            3 => "Local",
            // Network shares can block for many seconds when offline, so they are listed but not queried.
            4 => "Network",
            5 => "Optical",
            6 => "RAM disk",
            _ => "Unknown",
        };
        let mut v = Volume { letter: format!("{c}:"), kind, ..Default::default() };
        if kind != "Network" {
            let (mut label, mut fs) = ([0u16; 261], [0u16; 32]);
            unsafe {
                if GetVolumeInformationW(root, Some(&mut label), None, None, None, Some(&mut fs)).is_ok() {
                    v.label = from_wide(&label);
                    v.fs = from_wide(&fs);
                }
                _ = GetDiskFreeSpaceExW(root, None, Some(&mut v.total), Some(&mut v.free));
            }
            v.disk = open(&format!(r"\\.\{c}:"))
                .and_then(|h| ioctl::<(), STORAGE_DEVICE_NUMBER>(&h, IOCTL_STORAGE_GET_DEVICE_NUMBER, None))
                .filter(|_| kind != "Optical")
                .map(|n| n.DeviceNumber);
        }
        out.push(v);
    }
    out
}

impl Default for DiskCollector {
    fn default() -> Self {
        let mut s = Self { disks: Vec::new(), volumes: Vec::new() };
        s.rescan();
        s
    }
}

impl DiskCollector {
    /// Picks up added or removed drives and refreshes free space. Called every few seconds.
    pub fn rescan(&mut self) {
        self.volumes = volumes();
        for n in 0..32u32 {
            let known = self.disks.iter().position(|d| d.number == n);
            let letters = self
                .volumes
                .iter()
                .filter(|v| v.disk == Some(n))
                .map(|v| v.letter.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            match (known, open(&format!(r"\\.\PhysicalDrive{n}"))) {
                (Some(i), Some(_)) => self.disks[i].letters = letters,
                (Some(i), None) => {
                    self.disks.remove(i);
                }
                (None, Some(handle)) => {
                    let (model, kind) = describe(&handle);
                    let capacity = ioctl::<(), DISK_GEOMETRY_EX>(&handle, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None)
                        .map_or(0, |g| g.DiskSize as u64);
                    // An empty card reader slot. It is picked up once a card is inserted.
                    if capacity == 0 {
                        continue;
                    }
                    self.disks.push(Disk { handle, number: n, model, kind, capacity, letters, prev: None });
                }
                (None, None) => {}
            }
        }
        self.disks.sort_by_key(|d| d.number);
    }

    pub fn sample(&mut self, out: &mut Vec<DiskSample>) {
        out.resize_with(self.disks.len(), Default::default);
        for (d, o) in self.disks.iter_mut().zip(out) {
            if o.number != d.number || o.model != d.model || o.letters != d.letters || o.capacity != d.capacity {
                *o = DiskSample {
                    number: d.number,
                    model: d.model.clone(),
                    kind: d.kind,
                    capacity: d.capacity,
                    letters: d.letters.clone(),
                    ..Default::default()
                };
            }
            o.kind = d.kind;
            let Some(p) = ioctl::<(), DISK_PERFORMANCE>(&d.handle, IOCTL_DISK_PERFORMANCE, None) else {
                (o.read_bps, o.write_bps, o.active) = (0, 0, None);
                continue;
            };
            let now = Instant::now();
            if let Some((q, t)) = &d.prev {
                let secs = now.duration_since(*t).as_secs_f64();
                if secs > 0.0 {
                    let rate = |a: i64, b: i64| ((a - b).max(0) as f64 / secs) as u64;
                    o.read_bps = rate(p.BytesRead, q.BytesRead);
                    o.write_bps = rate(p.BytesWritten, q.BytesWritten);
                }
                let span = p.QueryTime - q.QueryTime;
                let idle = p.IdleTime - q.IdleTime;
                o.active = (span > 0).then(|| (100.0 - 100.0 * idle as f32 / span as f32).clamp(0.0, 100.0));
            }
            d.prev = Some((p, now));
        }
    }
}
