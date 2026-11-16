//! ETW spike — step 1 of the per-app byte engine.
//!
//! A throwaway-but-honest probe: `fluxlimiter.exe --etw-spike`
//! (elevated) opens a real-time ETW session on the
//! Microsoft-Windows-Kernel-Network provider and aggregates
//! every event it emits per (PID, event id, opcode), summing
//! every numeric property via TDH schema discovery. Nothing
//! is assumed about which events carry byte counts: every
//! 5 seconds the aggregate table is dumped to
//! %APPDATA%\FluxLimiter\etw-spike.log and to the console, so
//! a download of known size in a known app identifies the
//! byte-carrying events empirically — their sums must track
//! the downloaded size before any UI is built on them.
//!
//! The final engine will live in the service; this probe runs
//! in the GUI binary only because the CI artifact already
//! ships it (no workflow change needed).
//!
//! Findings from run 1 (2026-11-16) + the provider manifest:
//! the data events are TCP 10 (sent) / 11 (received) for
//! IPv4, 26 / 27 for IPv6, UDP 42 / 43 (IPv4) and 58 / 59
//! (IPv6); each carries a `size` property with the byte
//! count. Attribution must use the PAYLOAD `PID` property,
//! not the header ProcessId: receives complete in System
//! context (header pid 4, payload PID = the real app).
//! Run 1 decoded everything correctly but contained no bulk
//! transfer (the test download never completed inside the
//! window), so run 2 adds explicit per-PID data totals.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    TdhGetEventInformation, TdhGetProperty, TdhGetPropertySize, CONTROLTRACE_HANDLE,
    EVENT_PROPERTY_INFO, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
    EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE,
    PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, PROPERTY_DATA_DESCRIPTOR,
    TRACE_EVENT_INFO, WNODE_FLAG_TRACED_GUID,
};

const SESSION_NAME: &str = "FluxLimiter ETW Spike";
/// Microsoft-Windows-Kernel-Network.
const PROVIDER: GUID = GUID::from_values(
    0x7DD42A49,
    0x5329,
    0x4832,
    [0x8D, 0xFD, 0x43, 0xD9, 0x79, 0x15, 0x3A, 0x88],
);
const EVENT_CONTROL_CODE_ENABLE_PROVIDER: u32 = 1;
const TRACE_LEVEL_VERBOSE: u8 = 5;
const ERROR_ALREADY_EXISTS: u32 = 183;

static STOP: AtomicBool = AtomicBool::new(false);
static SESSION_HANDLE: Mutex<u64> = Mutex::new(0);
static TRACE_HANDLE: Mutex<u64> = Mutex::new(0);

#[derive(Default, Clone)]
struct EventAgg {
    count: u64,
    props: HashMap<String, u128>,
}

/// (pid, event id, opcode) -> aggregate.
type AggMap = HashMap<(u32, u16, u8), EventAgg>;

/// Per-PID byte totals from the data events only:
/// pid -> (down, up), summed from the `size` property.
fn data_totals() -> &'static Mutex<HashMap<u32, (u64, u64)>> {
    static TOTALS: OnceLock<Mutex<HashMap<u32, (u64, u64)>>> = OnceLock::new();
    TOTALS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn agg() -> &'static Mutex<AggMap> {
    static AGG: OnceLock<Mutex<AggMap>> = OnceLock::new();
    AGG.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone)]
struct PropDef {
    name: String,
    wide: Vec<u16>,
    intype: u16,
}

/// (event id, opcode, version) -> property schema.
fn schemas() -> &'static Mutex<HashMap<(u16, u8, u8), Vec<PropDef>>> {
    static SCHEMAS: OnceLock<Mutex<HashMap<(u16, u8, u8), Vec<PropDef>>>> = OnceLock::new();
    SCHEMAS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn log_path() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("FluxLimiter");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("etw-spike.log")
}

fn log_line(text: &str) {
    println!("{text}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = writeln!(f, "{text}");
    }
}

fn is_elevated() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

/// TDH in-types worth summing: signed/unsigned ints and the
/// hex variants. Strings, GUIDs, pointers, times and SIDs are
/// skipped — byte counts are plain integers.
fn is_numeric_intype(t: u16) -> bool {
    matches!(t, 3..=10 | 20 | 21)
}

unsafe fn schema_for(record: *mut EVENT_RECORD) -> Option<Vec<PropDef>> {
    let descriptor = (*record).EventHeader.EventDescriptor;
    let key = (descriptor.Id, descriptor.Opcode, descriptor.Version);
    if let Some(cached) = schemas().lock().unwrap().get(&key) {
        return Some(cached.clone());
    }
    let mut size: u32 = 0;
    let _ = TdhGetEventInformation(record, None, None, &mut size);
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let rc = TdhGetEventInformation(
        record,
        None,
        Some(buf.as_mut_ptr() as *mut TRACE_EVENT_INFO),
        &mut size,
    );
    if rc != 0 {
        return None;
    }
    let info = &*(buf.as_ptr() as *const TRACE_EVENT_INFO);
    let first = &info.EventPropertyInfoArray as *const EVENT_PROPERTY_INFO;
    let mut defs = Vec::new();
    for i in 0..info.PropertyCount as usize {
        let prop = &*first.add(i);
        if prop.NameOffset == 0 {
            continue;
        }
        let name_ptr = (buf.as_ptr() as usize + prop.NameOffset as usize) as *const u16;
        let mut len = 0usize;
        while *name_ptr.add(len) != 0 {
            len += 1;
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(name_ptr, len));
        let intype = prop.Anonymous1.nonStructType.InType;
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        defs.push(PropDef { name, wide, intype });
    }
    schemas().lock().unwrap().insert(key, defs.clone());
    Some(defs)
}

unsafe fn prop_u64(record: *mut EVENT_RECORD, def: &PropDef) -> Option<u64> {
    let descriptor = PROPERTY_DATA_DESCRIPTOR {
        PropertyName: def.wide.as_ptr() as u64,
        ArrayIndex: u32::MAX,
        Reserved: 0,
    };
    let descriptors = [descriptor];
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

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let header = &(*record).EventHeader;
    let (id, opcode) = (
        header.EventDescriptor.Id,
        header.EventDescriptor.Opcode,
    );
    let defs = match schema_for(record) {
        Some(d) => d,
        None => return,
    };
    let mut sums: Vec<(String, u64)> = Vec::new();
    for def in &defs {
        if is_numeric_intype(def.intype) {
            if let Some(v) = prop_u64(record, def) {
                sums.push((def.name.clone(), v));
            }
        }
    }
    // Attribution: the payload PID property names the owning
    // process; the header ProcessId is only the completing
    // context (receives complete under pid 4 / System).
    let pid = sums
        .iter()
        .find(|(name, _)| name == "PID")
        .map(|(_, v)| *v as u32)
        .unwrap_or(header.ProcessId);
    if let Some((_, size)) = sums.iter().find(|(name, _)| name == "size") {
        let size = *size;
        let mut totals = data_totals().lock().unwrap();
        let entry = totals.entry(pid).or_insert((0, 0));
        match id {
            11 | 27 | 43 | 59 => entry.0 += size, // received
            10 | 26 | 42 | 58 => entry.1 += size, // sent
            _ => {}
        }
    }
    let mut map = agg().lock().unwrap();
    let entry = map.entry((pid, id, opcode)).or_default();
    entry.count += 1;
    for (name, value) in sums {
        *entry.props.entry(name).or_insert(0) += value as u128;
    }
}

unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> windows::Win32::Foundation::BOOL {
    STOP.store(true, Ordering::Relaxed);
    windows::Win32::Foundation::BOOL(1)
}

fn proc_name(pid: u32, cache: &mut HashMap<u32, String>) -> String {
    if let Some(name) = cache.get(&pid) {
        return name.clone();
    }
    let name = match pid {
        0 => "Idle".to_string(),
        4 => "System".to_string(),
        _ => unsafe {
            use windows::Win32::System::Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            };
            let mut resolved = format!("pid {pid}");
            if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 260];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok()
                {
                    let path = String::from_utf16_lossy(&buf[..len as usize]);
                    if let Some(file) = path.rsplit(['\\', '/']).next() {
                        resolved = file.to_string();
                    }
                }
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            resolved
        },
    };
    cache.insert(pid, name.clone());
    name
}

fn dump(elapsed: Duration, name_cache: &mut HashMap<u32, String>) {
    let snapshot = agg().lock().unwrap().clone();
    let totals = data_totals().lock().unwrap().clone();
    let mut lines = vec![format!(
        "=== t+{}s — DATA TOTALS from data events (size sums) ===",
        elapsed.as_secs()
    )];
    let (mut all_down, mut all_up) = (0u64, 0u64);
    let mut total_pids: Vec<u32> = totals.keys().copied().collect();
    total_pids.sort_unstable();
    for pid in &total_pids {
        let (down, up) = totals[pid];
        all_down += down;
        all_up += up;
        lines.push(format!(
            "  pid {pid} ({}) DOWN {down} bytes / UP {up} bytes",
            proc_name(*pid, name_cache)
        ));
    }
    lines.push(format!("  ALL PIDS: DOWN {all_down} / UP {all_up}"));
    lines.push(format!(
        "=== t+{}s — {} (pid,event) series ===",
        elapsed.as_secs(),
        snapshot.len()
    ));
    let mut pids: Vec<u32> = snapshot.keys().map(|k| k.0).collect();
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        lines.push(format!("pid {pid} ({})", proc_name(pid, name_cache)));
        let mut keys: Vec<&(u32, u16, u8)> =
            snapshot.keys().filter(|k| k.0 == pid).collect();
        keys.sort_by_key(|k| (k.1, k.2));
        for key in keys {
            let event = &snapshot[key];
            let mut props: Vec<(&String, &u128)> = event.props.iter().collect();
            props.sort_by(|a, b| b.1.cmp(a.1));
            let prop_text: Vec<String> = props
                .iter()
                .map(|(name, sum)| format!("{name}={sum}"))
                .collect();
            lines.push(format!(
                "  ev={} op={} n={} {}",
                key.1,
                key.2,
                event.count,
                prop_text.join(" ")
            ));
        }
    }
    log_line(&lines.join("\n"));
}

fn stop_session() {
    unsafe {
        let session = *SESSION_HANDLE.lock().unwrap();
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
        let trace = *TRACE_HANDLE.lock().unwrap();
        if trace != 0 {
            let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: trace });
        }
    }
}

pub fn run() -> i32 {
    log_line("=== FluxLimiter ETW spike starting ===");
    if !is_elevated() {
        log_line("NOT ELEVATED: re-run fluxlimiter.exe --etw-spike as administrator. Exiting.");
        return 2;
    }
    log_line("elevated: ok");

    let name_w: Vec<u16> = SESSION_NAME.encode_utf16().chain([0]).collect();

    unsafe {
        use windows::Win32::System::Console::SetConsoleCtrlHandler;
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);

        // Stop a leftover session from a crashed spike run.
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

        // StartTrace properties: struct + session name storage.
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
            log_line(&format!("StartTraceW failed: error {}", rc.0));
            return 3;
        }
        *SESSION_HANDLE.lock().unwrap() = session.Value;
        log_line("session started");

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
            log_line(&format!(
                "EnableTraceEx2(Kernel-Network) failed: error {}",
                rc.0
            ));
            stop_session();
            return 4;
        }
        log_line("provider Microsoft-Windows-Kernel-Network enabled");
        log_line("Now download a file of KNOWN size in a known app (e.g. Brave). Press Ctrl+C when the download finishes.");

        // Dump thread: table every 5 s; watches for Ctrl+C.
        let started = Instant::now();
        let dump_thread = std::thread::spawn(move || {
            let mut cache: HashMap<u32, String> = HashMap::new();
            loop {
                for _ in 0..50 {
                    if STOP.load(Ordering::Relaxed) {
                        stop_session();
                        dump(started.elapsed(), &mut cache);
                        log_line("=== spike stopped by user ===");
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                dump(started.elapsed(), &mut cache);
            }
        });

        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(name_w.as_ptr() as *mut u16);
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(on_event);
        let trace = OpenTraceW(&mut logfile);
        if trace.Value == 0 || trace.Value == u64::MAX {
            log_line("OpenTraceW failed");
            stop_session();
            return 5;
        }
        *TRACE_HANDLE.lock().unwrap() = trace.Value;
        let rc = ProcessTrace(&[trace], None, None);
        log_line(&format!("ProcessTrace returned {}", rc.0));
        let _ = dump_thread.join();
    }
    0
}
