//! Windows services through the Service Control Manager.

use super::win::*;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Services::*;
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Running,
    Paused,
    Pending,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Start {
    Automatic,
    AutomaticDelayed,
    Manual,
    Disabled,
    Unknown,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Pending => "Changing",
            Self::Stopped => "Stopped",
        }
    }
}

impl Start {
    pub const SETTABLE: [Start; 4] = [Self::Automatic, Self::AutomaticDelayed, Self::Manual, Self::Disabled];
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::AutomaticDelayed => "Automatic (delayed)",
            Self::Manual => "Manual",
            Self::Disabled => "Disabled",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub description: String,
    pub state: State,
    pub start: Start,
    pub pid: u32,
    pub search: String,
}

/// Stopping or disabling these can lock you out, cut security, or stop Windows from starting.
const CRITICAL: &[&str] = &[
    "rpcss", "dcomlaunch", "rpceptmapper", "lsm", "samss", "eventlog", "plugplay", "power", "winmgmt", "bfe", "mpssvc",
    "windefend", "schedule", "profsvc", "usermanager", "cryptsvc", "gpsvc", "coremessagingregistrar",
    "brokerinfrastructure", "systemeventsbroker", "staterepository", "dhcp", "dnscache", "nsi", "netlogon",
    "trustedinstaller", "keyiso", "vaultsvc", "wscsvc", "securityhealthservice", "sgrmbroker", "appinfo", "audiosrv",
    "audioendpointbuilder", "nvdisplay.containerlocalsystem", "wlansvc", "lanmanworkstation",
];

pub fn is_critical(name: &str) -> bool {
    CRITICAL.contains(&name.to_lowercase().as_str())
}

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe { _ = CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> ActionResult<Sc> {
    Ok(Sc(unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access)? }))
}

fn open(m: &Sc, name: &str, access: u32) -> ActionResult<Sc> {
    let n = wide(name);
    Ok(Sc(unsafe { OpenServiceW(m.0, PCWSTR(n.as_ptr()), access)? }))
}

fn state(s: SERVICE_STATUS_CURRENT_STATE) -> State {
    match s {
        SERVICE_RUNNING => State::Running,
        SERVICE_STOPPED => State::Stopped,
        SERVICE_PAUSED => State::Paused,
        _ => State::Pending,
    }
}

fn enumerate(m: &Sc, mut f: impl FnMut(&ENUM_SERVICE_STATUS_PROCESSW)) -> ActionResult {
    let mut buf = vec![0u64; 32 * 1024];
    let mut resume = 0u32;
    loop {
        let (mut need, mut n) = (0, 0);
        let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8) };
        let r = unsafe {
            EnumServicesStatusExW(
                m.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut need,
                &mut n,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        if let Err(e) = &r
            && e.code() != ERROR_MORE_DATA.to_hresult()
        {
            return Err(e.clone().into());
        }
        let items = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, n as usize) };
        items.iter().for_each(&mut f);
        if r.is_ok() {
            return Ok(());
        }
    }
}

fn config(s: &Sc) -> (Start, String) {
    let mut buf = vec![0u64; 1024];
    let mut n = 0;
    let cap = (buf.len() * 8) as u32;
    let mut start = Start::Unknown;
    unsafe {
        let q = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
        if QueryServiceConfigW(s.0, Some(q), cap, &mut n).is_ok() {
            start = match (*q).dwStartType {
                SERVICE_AUTO_START => Start::Automatic,
                SERVICE_DEMAND_START => Start::Manual,
                SERVICE_DISABLED => Start::Disabled,
                _ => Start::Unknown,
            };
        }
        let mut query2 = |level, out: &mut Vec<u64>| {
            let b = std::slice::from_raw_parts_mut(out.as_mut_ptr() as *mut u8, out.len() * 8);
            QueryServiceConfig2W(s.0, level, Some(b), &mut n).is_ok()
        };
        if start == Start::Automatic && query2(SERVICE_CONFIG_DELAYED_AUTO_START_INFO, &mut buf) {
            let d = &*(buf.as_ptr() as *const SERVICE_DELAYED_AUTO_START_INFO);
            if d.fDelayedAutostart.as_bool() {
                start = Start::AutomaticDelayed;
            }
        }
        let mut desc = String::new();
        if query2(SERVICE_CONFIG_DESCRIPTION, &mut buf) {
            desc = from_pwstr((*(buf.as_ptr() as *const SERVICE_DESCRIPTIONW)).lpDescription);
        }
        (start, desc)
    }
}

pub fn list() -> ActionResult<Vec<Service>> {
    let m = manager(SC_MANAGER_ENUMERATE_SERVICE | SC_MANAGER_CONNECT)?;
    let mut out = Vec::with_capacity(400);
    enumerate(&m, |e| unsafe {
        out.push(Service {
            name: from_pwstr(e.lpServiceName),
            display: from_pwstr(e.lpDisplayName),
            description: String::new(),
            state: state(e.ServiceStatusProcess.dwCurrentState),
            start: Start::Unknown,
            pid: e.ServiceStatusProcess.dwProcessId,
            search: String::new(),
        })
    })?;
    for s in &mut out {
        if let Ok(h) = open(&m, &s.name, SERVICE_QUERY_CONFIG) {
            (s.start, s.description) = config(&h);
        }
        s.search = format!("{}\n{}\n{}", s.name, s.display, s.description).to_lowercase();
    }
    out.sort_by_cached_key(|s| s.display.to_lowercase());
    Ok(out)
}

fn status(s: &Sc) -> ActionResult<SERVICE_STATUS_PROCESS> {
    let mut p = SERVICE_STATUS_PROCESS::default();
    let b = unsafe { std::slice::from_raw_parts_mut(&mut p as *mut _ as *mut u8, size_of_val(&p)) };
    let mut n = 0;
    unsafe { QueryServiceStatusEx(s.0, SC_STATUS_PROCESS_INFO, Some(b), &mut n)? };
    Ok(p)
}

fn wait_for(s: &Sc, want: SERVICE_STATUS_CURRENT_STATE, verb: &str) -> ActionResult {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let st = status(s)?;
        if st.dwCurrentState == want {
            return Ok(());
        }
        if want == SERVICE_RUNNING && st.dwCurrentState == SERVICE_STOPPED {
            return Err(ActionError::Failed(format!("The service stopped by itself (exit code {}).", st.dwWin32ExitCode)));
        }
        if Instant::now() > end {
            return Err(ActionError::Failed(format!("The service did not {verb} within 30 seconds.")));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn friendly(e: windows::core::Error) -> ActionError {
    let is = |w: WIN32_ERROR| e.code() == w.to_hresult();
    if is(ERROR_DEPENDENT_SERVICES_RUNNING) {
        ActionError::Failed("Other running services depend on it. Stop those first.".into())
    } else if is(ERROR_SERVICE_DISABLED) {
        ActionError::Failed("It is disabled. Change its startup type first.".into())
    } else if is(ERROR_SERVICE_ALREADY_RUNNING) {
        ActionError::Failed("It is already running.".into())
    } else if is(ERROR_SERVICE_NOT_ACTIVE) {
        ActionError::Failed("It is not running.".into())
    } else if is(ERROR_INVALID_SERVICE_CONTROL) || is(ERROR_SERVICE_CANNOT_ACCEPT_CTRL) {
        ActionError::Failed("This service does not accept that request.".into())
    } else {
        e.into()
    }
}

pub fn start(name: &str) -> ActionResult {
    let s = open(&manager(SC_MANAGER_CONNECT)?, name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    unsafe { StartServiceW(s.0, None).map_err(friendly)? };
    wait_for(&s, SERVICE_RUNNING, "start")
}

pub fn stop(name: &str) -> ActionResult {
    let s = open(&manager(SC_MANAGER_CONNECT)?, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut st = SERVICE_STATUS::default();
    unsafe { ControlService(s.0, SERVICE_CONTROL_STOP, &mut st).map_err(friendly)? };
    wait_for(&s, SERVICE_STOPPED, "stop")
}

pub fn restart(name: &str) -> ActionResult {
    // Ask for every right up front so a service is never stopped without being able to start it again.
    drop(open(&manager(SC_MANAGER_CONNECT)?, name, SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS)?);
    stop(name)?;
    start(name)
}

pub fn set_start(name: &str, kind: Start) -> ActionResult {
    let ty = match kind {
        Start::Automatic | Start::AutomaticDelayed => SERVICE_AUTO_START,
        Start::Manual => SERVICE_DEMAND_START,
        Start::Disabled => SERVICE_DISABLED,
        Start::Unknown => return Err(ActionError::Failed("Unsupported startup type.".into())),
    };
    let s = open(&manager(SC_MANAGER_CONNECT)?, name, SERVICE_CHANGE_CONFIG)?;
    let null = PCWSTR::null();
    unsafe {
        ChangeServiceConfigW(
            s.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            ty,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            null,
            null,
            None,
            null,
            null,
            null,
            null,
        )?;
        if ty == SERVICE_AUTO_START {
            let d = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: (kind == Start::AutomaticDelayed).into() };
            ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&d as *const _ as *const _))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_services_with_details() {
        let v = list().unwrap();
        let rpc = v.iter().find(|s| s.name.eq_ignore_ascii_case("RpcSs")).unwrap();
        assert_eq!(rpc.state, State::Running);
        assert_eq!(rpc.start, Start::Automatic);
        assert!(!rpc.description.is_empty() && rpc.pid != 0);
        assert!(is_critical(&rpc.name));
    }

    #[test]
    fn missing_service_is_not_found() {
        assert_eq!(start("tmx-no-such-service"), Err(ActionError::NotFound));
    }

    #[test]
    fn denied_is_reported_as_denied() {
        // Harmless either way: this rewrites the value the service already has, and only if elevated.
        if !is_elevated() {
            assert_eq!(set_start("RpcSs", Start::Automatic), Err(ActionError::AccessDenied));
        }
    }
}
