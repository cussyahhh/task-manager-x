//! Explorer integration, version information and icons.

use super::win::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

/// Initialises COM for the calling thread for as long as it lives.
pub struct Com;
impl Com {
    pub fn init() -> Self {
        unsafe { _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Opens the containing folder with the file selected.
pub fn reveal(path: &str) -> ActionResult {
    let p = wide(path);
    unsafe {
        if GetFileAttributesW(PCWSTR(p.as_ptr())) == INVALID_FILE_ATTRIBUTES {
            return Err(ActionError::Failed(format!("{path} can't be found.")));
        }
        let pidl = ILCreateFromPathW(PCWSTR(p.as_ptr()));
        if pidl.is_null() {
            return Err(ActionError::NotFound);
        }
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        ILFree(Some(pidl));
        Ok(r?)
    }
}

/// Explorer's own Properties dialog for a file.
pub fn file_properties(path: &str) -> ActionResult {
    let p = wide(path);
    let mut e = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        lpVerb: w!("properties"),
        lpFile: PCWSTR(p.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut e)? };
    Ok(())
}

pub fn open(target: &str) -> ActionResult {
    let t = wide(target);
    let r = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(t.as_ptr()), None, None, SW_SHOWNORMAL) };
    if r.0 as isize > 32 { Ok(()) } else { Err(unsafe { GetLastError() }.into()) }
}

/// Starts this program again elevated. The user sees the usual Windows prompt.
pub fn relaunch_elevated(args: &str) -> ActionResult {
    let exe = wide(&std::env::current_exe().map_err(|e| ActionError::Failed(e.to_string()))?.to_string_lossy());
    let args = wide(args);
    let r = unsafe {
        ShellExecuteW(None, w!("runas"), PCWSTR(exe.as_ptr()), PCWSTR(args.as_ptr()), None, SW_SHOWNORMAL)
    };
    match r.0 as isize {
        n if n > 32 => Ok(()),
        _ if unsafe { GetLastError() } == ERROR_CANCELLED => {
            Err(ActionError::Refused("The administrator prompt was cancelled.".into()))
        }
        _ => Err(unsafe { GetLastError() }.into()),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Version {
    pub description: String,
    pub company: String,
    pub version: String,
}

pub fn version_info(path: &str) -> Option<Version> {
    let p = wide(path);
    let p = PCWSTR(p.as_ptr());
    unsafe {
        let n = GetFileVersionInfoSizeW(p, None);
        if n == 0 {
            return None;
        }
        let mut data = vec![0u32; n as usize / 4 + 1];
        let d = data.as_mut_ptr() as *mut _;
        GetFileVersionInfoW(p, None, n, d).ok()?;
        let query = |sub: &str| -> Option<(*const u16, usize)> {
            let s = wide(sub);
            let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
            (VerQueryValueW(d, PCWSTR(s.as_ptr()), &mut ptr, &mut len).as_bool() && len > 0)
                .then_some((ptr as *const u16, len as usize))
        };
        let (lang, code) = query(r"\VarFileInfo\Translation").map_or((0x409, 0x4B0), |(t, _)| (*t, *t.add(1)));
        let get = |field: &str| {
            [(lang, code), (0x409, 0x4B0), (0x409, 0x4E4)]
                .iter()
                .find_map(|(l, c)| query(&format!(r"\StringFileInfo\{l:04x}{c:04x}\{field}")))
                .map(|(s, n)| from_wide(std::slice::from_raw_parts(s, n)).trim().to_owned())
                .unwrap_or_default()
        };
        Some(Version {
            description: get("FileDescription"),
            company: get("CompanyName"),
            version: get("ProductVersion"),
        })
    }
}

/// The file's icon as `size` x `size` straight-alpha RGBA.
pub fn icon_rgba(path: &str, size: i32) -> Option<Vec<u8>> {
    let w = wide(path);
    if w.len() > 260 {
        return None;
    }
    let mut name = [0u16; 260];
    name[..w.len()].copy_from_slice(&w);
    unsafe {
        let mut icons = [HICON::default()];
        let n = PrivateExtractIconsW(&name, 0, size, size, Some(&mut icons), None, 0);
        if n == 0 || n == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let out = hicon_rgba(icons[0], size);
        _ = DestroyIcon(icons[0]);
        out
    }
}

unsafe fn hicon_rgba(icon: HICON, size: i32) -> Option<Vec<u8>> {
    unsafe {
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = size;
        bi.bmiHeader.biHeight = -size;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, bmp.into());
        let len = (size * size * 4) as usize;
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, len);
        px.fill(0);
        let ok = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL).is_ok();
        _ = GdiFlush();
        let mut out = px.to_vec();
        if ok && out.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            // Old icon without an alpha channel: the mask decides which pixels are visible.
            px.fill(0);
            _ = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_MASK);
            _ = GdiFlush();
            for (o, m) in out.as_chunks_mut::<4>().0.iter_mut().zip(px.as_chunks::<4>().0) {
                o[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        SelectObject(dc, old);
        _ = DeleteObject(bmp.into());
        _ = DeleteDC(dc);
        for p in out.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        (ok && out.as_chunks::<4>().0.iter().any(|p| p[3] != 0)).then_some(out)
    }
}

/// (target, arguments) of a shortcut.
pub fn resolve_link(path: &str) -> Option<(String, String)> {
    let p = wide(path);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(PCWSTR(p.as_ptr()), STGM_READ).ok()?;
        let (mut target, mut args) = ([0u16; 1024], [0u16; 1024]);
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        _ = link.GetArguments(&mut args);
        Some((from_wide(&target), from_wide(&args)))
    }
}

pub fn expand_env(s: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let w = wide(s);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() { s.to_owned() } else { from_wide(&buf) }
}
