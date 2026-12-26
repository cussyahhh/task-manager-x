//! Programs that start with Windows: Run registry keys, startup folders and packaged apps.
//!
//! Enabling and disabling uses the same `StartupApproved` values as Task Manager and Windows
//! Settings, so the original entry is never changed or deleted and all three always agree.

use super::shell;
use super::win::*;
use std::path::{Path, PathBuf};
use windows::Win32::System::Registry::*;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const PACKAGES: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    CommonFolder,
    /// Store app. Listed only: Windows has no public interface for another program to switch these.
    Package,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserRun => "Registry (this user)",
            Self::MachineRun => "Registry (all users)",
            Self::MachineRun32 => "Registry (all users, 32-bit)",
            Self::UserFolder => "Startup folder (this user)",
            Self::CommonFolder => "Startup folder (all users)",
            Self::Package => "Store app",
        }
    }

    pub fn needs_admin(self) -> bool {
        matches!(self, Self::MachineRun | Self::MachineRun32 | Self::CommonFolder)
    }

    fn root(self) -> HKEY {
        if self.needs_admin() { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
    }

    fn approved(self) -> String {
        let leaf = match self {
            Self::MachineRun32 => "Run32",
            Self::UserFolder | Self::CommonFolder => "StartupFolder",
            _ => "Run",
        };
        format!(r"{APPROVED}\{leaf}")
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Name of the registry value or shortcut file.
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub command: String,
    pub path: String,
    pub source: Source,
    pub enabled: bool,
    /// The program it points at no longer exists.
    pub invalid: bool,
    pub search: String,
}

/// The first byte's lowest bit means "disabled". A missing value means enabled.
pub fn approved_enabled(data: Option<&[u8]>) -> bool {
    data.and_then(|d| d.first()).is_none_or(|b| b & 1 == 0)
}

/// Extracts the program from a command line. Unquoted paths may contain spaces, so it tries each
/// possible end in turn, like Windows does.
pub fn program_of(cmd: &str, exists: impl Fn(&str) -> bool) -> String {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").to_owned();
    }
    let ends = cmd.match_indices(' ').map(|(i, _)| i).chain(std::iter::once(cmd.len()));
    for end in ends {
        let c = &cmd[..end];
        if exists(c) {
            return c.to_owned();
        }
        let exe = format!("{c}.exe");
        if exists(&exe) {
            return exe;
        }
    }
    let lower = cmd.to_ascii_lowercase();
    match lower.find(".exe") {
        Some(i) => cmd[..i + 4].to_owned(),
        None => cmd.split(' ').next().unwrap_or("").to_owned(),
    }
}

fn is_file(p: &str) -> bool {
    Path::new(p).is_file()
}

/// Bare names such as `rundll32.exe` are found through the search path.
fn locate(p: String) -> String {
    if p.contains(['\\', '/']) || p.is_empty() {
        return p;
    }
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    [format!(r"{win}\System32\{p}"), format!(r"{win}\{p}")].into_iter().find(|c| is_file(c)).unwrap_or(p)
}

fn build(id: String, command: String, target: Option<String>, source: Source, enabled: bool) -> Entry {
    let path = target.unwrap_or_else(|| locate(program_of(&shell::expand_env(&command), is_file)));
    let v = shell::version_info(&path).unwrap_or_default();
    let stem = id.strip_suffix(".lnk").unwrap_or(&id).to_owned();
    // Squirrel-based apps all start through a launcher that calls itself "Update".
    let name = if v.description.is_empty() || v.description == "Update" { stem } else { v.description };
    let search = format!("{name}\n{id}\n{}\n{path}", v.company).to_lowercase();
    Entry { invalid: !is_file(&path), id, name, publisher: v.company, command, path, source, enabled, search }
}

fn folder(source: Source) -> Option<PathBuf> {
    let base = std::env::var_os(if source == Source::UserFolder { "APPDATA" } else { "ProgramData" })?;
    Some(Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
}

/// Reads every startup entry. Slow enough (it opens each program file) to belong on a worker thread.
pub fn list() -> Vec<Entry> {
    let mut out = Vec::new();
    for (source, path) in [(Source::UserRun, RUN), (Source::MachineRun, RUN), (Source::MachineRun32, RUN32)] {
        let approved = Key::open(source.root(), &source.approved());
        let Some(k) = Key::open(source.root(), path) else { continue };
        for (name, v) in k.values() {
            let RegValue::Str(cmd) = v else { continue };
            if cmd.trim().is_empty() || name.is_empty() {
                continue;
            }
            let on = is_enabled(approved.as_ref(), &name);
            out.push(build(name, cmd, None, source, on));
        }
    }
    for source in [Source::UserFolder, Source::CommonFolder] {
        let approved = Key::open(source.root(), &source.approved());
        let Some(dir) = folder(source).and_then(|d| std::fs::read_dir(d).ok()) else { continue };
        for f in dir.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let full = f.path().to_string_lossy().into_owned();
            let (target, cmd) = match shell::resolve_link(&full).filter(|_| name.to_lowercase().ends_with(".lnk")) {
                Some((t, a)) if !t.is_empty() => (t.clone(), format!("{t} {a}").trim().to_owned()),
                _ => (full.clone(), full),
            };
            let on = is_enabled(approved.as_ref(), &name);
            out.push(build(name, cmd, Some(target), source, on));
        }
    }
    packages(&mut out);
    out.sort_by_cached_key(|e| e.name.to_lowercase());
    out
}

fn is_enabled(k: Option<&Key>, name: &str) -> bool {
    match k.and_then(|k| k.get(name)) {
        Some(RegValue::Binary(b)) => approved_enabled(Some(&b)),
        _ => approved_enabled(None),
    }
}

fn packages(out: &mut Vec<Entry>) {
    let Some(root) = Key::open(HKEY_CURRENT_USER, PACKAGES) else { return };
    for family in root.subkeys() {
        let Some(k) = Key::open(HKEY_CURRENT_USER, &format!(r"{PACKAGES}\{family}")) else { continue };
        for task in k.subkeys() {
            let sub = format!(r"{PACKAGES}\{family}\{task}");
            let Some(state) = Key::open(HKEY_CURRENT_USER, &sub).and_then(|k| k.dword("State")) else { continue };
            // "Publisher.AppName_hash" -> "AppName"
            let full = family.split('_').next().unwrap_or(&family);
            let name = full.split_once('.').map_or(full, |(_, n)| n).to_owned();
            out.push(Entry {
                search: format!("{name}\n{family}").to_lowercase(),
                name,
                publisher: String::new(),
                command: format!("{family}!{task}"),
                path: String::new(),
                source: Source::Package,
                enabled: matches!(state, 2 | 4),
                invalid: false,
                id: task,
            });
        }
    }
}

/// Only ever called after the user confirmed the change.
pub fn set_enabled(e: &Entry, on: bool) -> ActionResult {
    if e.source == Source::Package {
        return Err(ActionError::Refused("Store apps are switched in Windows Settings.".into()));
    }
    let mut data = [0u8; 12];
    data[0] = if on { 2 } else { 3 };
    if !on {
        // Windows stores when it was disabled.
        let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
        data[4..8].copy_from_slice(&t.dwLowDateTime.to_le_bytes());
        data[8..12].copy_from_slice(&t.dwHighDateTime.to_le_bytes());
    }
    Key::create(e.source.root(), &e.source.approved())?.set_binary(&e.id, &data)
}

const SELF_NAME: &str = "TaskManagerX";

pub fn launches_at_login() -> bool {
    Key::open(HKEY_CURRENT_USER, RUN).is_some_and(|k| k.string(SELF_NAME).is_some())
}

pub fn set_launch_at_login(on: bool) -> ActionResult {
    let k = Key::create(HKEY_CURRENT_USER, RUN)?;
    if !on {
        return k.delete_value(SELF_NAME);
    }
    let exe = std::env::current_exe().map_err(|e| ActionError::Failed(e.to_string()))?;
    k.set_string(SELF_NAME, &format!("\"{}\" --tray", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_flag() {
        assert!(approved_enabled(None));
        assert!(approved_enabled(Some(&[2, 0, 0, 0])));
        assert!(approved_enabled(Some(&[6])));
        assert!(!approved_enabled(Some(&[3, 0, 0, 0])));
        assert!(!approved_enabled(Some(&[7])));
    }

    #[test]
    fn program_parsing() {
        let real = |p: &str| p == r"C:\Program Files\App\app.exe";
        assert_eq!(program_of(r#""C:\a b\c.exe" -x "y""#, real), r"C:\a b\c.exe");
        assert_eq!(program_of(r"C:\Program Files\App\app.exe --min", real), r"C:\Program Files\App\app.exe");
        assert_eq!(program_of(r"C:\Program Files\App\app --min", real), r"C:\Program Files\App\app.exe");
        assert_eq!(program_of(r"C:\Gone Dir\x.exe /s", real), r"C:\Gone Dir\x.exe");
        assert_eq!(program_of("rundll32 foo", |_| false), "rundll32");
    }
}
