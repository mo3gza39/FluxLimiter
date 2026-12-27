//! FluxLimiter as a Windows service — the NetLimiter-style
//! split: a service that runs as SYSTEM from boot and does
//! everything that needs administrator rights, and the window,
//! which then runs as a normal user (no UAC prompt at sign-in).
//!
//! The same executable plays every part:
//! * `--service` — started by the Service Control Manager.
//!   Hosts the limiting engine (limits are kept on disk and
//!   re-applied at boot, so they work before anyone signs in),
//!   an ETW session that measures each app's bytes, and the
//!   firewall rules behind Block; serves them on the engine
//!   pipe to the window.
//! * `--install-service` / `--uninstall-service` — run
//!   elevated (one UAC prompt) from Options. Install copies
//!   this exe to `%ProgramFiles%\FluxLimiter`, where only
//!   administrators can write, and registers it to start
//!   automatically.
//!
//! The service is fail-open like the engine itself: if it
//! stops, WinDivert's handles close with it and traffic flows
//! normally again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fluxlimiter::protocol::{Request, Response, ENGINE_PIPE_NAME, PROTOCOL_VERSION};
use serde_json::{json, Value};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Services::*;

use crate::engine_service;

pub const SERVICE_NAME: &str = "FluxLimiter";
const DISPLAY_NAME: &str = "FluxLimiter Service";
const DESCRIPTION: &str = "Applies FluxLimiter's speed limits and blocks, and measures each app's traffic, so the FluxLimiter window can run without administrator rights.";
const ETW_SESSION: &str = "FluxLimiter Service ETW";

/// Exit codes of the elevated install / uninstall runs.
pub const EXIT_OK: i32 = 0;
const EXIT_COPY: i32 = 2;
const EXIT_SCM: i32 = 3;
const EXIT_CREATE: i32 = 4;
const EXIT_START: i32 = 5;
const EXIT_DELETE: i32 = 6;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `%ProgramFiles%\FluxLimiter`.
pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into());
    PathBuf::from(base).join("FluxLimiter")
}

fn service_exe() -> PathBuf {
    install_dir().join("FluxLimiterService.exe")
}

/// What the window shows about the service.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SvcState {
    NotInstalled,
    Stopped,
    Starting,
    Running,
}

/// Ask the Service Control Manager (allowed for any user).
pub fn query() -> SvcState {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return SvcState::NotInstalled;
        };
        let name = wide(SERVICE_NAME);
        let state = match OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_QUERY_STATUS) {
            Ok(svc) => {
                let mut st = SERVICE_STATUS::default();
                let s = if QueryServiceStatus(svc, &mut st).is_ok() {
                    match st.dwCurrentState {
                        SERVICE_RUNNING => SvcState::Running,
                        SERVICE_START_PENDING => SvcState::Starting,
                        _ => SvcState::Stopped,
                    }
                } else {
                    SvcState::Stopped
                };
                let _ = CloseServiceHandle(svc);
                s
            }
            Err(_) => SvcState::NotInstalled,
        };
        let _ = CloseServiceHandle(scm);
        state
    }
}

/// Run this exe elevated with one argument and wait for it.
/// Returns its exit code, or an error when the prompt was
/// declined. Blocks: call it from a worker thread.
pub fn run_elevated(arg: &str) -> Result<i32, String> {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = wide(&exe.to_string_lossy());
    let params = wide(arg);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: HWND(std::ptr::null_mut()),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return Err("Administrator approval was not given.".to_string());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(code as i32)
    }
}

/// A readable line for an install / uninstall exit code.
pub fn describe_exit(code: i32) -> &'static str {
    match code {
        EXIT_OK => "Done.",
        EXIT_COPY => "Could not copy FluxLimiter to Program Files.",
        EXIT_SCM => "Windows refused access to the service manager.",
        EXIT_CREATE => "Windows could not register the service.",
        EXIT_START => "The service was registered but did not start.",
        EXIT_DELETE => "Windows could not remove the service.",
        _ => "Something went wrong.",
    }
}

/// Stop a service and wait (up to ~15 s) until it has.
unsafe fn stop_and_wait(svc: SC_HANDLE) {
    let mut st = SERVICE_STATUS::default();
    let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
    for _ in 0..60 {
        if QueryServiceStatus(svc, &mut st).is_ok() && st.dwCurrentState == SERVICE_STOPPED {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // The process may linger a moment after reporting STOPPED.
    std::thread::sleep(Duration::from_millis(500));
}

/// `--install-service` (elevated): install, or update in place.
pub fn install() -> i32 {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) else {
            return EXIT_SCM;
        };
        let name = wide(SERVICE_NAME);
        let existing = OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS).ok();
        if let Some(svc) = existing {
            stop_and_wait(svc);
        }
        // Copy this exe in (retrying while the old one lets go).
        let dir = install_dir();
        let _ = std::fs::create_dir_all(&dir);
        let mut copied = false;
        if let Ok(me) = std::env::current_exe() {
            for _ in 0..20 {
                if std::fs::copy(&me, service_exe()).is_ok() {
                    copied = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        if !copied {
            if let Some(svc) = existing {
                let _ = StartServiceW(svc, None);
                let _ = CloseServiceHandle(svc);
            }
            let _ = CloseServiceHandle(scm);
            return EXIT_COPY;
        }
        let svc = match existing {
            Some(s) => s,
            None => {
                let display = wide(DISPLAY_NAME);
                let path = wide(&format!("\"{}\" --service", service_exe().display()));
                match CreateServiceW(
                    scm,
                    PCWSTR(name.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(), // LocalSystem
                    PCWSTR::null(),
                ) {
                    Ok(s) => s,
                    Err(_) => {
                        let _ = CloseServiceHandle(scm);
                        return EXIT_CREATE;
                    }
                }
            }
        };
        let mut desc = wide(DESCRIPTION);
        let info = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(desc.as_mut_ptr()) };
        let _ = ChangeServiceConfig2W(svc, SERVICE_CONFIG_DESCRIPTION, Some(&info as *const _ as *const _));
        // Restart it if it ever crashes: 5 s, 30 s, then 60 s.
        let mut actions = [
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 30_000 },
            SC_ACTION { Type: SC_ACTION_RESTART, Delay: 60_000 },
        ];
        let failure = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 24 * 3600,
            lpRebootMsg: PWSTR::null(),
            lpCommand: PWSTR::null(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        let _ = ChangeServiceConfig2W(svc, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&failure as *const _ as *const _));
        let started = StartServiceW(svc, None).is_ok();
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        if started {
            EXIT_OK
        } else {
            EXIT_START
        }
    }
}

/// `--uninstall-service` (elevated): stop, remove, clean up.
pub fn uninstall() -> i32 {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) else {
            return EXIT_SCM;
        };
        let name = wide(SERVICE_NAME);
        let code = match OpenServiceW(scm, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(svc) => {
                stop_and_wait(svc);
                let ok = DeleteService(svc).is_ok();
                let _ = CloseServiceHandle(svc);
                if ok {
                    EXIT_OK
                } else {
                    EXIT_DELETE
                }
            }
            Err(_) => EXIT_OK,
        };
        let _ = CloseServiceHandle(scm);
        if code == EXIT_OK {
            let _ = std::fs::remove_file(service_exe());
            let _ = std::fs::remove_dir_all(install_dir());
        }
        code
    }
}

// -----------------------------------------------------------
// Running as the service
// -----------------------------------------------------------

static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicIsize = AtomicIsize::new(0);

fn report(state: SERVICE_STATUS_CURRENT_STATE, wait_hint: u32) {
    let handle = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as *mut _);
    if handle.0.is_null() {
        return;
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
}

unsafe extern "system" fn control_handler(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _ctx: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 5_000);
            STOP.store(true, Ordering::SeqCst);
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 120, // ERROR_CALL_NOT_IMPLEMENTED
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = wide(SERVICE_NAME);
    let Ok(handle) = RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(control_handler), None) else {
        return;
    };
    STATUS.store(handle.0 as isize, Ordering::SeqCst);
    report(SERVICE_START_PENDING, 10_000);
    // Keep the service's own files (driver, saved limits)
    // under Program Files, where only administrators write:
    // `rules::user_data_dir` builds on %APPDATA%.
    std::env::set_var("APPDATA", install_dir());
    let _ = crate::engine_client::ensure_driver_files();
    let host = Arc::new(Host::new());
    {
        let host = host.clone();
        std::thread::spawn(move || serve(host));
    }
    report(SERVICE_RUNNING, 0);
    let mut last_try = std::time::Instant::now();
    while !STOP.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
        // Limits that could not start (e.g. the driver was not
        // ready at boot) are tried again without waiting for a
        // window to open or for the user to edit them.
        if last_try.elapsed() >= crate::engine_client::RETRY_EVERY {
            host.engine.lock().unwrap_or_else(|e| e.into_inner()).retry_start();
            last_try = std::time::Instant::now();
        }
    }
    // Not left to `Host`'s destructor: the pipe threads hold it
    // too, and they never end.
    host.engine.lock().unwrap_or_else(|e| e.into_inner()).stop();
    host.etw.stop();
    report(SERVICE_STOPPED, 0);
}

/// `--service`: hand this process to the Service Control
/// Manager. Returns when the service has stopped.
pub fn run_dispatcher() {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}

/// Everything the pipe serves.
struct Host {
    engine: Mutex<engine_service::EngineService>,
    etw: fluxlimiter::etw::EtwEngine,
    /// When this run started (unix seconds): the window
    /// re-baselines its per-app counters when it changes.
    generation: u64,
    /// Each PID's exe path, resolved as SYSTEM.
    paths: Mutex<Paths>,
}

#[derive(Default)]
struct Paths {
    known: fluxlimiter::pid_paths::PidPaths,
    /// pid -> the totals its path was last resolved for. A PID
    /// without new bytes needs no new look: most of them belong
    /// to processes that ended long ago.
    seen: HashMap<u32, (u64, u64)>,
}

impl Host {
    fn new() -> Self {
        Self {
            engine: Mutex::new(engine_service::EngineService::new()),
            etw: fluxlimiter::etw::EtwEngine::start_named(ETW_SESSION),
            generation: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(1),
            paths: Mutex::new(Paths::default()),
        }
    }

    fn handle(&self, req: &Request, trust: ClientTrust) -> Response {
        let ok = |body: Value| Response { id: req.id, ok: true, error: None, body };
        let err = |msg: String| Response { id: req.id, ok: false, error: Some(msg), body: Value::Null };
        if req.version != PROTOCOL_VERSION {
            return err("unsupported protocol version".to_string());
        }
        if trust != ClientTrust::Trusted && req.command != "Version" {
            return err("unauthorized client: update the FluxLimiter service to match this build".to_string());
        }
        match req.command.as_str() {
            "Version" => ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
            })),
            "EtwTotals" => {
                let totals = self.etw.totals();
                let mut paths = self.paths.lock().unwrap_or_else(|e| e.into_inner());
                let rows: Vec<Value> = totals
                    .iter()
                    .map(|(&pid, &(down, up))| {
                        let path = if pid <= 4 {
                            String::new()
                        } else if paths.seen.insert(pid, (down, up)) == Some((down, up)) {
                            paths.known.path(pid)
                        } else {
                            paths.known.resolve(
                                pid,
                                fluxlimiter::win_tables::pid_creation(pid),
                                || fluxlimiter::win_tables::pid_path(pid),
                                || self.etw.image(pid),
                            )
                        };
                        json!([pid, down, up, path])
                    })
                    .collect();
                ok(json!({
                    "running": self.etw.is_running(),
                    "generation": self.generation,
                    "totals": rows,
                }))
            }
            "SetBlocked" => {
                let exe = req.body.get("exe").and_then(Value::as_str).unwrap_or("");
                let blocked = req.body.get("blocked").and_then(Value::as_bool).unwrap_or(false);
                if exe.is_empty() {
                    return err("no executable given".to_string());
                }
                // Never block Windows, Microsoft Defender or FluxLimiter.
                let roots = fluxlimiter::guard::ProtectedRoots::from_env(&install_dir().to_string_lossy());
                if blocked && roots.contains(exe) {
                    return err("refused: Windows, Microsoft Defender and FluxLimiter cannot be blocked".to_string());
                }
                match fluxlimiter::firewall::set_blocked(exe, blocked) {
                    Ok(path) => ok(json!({ "exe": path })),
                    Err(e) => err(e),
                }
            }
            _ => self.engine.lock().unwrap_or_else(|e| e.into_inner()).handle(req),
        }
    }
}

/// Trust level assigned to a connecting pipe client.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientTrust {
    /// Exact SHA-256 match with `FluxLimiterService.exe`, or an
    /// elevated (administrator) FluxLimiter process.
    Trusted,
    /// Filename looks like FluxLimiter, but hash does not match
    /// (e.g. a newly updated GUI before the user updates the
    /// service). Allowed to query `Version` only.
    VersionOnly,
    /// Rejected immediately.
    Denied,
}

/// Stream-hash a file on disk with SHA-256.
fn file_sha256(path: &std::path::Path) -> Option<[u8; 32]> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().into())
}

/// SHA-256 of the installed `FluxLimiterService.exe`, computed once.
fn own_service_hash() -> Option<[u8; 32]> {
    static HASH: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
    *HASH.get_or_init(|| file_sha256(&service_exe()))
}

/// Whether `pid` is running with an elevated (administrator) token.
fn pid_is_elevated(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut tok = HANDLE::default();
        let opened = OpenProcessToken(proc_h, TOKEN_QUERY, &mut tok).is_ok();
        let _ = CloseHandle(proc_h);
        if !opened {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && elev.TokenIsElevated != 0
    }
}

/// Serve the engine pipe: one thread per connected window
/// (the limit link and the traffic reader each hold one).
fn serve(host: Arc<Host>) {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    // No network access; full control for SYSTEM and
    // administrators; read/write only for users signed in at
    // the machine (IU: the window runs unprivileged). Services,
    // batch jobs and remote logons get nothing.
    let sddl = wide("D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGW;;;IU)");
    let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
    let sd_ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
    }
    .is_ok();
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let sa_ptr: Option<*const SECURITY_ATTRIBUTES> = if sd_ok { Some(&sa) } else { None };
    let name = wide(ENGINE_PIPE_NAME);
    let mut first = true;
    loop {
        let mode = if first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
        let pipe: HANDLE = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                sa_ptr,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        first = false;
        if let Err(e) = unsafe { ConnectNamedPipe(pipe, None) } {
            // 535 = ERROR_PIPE_CONNECTED: a client got in first.
            if (e.code().0 as u32 & 0xFFFF) != 535 {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
                continue;
            }
        }
        let trust = classify_pipe_client(pipe);
        if trust == ClientTrust::Denied {
            unsafe {
                let _ = windows::Win32::System::Pipes::DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
            continue;
        }
        let host = host.clone();
        let raw = pipe.0 as isize;
        std::thread::spawn(move || {
            let pipe = HANDLE(raw as *mut _);
            serve_client(&host, pipe, trust);
            unsafe {
                let _ = windows::Win32::System::Pipes::DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
        });
    }
}

/// Verify the process on the other end of the pipe:
/// 1. Fast filename pre-filter (`guard::pipe_client_allowed`).
/// 2. Full access only if the client binary's SHA-256 matches the
///    installed `FluxLimiterService.exe` (which sits under
///    `%ProgramFiles%\FluxLimiter`, admin-writable only) or the
///    caller is already elevated.
/// 3. Otherwise allow `Version` only so a newly updated portable
///    GUI can still detect a version mismatch and prompt to update
///    the service, while untrusted local binaries cannot mutate
///    firewall rules or limits.
fn classify_pipe_client(pipe: windows::Win32::Foundation::HANDLE) -> ClientTrust {
    let mut pid = 0u32;
    if unsafe { windows::Win32::System::Pipes::GetNamedPipeClientProcessId(pipe, &mut pid) }.is_err() {
        return ClientTrust::Denied;
    }
    let client_path = fluxlimiter::win_tables::pid_path(pid);
    if !fluxlimiter::guard::pipe_client_allowed(&client_path) {
        return ClientTrust::Denied;
    }
    if let (Some(own_hash), Some(client_hash)) =
        (own_service_hash(), file_sha256(std::path::Path::new(&client_path)))
    {
        if own_hash == client_hash {
            return ClientTrust::Trusted;
        }
    }
    if pid_is_elevated(pid) {
        return ClientTrust::Trusted;
    }
    ClientTrust::VersionOnly
}

fn serve_client(host: &Host, pipe: windows::Win32::Foundation::HANDLE, trust: ClientTrust) {
    use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile};
    let read_exact = |buf: &mut [u8]| -> bool {
        let mut off = 0;
        while off < buf.len() {
            let mut read = 0u32;
            let ok = unsafe { ReadFile(pipe, Some(&mut buf[off..]), Some(&mut read), None) };
            if ok.is_err() || read == 0 {
                return false;
            }
            off += read as usize;
        }
        true
    };
    loop {
        let mut len_buf = [0u8; 4];
        if !read_exact(&mut len_buf) {
            return;
        }
        let len = i32::from_le_bytes(len_buf);
        if len < 0 || len as usize > fluxlimiter::protocol::MAX_FRAME_BYTES {
            return;
        }
        let mut payload = vec![0u8; len as usize];
        if !read_exact(&mut payload) {
            return;
        }
        let Some(req) = fluxlimiter::protocol::decode_request(&payload) else {
            return;
        };
        let resp = host.handle(&req, trust);
        let frame = fluxlimiter::protocol::encode_frame(&serde_json::to_string(&resp).unwrap_or_default());
        let mut written = 0u32;
        let ok = unsafe { WriteFile(pipe, Some(&frame), Some(&mut written), None) };
        if ok.is_err() || written as usize != frame.len() {
            return;
        }
        unsafe {
            let _ = FlushFileBuffers(pipe);
        }
    }
}
