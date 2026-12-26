//! Things the user can do to a process, with the safety checks that go with them.

use super::processes::ProcKey;
use super::win::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::core::{BOOL, PCWSTR, PWSTR};

/// Ending any of these takes Windows down with it, so the app refuses outright.
const VITAL: &[&str] = &[
    "system", "registry", "secure system", "memory compression", "smss.exe", "csrss.exe", "wininit.exe",
    "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe", "ntoskrnl.exe", "vmmem",
];

/// Windows recovers from losing these, but the user will notice.
const IMPORTANT: &[&str] = &[
    "svchost.exe", "dwm.exe", "explorer.exe", "fontdrvhost.exe", "sihost.exe", "ctfmon.exe", "taskhostw.exe",
    "runtimebroker.exe", "spoolsv.exe", "msmpeng.exe", "audiodg.exe", "conhost.exe", "logonui.exe", "dllhost.exe",
    "startmenuexperiencehost.exe", "shellexperiencehost.exe", "searchhost.exe", "wudfhost.exe",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Normal,
    /// Part of Windows: say so in the confirmation.
    Important,
    /// Never touched.
    Vital,
}

pub fn risk(name_lower: &str, key: ProcKey) -> Risk {
    if key.pid <= 4 || VITAL.contains(&name_lower) {
        return Risk::Vital;
    }
    // Windows marks some processes so that ending them stops the whole system.
    let critical = open(key, PROCESS_QUERY_LIMITED_INFORMATION).is_ok_and(|h| {
        let mut c = BOOL(0);
        unsafe { IsProcessCritical(h.0, &mut c).is_ok() && c.as_bool() }
    });
    match critical {
        true => Risk::Vital,
        false if IMPORTANT.contains(&name_lower) => Risk::Important,
        false => Risk::Normal,
    }
}

/// Opens the process and checks it is still the same one, not a newcomer that got its PID.
fn open(key: ProcKey, access: PROCESS_ACCESS_RIGHTS) -> ActionResult<Handle> {
    unsafe {
        let h = Handle(OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, false, key.pid).map_err(|e| {
            if e.code() == ERROR_INVALID_PARAMETER.to_hresult() { ActionError::NotFound } else { e.into() }
        })?);
        let [mut c, mut e, mut k, mut u] = [FILETIME::default(); 4];
        GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u)?;
        let created = ((c.dwHighDateTime as i64) << 32) | c.dwLowDateTime as i64;
        // A finished process lingers while someone holds a handle to it, and touching it says "access denied".
        let exited = e.dwHighDateTime != 0 || e.dwLowDateTime != 0;
        if created != key.created || exited { Err(ActionError::NotFound) } else { Ok(h) }
    }
}

fn guard(name: &str, key: ProcKey) -> ActionResult {
    match risk(&name.to_lowercase(), key) {
        Risk::Vital => Err(ActionError::Refused(format!("{name} is critical to Windows. Changing it would crash your PC."))),
        _ => Ok(()),
    }
}

/// Display name and identity of a process to act on.
pub type ActionTarget = (String, ProcKey);

pub fn end(name: &str, key: ProcKey) -> ActionResult {
    guard(name, key)?;
    let h = open(key, PROCESS_TERMINATE)?;
    unsafe { TerminateProcess(h.0, 1)? };
    Ok(())
}

/// Ends parents first so they cannot restart their children. Reports how many ended and the first failure.
pub fn end_many(items: &[ActionTarget]) -> (usize, Option<(String, ActionError)>) {
    let mut done = 0;
    let mut first = None;
    for (name, key) in items {
        match end(name, *key) {
            Ok(()) => done += 1,
            // It exited because its parent did, which is what we wanted.
            Err(ActionError::NotFound) => done += 1,
            Err(e) => first = first.or(Some((name.clone(), e))),
        }
    }
    (done, first)
}

pub fn suspend(name: &str, key: ProcKey) -> ActionResult {
    guard(name, key)?;
    if key.pid == std::process::id() {
        return Err(ActionError::Refused("Task Manager X can't suspend itself.".into()));
    }
    let h = open(key, PROCESS_SUSPEND_RESUME)?;
    nt_result(unsafe { NtSuspendProcess(h.0) })
}

pub fn resume(key: ProcKey) -> ActionResult {
    let h = open(key, PROCESS_SUSPEND_RESUME)?;
    nt_result(unsafe { NtResumeProcess(h.0) })
}

pub fn command_line(key: ProcKey) -> Option<String> {
    let h = open(key, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buf = vec![0u64; 8192 + 4];
    let mut ret = 0;
    let r = unsafe {
        NtQueryInformationProcess(h.0, 60, buf.as_mut_ptr() as *mut u8, (buf.len() * 8) as u32, &mut ret)
    };
    if r < 0 {
        return None;
    }
    let s = unsafe { &*(buf.as_ptr() as *const UNICODE_STRING) };
    if s.Buffer.is_null() {
        return None;
    }
    let w = unsafe { std::slice::from_raw_parts(s.Buffer.0, s.Length as usize / 2) };
    Some(String::from_utf16_lossy(w)).filter(|s| !s.is_empty())
}

/// Why a process can't be restarted from here, or `None` if it can.
pub fn restart_blocker(path: &str, is_user: bool, risk: Risk) -> Option<&'static str> {
    if path.is_empty() {
        Some("its program file is unknown")
    } else if risk != Risk::Normal {
        Some("Windows manages it")
    } else if !is_user {
        Some("it runs under a system account")
    } else if path.to_lowercase().contains(r"\windowsapps\") {
        Some("Store apps can only be started by Windows")
    } else {
        None
    }
}

/// Ends the process and starts it again with the same command line.
pub fn restart(name: &str, key: ProcKey, path: &str) -> ActionResult {
    guard(name, key)?;
    let cmd = command_line(key).ok_or_else(|| {
        ActionError::Failed("Its command line could not be read, so it was left running.".into())
    })?;
    if is_elevated() && !token_elevated(key) {
        return Err(ActionError::Refused(
            "It runs without administrator rights, but restarting it from here would grant them.".into(),
        ));
    }
    let h = open(key, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE)?;
    unsafe {
        TerminateProcess(h.0, 1)?;
        WaitForSingleObject(h.0, 5000);
        let app = wide(path);
        let mut cmd = wide(&cmd);
        let dir = wide(std::path::Path::new(path).parent().and_then(|p| p.to_str()).unwrap_or(r"C:\"));
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )
        .map_err(|e| ActionError::Failed(format!("{name} was ended but did not start again: {}", e.message())))?;
        drop((Handle(pi.hProcess), Handle(pi.hThread)));
    }
    Ok(())
}

fn token_elevated(key: ProcKey) -> bool {
    use windows::Win32::Security::*;
    let Ok(h) = open(key, PROCESS_QUERY_LIMITED_INFORMATION) else { return true };
    unsafe {
        let mut t = HANDLE::default();
        if OpenProcessToken(h.0, TOKEN_QUERY, &mut t).is_err() {
            return true;
        }
        let t = Handle(t);
        let (mut e, mut n) = (TOKEN_ELEVATION::default(), 0);
        GetTokenInformation(t.0, TokenElevation, Some(&mut e as *mut _ as *mut _), 4, &mut n).is_ok()
            && e.TokenIsElevated != 0
    }
}

pub const PRIORITIES: [(&str, PROCESS_CREATION_FLAGS); 5] = [
    ("High", HIGH_PRIORITY_CLASS),
    ("Above normal", ABOVE_NORMAL_PRIORITY_CLASS),
    ("Normal", NORMAL_PRIORITY_CLASS),
    ("Below normal", BELOW_NORMAL_PRIORITY_CLASS),
    ("Low", IDLE_PRIORITY_CLASS),
];

pub fn priority(key: ProcKey) -> Option<u32> {
    let h = open(key, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    Some(unsafe { GetPriorityClass(h.0) }).filter(|p| *p != 0)
}

pub fn set_priority(name: &str, key: ProcKey, p: PROCESS_CREATION_FLAGS) -> ActionResult {
    guard(name, key)?;
    let h = open(key, PROCESS_SET_INFORMATION)?;
    unsafe { SetPriorityClass(h.0, p)? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    fn victim() -> (Child, ProcKey) {
        let c = Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let mut col = crate::system::processes::ProcCollector::new(1);
        let mut v = Vec::new();
        col.sample(&mut v, &Default::default(), &Default::default());
        let key = v.iter().find(|r| r.info.key.pid == c.id()).unwrap().info.key;
        (c, key)
    }

    fn status(key: ProcKey) -> crate::system::processes::Status {
        let mut v = Vec::new();
        crate::system::processes::ProcCollector::new(1).sample(&mut v, &Default::default(), &Default::default());
        v.iter().find(|r| r.info.key == key).unwrap().status
    }

    #[test]
    fn suspend_resume_and_end() {
        use crate::system::processes::Status;
        let (mut c, key) = victim();
        assert!(command_line(key).unwrap().contains("127.0.0.1"));
        suspend("ping.exe", key).unwrap();
        assert_eq!(status(key), Status::Suspended);
        resume(key).unwrap();
        assert_eq!(status(key), Status::Running);
        set_priority("ping.exe", key, BELOW_NORMAL_PRIORITY_CLASS).unwrap();
        assert_eq!(priority(key), Some(BELOW_NORMAL_PRIORITY_CLASS.0));
        end("ping.exe", key).unwrap();
        assert_eq!(c.wait().unwrap().code(), Some(1));
        assert_eq!(end("ping.exe", key), Err(ActionError::NotFound));
    }

    #[test]
    fn reused_pid_is_not_touched() {
        let (mut c, key) = victim();
        let stale = ProcKey { created: key.created - 1, ..key };
        assert_eq!(end("ping.exe", stale), Err(ActionError::NotFound));
        assert!(c.try_wait().unwrap().is_none(), "the process must still be running");
        c.kill().unwrap();
        _ = c.wait();
    }

    #[test]
    fn vital_processes_are_refused() {
        // Checked by name before anything is opened, so nothing real is at risk here.
        for n in ["csrss.exe", "LSASS.EXE", "System"] {
            assert!(matches!(guard(n, ProcKey { pid: u32::MAX - 3, created: 0 }), Err(ActionError::Refused(_))));
        }
        assert!(matches!(guard("x.exe", ProcKey { pid: 4, created: 0 }), Err(ActionError::Refused(_))));
        assert_eq!(risk("notepad.exe", ProcKey { pid: u32::MAX - 3, created: 0 }), Risk::Normal);
        assert_eq!(risk("explorer.exe", ProcKey { pid: u32::MAX - 3, created: 0 }), Risk::Important);
    }

    #[test]
    fn restart_rules() {
        assert!(restart_blocker("", true, Risk::Normal).is_some());
        assert!(restart_blocker(r"C:\a.exe", false, Risk::Normal).is_some());
        assert!(restart_blocker(r"C:\Program Files\WindowsApps\x\a.exe", true, Risk::Normal).is_some());
        assert!(restart_blocker(r"C:\a.exe", true, Risk::Normal).is_none());
    }
}
