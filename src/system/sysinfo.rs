//! Facts that do not change while the app runs: Windows version, board, BIOS and memory modules.

use super::win::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;

#[derive(Clone, Debug, Default)]
pub struct MemoryModule {
    pub slot: String,
    pub bytes: u64,
    /// Transfers per second it currently runs at, in millions.
    pub mts: Option<u32>,
    pub kind: &'static str,
    pub maker: String,
    pub part: String,
}

#[derive(Clone, Debug, Default)]
pub struct SysInfo {
    pub os: String,
    pub os_version: String,
    pub computer: String,
    pub arch: &'static str,
    pub board_maker: String,
    pub board: String,
    pub bios: String,
    pub bios_date: String,
    pub modules: Vec<MemoryModule>,
    pub slots: u32,
}

pub fn read() -> SysInfo {
    let mut s = SysInfo::default();
    if let Some(k) = Key::open(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") {
        let build: u32 = k.string("CurrentBuild").and_then(|b| b.parse().ok()).unwrap_or(0);
        s.os = k.string("ProductName").unwrap_or_else(|| "Windows".into());
        // The registry still says "Windows 10" on Windows 11; the build number is what tells them apart.
        if build >= 22000 {
            s.os = s.os.replace("Windows 10", "Windows 11");
        }
        let ubr = k.dword("UBR").map_or(String::new(), |u| format!(".{u}"));
        s.os_version = format!("{} (build {build}{ubr})", k.string("DisplayVersion").unwrap_or_default());
    }
    s.computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mut si = SYSTEM_INFO::default();
    unsafe { GetNativeSystemInfo(&mut si) };
    s.arch = match unsafe { si.Anonymous.Anonymous.wProcessorArchitecture.0 } {
        9 => "64-bit (x64)",
        12 => "64-bit (ARM64)",
        0 => "32-bit (x86)",
        _ => "Unknown",
    };
    unsafe {
        let n = GetSystemFirmwareTable(RSMB, 0, None);
        let mut buf = vec![0u8; n as usize];
        if n > 8 && GetSystemFirmwareTable(RSMB, 0, Some(&mut buf)) == n {
            parse_smbios(&buf[8..], &mut s);
        }
    }
    s
}

/// Walks the SMBIOS structures: 0 = BIOS, 2 = board, 17 = memory module.
pub fn parse_smbios(mut t: &[u8], s: &mut SysInfo) {
    while t.len() >= 4 {
        let (ty, len) = (t[0], t[1] as usize);
        if len < 4 || len > t.len() {
            return;
        }
        let body = &t[..len];
        // Strings follow the formatted part and end with an empty one.
        let Some(end) = t[len..].windows(2).position(|w| w == [0, 0]) else { return };
        let strings = &t[len..len + end];
        let text = |off: usize| -> String {
            match body.get(off) {
                Some(&i) if i > 0 => strings
                    .split(|&c| c == 0)
                    .nth(i as usize - 1)
                    .map(|b| String::from_utf8_lossy(b).trim().to_owned())
                    .unwrap_or_default(),
                _ => String::new(),
            }
        };
        let word = |off: usize| body.get(off..off + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        let dword = |off: usize| body.get(off..off + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
        match ty {
            0 => (s.bios, s.bios_date) = (format!("{} {}", text(4), text(5)).trim().to_owned(), text(8)),
            2 if s.board.is_empty() => (s.board_maker, s.board) = (text(4), text(5)),
            17 => {
                s.slots += 1;
                let bytes = match word(0x0C) {
                    0 | 0xFFFF => 0,
                    0x7FFF => (dword(0x1C) as u64 & 0x7FFF_FFFF) << 20,
                    v if v & 0x8000 != 0 => ((v & 0x7FFF) as u64) << 10,
                    v => (v as u64) << 20,
                };
                if bytes > 0 {
                    let speed = |off: usize, ext: usize| match word(off) {
                        0 => None,
                        0xFFFF => Some(dword(ext)).filter(|v| *v > 0),
                        v => Some(v as u32),
                    };
                    let kind = match body.get(0x12) {
                        Some(0x18) => "DDR3",
                        Some(0x1A) => "DDR4",
                        Some(0x1E) => "LPDDR4",
                        Some(0x22) => "DDR5",
                        Some(0x23) => "LPDDR5",
                        _ => "RAM",
                    };
                    s.modules.push(MemoryModule {
                        slot: format!("{} {}", text(0x11), text(0x10)).trim().to_owned(),
                        bytes,
                        mts: speed(0x20, 0x58).or_else(|| speed(0x15, 0x54)),
                        kind,
                        maker: text(0x17),
                        part: text(0x1A),
                    });
                }
            }
            127 => return,
            _ => {}
        }
        t = &t[len + end + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_module() {
        let mut m = vec![0u8; 0x5C];
        (m[0], m[1]) = (17, 0x5C);
        m[0x0C..0x0E].copy_from_slice(&0x4000u16.to_le_bytes()); // 16384 MB
        m[0x12] = 0x22;
        m[0x15..0x17].copy_from_slice(&4800u16.to_le_bytes());
        m[0x20..0x22].copy_from_slice(&6000u16.to_le_bytes());
        m[0x10] = 1;
        m[0x17] = 2;
        m.extend(b"DIMM 1\0Maker\0\0");
        let mut s = SysInfo::default();
        parse_smbios(&m, &mut s);
        let d = &s.modules[0];
        assert_eq!((d.bytes, d.mts, d.kind), (16 << 30, Some(6000), "DDR5"));
        assert_eq!((d.slot.as_str(), d.maker.as_str()), ("DIMM 1", "Maker"));
    }

    #[test]
    fn truncated_table_does_not_panic() {
        let mut s = SysInfo::default();
        parse_smbios(&[17, 40, 0, 0, 1, 2, 3], &mut s);
        parse_smbios(&[0, 4, 0, 0, b'a'], &mut s);
        parse_smbios(&[17, 4, 0, 0, 0, 0], &mut s);
        assert!(s.modules.is_empty());
    }
}
