//! Small safe-ish helpers shared by every system module.

use std::fmt;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Converts a fixed-size buffer, stopping at the first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// # Safety
/// `p` must be null or point to a NUL-terminated UTF-16 string.
pub unsafe fn from_pwstr(p: PWSTR) -> String {
    if p.is_null() { String::new() } else { unsafe { String::from_utf16_lossy(p.as_wide()) } }
}

/// Closes the handle on drop.
pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe { _ = CloseHandle(self.0) };
        }
    }
}
unsafe impl Send for Handle {}

/// Failure of something the user asked for. Access problems are kept apart from real failures
/// so the UI can offer elevation instead of reporting a generic error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    AccessDenied,
    NotFound,
    /// We refuse to do it, with the reason.
    Refused(String),
    Failed(String),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessDenied if is_elevated() => {
                f.write_str("Access denied. Windows protects this item, even from administrators.")
            }
            Self::AccessDenied => f.write_str("Access denied. Restart as administrator to do this."),
            Self::NotFound => f.write_str("It no longer exists."),
            Self::Refused(s) | Self::Failed(s) => f.write_str(s),
        }
    }
}

impl From<windows::core::Error> for ActionError {
    fn from(e: windows::core::Error) -> Self {
        let code = e.code();
        if code == ERROR_ACCESS_DENIED.to_hresult() || code == E_ACCESSDENIED {
            Self::AccessDenied
        } else if code == ERROR_FILE_NOT_FOUND.to_hresult()
            || code == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult()
        {
            Self::NotFound
        } else {
            Self::Failed(format!("{} (0x{:08X})", e.message().trim(), code.0))
        }
    }
}

impl From<WIN32_ERROR> for ActionError {
    fn from(e: WIN32_ERROR) -> Self {
        windows::core::Error::from(e.to_hresult()).into()
    }
}

pub type ActionResult<T = ()> = Result<T, ActionError>;

pub fn is_elevated() -> bool {
    use std::sync::OnceLock;
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let tok = Handle(tok);
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0;
        GetTokenInformation(
            tok.0,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok()
            && e.TokenIsElevated != 0
    })
}

// ---------------------------------------------------------------------------------------------
// Registry

pub struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { _ = RegCloseKey(self.0) };
    }
}

pub enum RegValue {
    Str(String),
    Dword(u32),
    Binary(Vec<u8>),
    Other,
}

impl Key {
    pub fn open(root: HKEY, path: &str) -> Option<Self> {
        Self::open_with(root, path, KEY_READ).ok()
    }

    pub fn open_with(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> ActionResult<Self> {
        let p = wide(path);
        let mut k = HKEY::default();
        let r = unsafe { RegOpenKeyExW(root, PCWSTR(p.as_ptr()), None, access, &mut k) };
        if r.is_ok() { Ok(Self(k)) } else { Err(r.into()) }
    }

    pub fn create(root: HKEY, path: &str) -> ActionResult<Self> {
        let p = wide(path);
        let mut k = HKEY::default();
        let r = unsafe {
            RegCreateKeyExW(
                root,
                PCWSTR(p.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut k,
                None,
            )
        };
        if r.is_ok() { Ok(Self(k)) } else { Err(r.into()) }
    }

    pub fn raw(&self) -> HKEY {
        self.0
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 256];
        for i in 0.. {
            let mut len = buf.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None)
            };
            if r.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    pub fn values(&self) -> Vec<(String, RegValue)> {
        let mut out = Vec::new();
        let mut name = vec![0u16; 16384];
        let mut data = vec![0u8; 32768];
        for i in 0.. {
            let (mut nlen, mut dlen, mut ty) = (name.len() as u32, data.len() as u32, 0u32);
            let r = unsafe {
                RegEnumValueW(
                    self.0,
                    i,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut nlen,
                    None,
                    Some(&mut ty),
                    Some(data.as_mut_ptr()),
                    Some(&mut dlen),
                )
            };
            if r == ERROR_MORE_DATA {
                continue;
            }
            if r.is_err() {
                break;
            }
            let n = String::from_utf16_lossy(&name[..nlen as usize]);
            out.push((n, decode(REG_VALUE_TYPE(ty), &data[..dlen as usize])));
        }
        out
    }

    pub fn get(&self, name: &str) -> Option<RegValue> {
        let n = wide(name);
        let (mut ty, mut len) = (REG_VALUE_TYPE(0), 0u32);
        unsafe {
            RegQueryValueExW(self.0, PCWSTR(n.as_ptr()), None, Some(&mut ty), None, Some(&mut len)).ok().ok()?;
            let mut data = vec![0u8; len as usize];
            RegQueryValueExW(
                self.0,
                PCWSTR(n.as_ptr()),
                None,
                Some(&mut ty),
                Some(data.as_mut_ptr()),
                Some(&mut len),
            )
            .ok()
            .ok()?;
            data.truncate(len as usize);
            Some(decode(ty, &data))
        }
    }

    pub fn string(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            RegValue::Str(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            _ => None,
        }
    }

    pub fn dword(&self, name: &str) -> Option<u32> {
        match self.get(name)? {
            RegValue::Dword(d) => Some(d),
            _ => None,
        }
    }

    pub fn set_binary(&self, name: &str, data: &[u8]) -> ActionResult {
        let n = wide(name);
        let r = unsafe { RegSetValueExW(self.0, PCWSTR(n.as_ptr()), None, REG_BINARY, Some(data)) };
        if r.is_ok() { Ok(()) } else { Err(r.into()) }
    }

    pub fn set_string(&self, name: &str, value: &str) -> ActionResult {
        let n = wide(name);
        let v = wide(value);
        let bytes: &[u8] = bytemuck::cast_slice(&v);
        let r = unsafe { RegSetValueExW(self.0, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes)) };
        if r.is_ok() { Ok(()) } else { Err(r.into()) }
    }

    pub fn delete_value(&self, name: &str) -> ActionResult {
        let n = wide(name);
        let r = unsafe { RegDeleteValueW(self.0, PCWSTR(n.as_ptr())) };
        if r.is_ok() || r == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(r.into()) }
    }
}

fn decode(ty: REG_VALUE_TYPE, data: &[u8]) -> RegValue {
    match ty {
        REG_SZ | REG_EXPAND_SZ => {
            let w: Vec<u16> = data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            RegValue::Str(from_wide(&w))
        }
        REG_DWORD if data.len() >= 4 => RegValue::Dword(u32::from_le_bytes(data[..4].try_into().unwrap())),
        REG_BINARY => RegValue::Binary(data.to_vec()),
        _ => RegValue::Other,
    }
}

// ---------------------------------------------------------------------------------------------
// Performance Data Helper

/// PDH_FMT_NOCAP100: multi-core figures may exceed 100.
const NOCAP100: u32 = 0x8000;

/// One PDH query. Counter names are always the English ones, so it works on any display language.
pub struct Pdh {
    query: PDH_HQUERY,
    buf: Vec<u64>,
}
unsafe impl Send for Pdh {}

#[derive(Clone, Copy)]
pub struct Counter(PDH_HCOUNTER);
unsafe impl Send for Counter {}

impl Pdh {
    pub fn new() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        (unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } == 0).then_some(Self { query, buf: Vec::new() })
    }

    pub fn add(&self, path: &str) -> Option<Counter> {
        let p = wide(path);
        let mut c = PDH_HCOUNTER::default();
        (unsafe { PdhAddEnglishCounterW(self.query, PCWSTR(p.as_ptr()), 0, &mut c) } == 0).then_some(Counter(c))
    }

    pub fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    pub fn value(&self, c: Counter) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        let r = unsafe {
            PdhGetFormattedCounterValue(c.0, PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100), None, &mut v)
        };
        (r == 0 && v.CStatus <= PDH_CSTATUS_NEW_DATA).then_some(unsafe { v.Anonymous.doubleValue })
    }

    /// Calls `f(instance_name, value)` for each valid instance of a wildcard counter.
    pub fn each(&mut self, c: Counter, mut f: impl FnMut(&[u16], f64)) -> bool {
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100);
        unsafe {
            for _ in 0..4 {
                let (mut size, mut count) = ((self.buf.len() * 8) as u32, 0u32);
                let ptr = (size > 0).then_some(self.buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W);
                let r = PdhGetFormattedCounterArrayW(c.0, fmt, &mut size, &mut count, ptr);
                if r == PDH_MORE_DATA {
                    self.buf.resize(size as usize / 8 + 512, 0);
                    continue;
                }
                if r != 0 {
                    return false;
                }
                if count == 0 || self.buf.is_empty() {
                    return true;
                }
                let items =
                    std::slice::from_raw_parts(self.buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize);
                for it in items {
                    if it.FmtValue.CStatus <= PDH_CSTATUS_NEW_DATA {
                        f(it.szName.as_wide(), it.FmtValue.Anonymous.doubleValue);
                    }
                }
                return true;
            }
        }
        false
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

// ---------------------------------------------------------------------------------------------
// Undocumented-but-stable ntdll entry points, the same ones Task Manager and Process Explorer use.

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    pub fn NtQuerySystemInformation(class: u32, info: *mut u8, len: u32, ret: *mut u32) -> i32;
    pub fn NtQueryInformationProcess(h: HANDLE, class: u32, info: *mut u8, len: u32, ret: *mut u32) -> i32;
    pub fn NtSuspendProcess(h: HANDLE) -> i32;
    pub fn NtResumeProcess(h: HANDLE) -> i32;
}

pub const NT_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
pub const NT_ACCESS_DENIED: i32 = 0xC0000022u32 as i32;

pub fn nt_result(status: i32) -> ActionResult {
    match status {
        s if s >= 0 => Ok(()),
        NT_ACCESS_DENIED => Err(ActionError::AccessDenied),
        s => Err(ActionError::Failed(format!("Windows returned status 0x{:08X}", s as u32))),
    }
}
