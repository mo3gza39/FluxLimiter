//! Per-app byte engine (ETW) — steps 2+3 of the per-app
//! usage feature, built on the recipe the `--etw-spike` probe
//! validated on 2026-11-16 (a 10 MiB curl download measured
//! at +0.18% over the exact file size).
//!
//! A real-time session on Microsoft-Windows-Kernel-Network
//! consumes only the data events — TCP 10 (sent) / 11
//! (received) for IPv4, 26 / 27 for IPv6, UDP 42 / 43 (IPv4)
//! and 58 / 59 (IPv6) — and sums each event's `size`
//! property under the payload `PID` property (the header
//! ProcessId is only the completing context; receives
//! complete under pid 4). Only the two needed properties are
//! read, by name through TDH.
//!
//! The session needs elevation. Without it the engine
//! reports itself unavailable and the rest of the app runs
//! exactly as before; the engine's long-term home is the
//! service (step 5), which runs as SYSTEM.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    TdhGetProperty, TdhGetPropertySize, CONTROLTRACE_HANDLE, EVENT_RECORD,
    EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, PROPERTY_DATA_DESCRIPTOR, WNODE_FLAG_TRACED_GUID,
};

const SESSION_NAME: &str = "FluxLimiter ETW";
/// Microsoft-Windows-Kernel-Network.
const PROVIDER: GUID = GUID::from_values(
    0x7DD42A49,
    0x5329,
    0x4832,
    [0x8D, 0xFD, 0x43, 0xD9, 0x79, 0x15, 0x3A, 0x88],
);
/// Microsoft-Windows-Kernel-Process: each process's start event
/// names its executable, so one that exits before anyone asks
/// about its PID can still be credited with its bytes.
const PROCESS_PROVIDER: GUID = GUID::from_values(
    0x22FB2CD6,
    0x0E7A,
    0x422B,
    [0xA0, 0xC7, 0x2F, 0xAD, 0x1F, 0xD0, 0xE7, 0x16],
);
const PROCESS_KEYWORD: u64 = 0x10;
const PROCESS_START: u16 = 1;
const TRACE_LEVEL_INFORMATION: u8 = 4;
/// Start records kept before those of processes that never used
/// the network are dropped.
const MAX_IMAGES: usize = 2048;
const EVENT_CONTROL_CODE_ENABLE_PROVIDER: u32 = 1;
const TRACE_LEVEL_VERBOSE: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EtwStatus {
    Starting,
    Running,
    /// The session could not be started (the value is the
    /// Win32 error, e.g. 5 = access denied when unelevated).
    Failed(u32),
}

struct State {
    /// pid -> (down bytes, up bytes), cumulative since start.
    totals: Mutex<HashMap<u32, (u64, u64)>>,
    /// pid -> device path of the exe it started from.
    images: Mutex<HashMap<u32, String>>,
    status: Mutex<EtwStatus>,
    session: Mutex<u64>,
    trace: Mutex<u64>,
    /// Bytes of IPv4 loopback traffic that were seen and
    /// deliberately NOT counted (diagnostics).
    loopback_skipped: AtomicU64,
}

pub struct EtwEngine {
    state: Arc<State>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Read one integer property by name through TDH. The data
/// events' `PID` and `size` are both plain integers.
unsafe fn read_prop(record: *mut EVENT_RECORD, name: &[u16]) -> Option<u64> {
    let descriptors = [PROPERTY_DATA_DESCRIPTOR {
        PropertyName: name.as_ptr() as u64,
        ArrayIndex: u32::MAX,
        Reserved: 0,
    }];
    let mut size: u32 = 0;
    if TdhGetPropertySize(record, None, &descriptors, &mut size) != 0 || size == 0 || size > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    if TdhGetProperty(record, None, &descriptors, &mut buf) != 0 {
        return None;
    }
    let mut value: u64 = 0;
    for (i, b) in buf.iter().take(size as usize).enumerate() {
        value |= (*b as u64) << (8 * i);
    }
    Some(value)
}

/// Read one text property by name through TDH.
unsafe fn read_text(record: *mut EVENT_RECORD, name: &[u16]) -> Option<String> {
    let descriptors = [PROPERTY_DATA_DESCRIPTOR {
        PropertyName: name.as_ptr() as u64,
        ArrayIndex: u32::MAX,
        Reserved: 0,
    }];
    let mut size: u32 = 0;
    if TdhGetPropertySize(record, None, &descriptors, &mut size) != 0 || !(2..=0x1_0000).contains(&size) {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if TdhGetProperty(record, None, &descriptors, &mut buf) != 0 {
        return None;
    }
    let units: Vec<u16> = buf
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|&c| c != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

unsafe fn on_process_start(state: &State, record: *mut EVENT_RECORD) {
    let Some(pid) = read_prop(record, &wide("ProcessID")).map(|v| v as u32) else {
        return;
    };
    let Some(image) = read_text(record, &wide("ImageName")).filter(|i| !i.is_empty()) else {
        return;
    };
    let mut images = state.images.lock().unwrap();
    if images.len() >= MAX_IMAGES {
        let totals = state.totals.lock().unwrap();
        images.retain(|pid, _| totals.contains_key(pid));
    }
    images.insert(pid, image);
}

/// Each drive letter with its device name.
fn drive_devices() -> Vec<(String, String)> {
    use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
    (b'A'..=b'Z')
        .filter_map(|letter| {
            let drive = format!("{}:", letter as char);
            let mut buf = [0u16; 512];
            let name = wide(&drive);
            let n = unsafe { QueryDosDeviceW(PCWSTR(name.as_ptr()), Some(&mut buf)) };
            if n == 0 {
                return None;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some((drive, String::from_utf16_lossy(&buf[..len])))
        })
        .collect()
}

/// True when a raw IPv4 address property (as `read_prop`
/// returns it: the four stored bytes read little-endian, so
/// the FIRST octet is the low byte) is in 127.0.0.0/8.
fn is_loopback_v4(raw: u64) -> bool {
    raw <= u32::MAX as u64 && (raw & 0xFF) == 127
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let id = (*record).EventHeader.EventDescriptor.Id;
    // Event ids are per provider.
    if (*record).EventHeader.ProviderId == PROCESS_PROVIDER {
        let context = (*record).UserContext;
        if id == PROCESS_START && !context.is_null() {
            on_process_start(&*(context as *const State), record);
        }
        return;
    }
    let down = matches!(id, 11 | 27 | 43 | 59);
    if !down && !matches!(id, 10 | 26 | 42 | 58) {
        return;
    }
    let context = (*record).UserContext;
    if context.is_null() {
        return;
    }
    let state = &*(context as *const State);
    // Static wide names, built once.
    use std::sync::OnceLock;
    static NAMES: OnceLock<(Vec<u16>, Vec<u16>)> = OnceLock::new();
    let (pid_name, size_name) = NAMES.get_or_init(|| (wide("PID"), wide("size")));
    let pid = read_prop(record, pid_name)
        .map(|v| v as u32)
        .unwrap_or((*record).EventHeader.ProcessId);
    let size = match read_prop(record, size_name) {
        Some(v) => v,
        None => return,
    };
    // Loopback (127.x <-> 127.x) never touches the network
    // card, so it must not count toward usage: the adapter
    // totals exclude it and the per-app sum would otherwise
    // exceed the daily total. IPv4 only - IPv6 addresses are
    // 16 bytes, which `read_prop` does not read (those events
    // stay counted, never guessed at).
    static ADDRS: OnceLock<(Vec<u16>, Vec<u16>)> = OnceLock::new();
    let (saddr_name, daddr_name) = ADDRS.get_or_init(|| (wide("saddr"), wide("daddr")));
    if matches!(id, 10 | 11 | 42 | 43) {
        if let (Some(sa), Some(da)) = (read_prop(record, saddr_name), read_prop(record, daddr_name)) {
            if is_loopback_v4(sa) && is_loopback_v4(da) {
                state.loopback_skipped.fetch_add(size, Ordering::Relaxed);
                return;
            }
        }
    }
    let mut totals = state.totals.lock().unwrap();
    let entry = totals.entry(pid).or_insert((0, 0));
    if down {
        entry.0 += size;
    } else {
        entry.1 += size;
    }
}

fn stop_handles(state: &State) {
    unsafe {
        let session = std::mem::take(&mut *state.session.lock().unwrap());
        if session != 0 {
            let mut buf = vec![0u8; std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + 512];
            let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            (*props).Wnode.BufferSize = buf.len() as u32;
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE { Value: session },
                PCWSTR::null(),
                props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }
        let trace = std::mem::take(&mut *state.trace.lock().unwrap());
        if trace != 0 {
            let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: trace });
        }
    }
}

impl EtwEngine {
    /// Start the engine on its own thread. Returns at once;
    /// poll `status()` / `is_running()` for the outcome.
    pub fn start() -> Self {
        Self::start_named(SESSION_NAME)
    }

    /// The same, under another session name (the service uses
    /// its own, so the window's session never stops it).
    pub fn start_named(name: &'static str) -> Self {
        let state = Arc::new(State {
            totals: Mutex::new(HashMap::new()),
            images: Mutex::new(HashMap::new()),
            status: Mutex::new(EtwStatus::Starting),
            session: Mutex::new(0),
            trace: Mutex::new(0),
            loopback_skipped: AtomicU64::new(0),
        });
        let thread_state = state.clone();
        std::thread::spawn(move || run_session(thread_state, name));
        Self { state }
    }

    pub fn status(&self) -> EtwStatus {
        *self.state.status.lock().unwrap()
    }

    pub fn is_running(&self) -> bool {
        self.status() == EtwStatus::Running
    }

    /// Cumulative per-PID (down, up) byte totals.
    pub fn totals(&self) -> HashMap<u32, (u64, u64)> {
        self.state.totals.lock().unwrap().clone()
    }

    /// The exe a process started from, for processes started
    /// while the engine runs. Works after they exit.
    pub fn image(&self, pid: u32) -> Option<String> {
        let nt = self.state.images.lock().unwrap().get(&pid).cloned()?;
        crate::pid_paths::dos_path(&nt, &drive_devices())
    }

    /// Bytes of IPv4 loopback traffic skipped since start.
    pub fn loopback_skipped(&self) -> u64 {
        self.state.loopback_skipped.load(Ordering::Relaxed)
    }
}

impl EtwEngine {
    /// End the session. Windows keeps it running otherwise, even
    /// after this process is gone. Stopping twice is harmless.
    pub fn stop(&self) {
        stop_handles(&self.state);
    }
}

impl Drop for EtwEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_session(state: Arc<State>, name: &str) {
    let name_w = wide(name);
    unsafe {
        // Stop a leftover session from a crashed run.
        {
            let mut buf = vec![0u8; std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + 512];
            let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            (*props).Wnode.BufferSize = buf.len() as u32;
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE::default(),
                PCWSTR(name_w.as_ptr()),
                props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }

        let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
        let total = props_size + name_w.len() * 2 + 512;
        let mut buf = vec![0u8; total];
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        (*props).Wnode.BufferSize = total as u32;
        (*props).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*props).Wnode.ClientContext = 1;
        (*props).BufferSize = 64;
        (*props).MinimumBuffers = 8;
        (*props).MaximumBuffers = 32;
        (*props).FlushTimer = 1;
        (*props).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*props).LoggerNameOffset = props_size as u32;
        std::ptr::copy_nonoverlapping(
            name_w.as_ptr(),
            buf.as_mut_ptr().add(props_size) as *mut u16,
            name_w.len(),
        );

        let mut session = CONTROLTRACE_HANDLE::default();
        let rc = StartTraceW(&mut session, PCWSTR(name_w.as_ptr()), props);
        if rc != WIN32_ERROR(0) {
            *state.status.lock().unwrap() = EtwStatus::Failed(rc.0);
            return;
        }
        *state.session.lock().unwrap() = session.Value;

        // Best effort: without it only short-lived programs lose
        // their name.
        let _ = EnableTraceEx2(
            session,
            &PROCESS_PROVIDER,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION,
            PROCESS_KEYWORD,
            0,
            0,
            None,
        );
        let rc = EnableTraceEx2(
            session,
            &PROVIDER,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_VERBOSE,
            0,
            0,
            0,
            None,
        );
        if rc != WIN32_ERROR(0) {
            *state.status.lock().unwrap() = EtwStatus::Failed(rc.0);
            stop_handles(&state);
            return;
        }

        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(name_w.as_ptr() as *mut u16);
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(on_event);
        logfile.Context = Arc::as_ptr(&state) as *mut std::ffi::c_void;
        let trace = OpenTraceW(&mut logfile);
        if trace.Value == 0 || trace.Value == u64::MAX {
            *state.status.lock().unwrap() = EtwStatus::Failed(u32::MAX);
            stop_handles(&state);
            return;
        }
        *state.trace.lock().unwrap() = trace.Value;
        *state.status.lock().unwrap() = EtwStatus::Running;
        let _ = ProcessTrace(&[trace], None, None);
        // ProcessTrace returned: the session was stopped
        // (engine dropped or a newer instance took over).
        let mut status = state.status.lock().unwrap();
        if *status == EtwStatus::Running {
            *status = EtwStatus::Failed(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_loopback_v4;

    #[test]
    fn loopback_v4_detection() {
        // 127.0.0.1 stored as bytes [127,0,0,1] read little-endian.
        assert!(is_loopback_v4(u32::from_le_bytes([127, 0, 0, 1]) as u64));
        assert!(is_loopback_v4(u32::from_le_bytes([127, 1, 2, 3]) as u64));
        assert!(!is_loopback_v4(u32::from_le_bytes([192, 168, 1, 5]) as u64));
        assert!(!is_loopback_v4(u32::from_le_bytes([10, 0, 0, 127]) as u64));
        assert!(!is_loopback_v4(0x1_0000_007F));
    }
}
