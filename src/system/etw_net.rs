//! Per-process network traffic from the kernel's network events (TCP and UDP, IPv4 and IPv6).
//!
//! Windows only lets administrators start this trace, so without elevation the column is shown as
//! unavailable. The session runs only while the process list is on screen.

use super::win::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::Etw::*;
use windows::core::{GUID, PCWSTR, PWSTR};

const PROVIDER: GUID = GUID::from_u128(0x7DD42A49_5329_4832_8DFD_43D979153A88);
const SESSION: &str = "TaskManagerX-Network";

type Totals = Mutex<HashMap<u32, (u64, u64)>>;

pub struct NetTrace {
    session: CONTROLTRACE_HANDLE,
    consumer: PROCESSTRACE_HANDLE,
    totals: Arc<Totals>,
    thread: Option<JoinHandle<()>>,
    last: Instant,
}

/// EVENT_TRACE_PROPERTIES followed by room for the session name.
fn properties() -> Vec<u64> {
    let size = size_of::<EVENT_TRACE_PROPERTIES>() + 256;
    let mut buf = vec![0u64; size.div_ceil(8)];
    let p = unsafe { &mut *(buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
    p.Wnode.BufferSize = size as u32;
    p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    p.Wnode.ClientContext = 1;
    p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    p.BufferSize = 64;
    p.MinimumBuffers = 4;
    p.MaximumBuffers = 16;
    p.FlushTimer = 1;
    p.LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
    buf
}

unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
    unsafe {
        let r = &*rec;
        if r.UserDataLength < 8 {
            return;
        }
        let sent = match r.EventHeader.EventDescriptor.Id {
            10 | 26 | 42 | 58 => true,  // TCP v4/v6, UDP v4/v6 send
            11 | 27 | 43 | 59 => false, // receive
            _ => return,
        };
        // Every one of these events starts with the owning PID and the byte count.
        let d = r.UserData as *const u32;
        let (pid, size) = (d.read_unaligned(), d.add(1).read_unaligned() as u64);
        let totals = &*(r.UserContext as *const Totals);
        if let Ok(mut t) = totals.lock() {
            let e = t.entry(pid).or_default();
            *(if sent { &mut e.1 } else { &mut e.0 }) += size;
        }
    }
}

impl NetTrace {
    pub fn start() -> ActionResult<Self> {
        let name = wide(SESSION);
        let name = PCWSTR(name.as_ptr());
        let mut session = CONTROLTRACE_HANDLE::default();
        unsafe {
            // Remove a session left behind if the app was killed.
            let mut old = properties();
            _ = ControlTraceW(CONTROLTRACE_HANDLE::default(), name, old.as_mut_ptr() as *mut _, EVENT_TRACE_CONTROL_STOP);
            let mut props = properties();
            StartTraceW(&mut session, name, props.as_mut_ptr() as *mut _).ok()?;
            let r = EnableTraceEx2(
                session,
                &PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0x30, // IPv4 and IPv6 keywords
                0,
                0,
                None,
            );
            let totals: Arc<Totals> = Default::default();
            let mut log = EVENT_TRACE_LOGFILEW {
                LoggerName: PWSTR(name.0 as *mut _),
                Context: Arc::as_ptr(&totals) as *mut _,
                ..Default::default()
            };
            log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
            log.Anonymous2.EventRecordCallback = Some(on_event);
            let consumer = OpenTraceW(&mut log);
            let mut s = Self { session, consumer, totals, thread: None, last: Instant::now() };
            r.ok()?;
            if consumer.Value == u64::MAX {
                return Err(GetLastError().into());
            }
            let (h, keep) = (consumer.Value, s.totals.clone());
            s.thread = std::thread::Builder::new()
                .name("net-trace".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    _ = ProcessTrace(&[PROCESSTRACE_HANDLE { Value: h }], None, None);
                    drop(keep);
                })
                .ok();
            Ok(s)
        }
    }

    /// Bytes per second (received, sent) by PID since the previous call.
    pub fn rates(&mut self, out: &mut HashMap<u32, (u64, u64)>) {
        out.clear();
        let secs = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = Instant::now();
        if let Ok(mut t) = self.totals.lock() {
            for (pid, (rx, tx)) in t.drain() {
                out.insert(pid, ((rx as f64 / secs) as u64, (tx as f64 / secs) as u64));
            }
        }
    }
}

impl Drop for NetTrace {
    fn drop(&mut self) {
        unsafe {
            let mut p = properties();
            _ = ControlTraceW(self.session, PCWSTR::null(), p.as_mut_ptr() as *mut _, EVENT_TRACE_CONTROL_STOP);
            if self.consumer.Value != u64::MAX {
                _ = CloseTrace(self.consumer);
            }
        }
        // Stopping the session ends ProcessTrace, and joining keeps `totals` alive for the callback.
        if let Some(t) = self.thread.take() {
            _ = t.join();
        }
    }
}
