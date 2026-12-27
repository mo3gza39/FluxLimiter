//! The window's link to the FluxLimiter service (Windows).
//!
//! When the service is installed it runs as SYSTEM from boot
//! and owns everything that needs administrator rights: the
//! limiting engine, the ETW session that measures each app's
//! bytes, and the firewall rules behind Block. The window then
//! runs as a normal user and asks the service over the engine
//! pipe (`protocol::ENGINE_PIPE_NAME`).
//!
//! * [`call`] — one request on a fresh connection (used for
//!   occasional commands such as `SetBlocked` or `Version`).
//! * [`RemoteEtw`] — a background reader that fetches the
//!   service's per-PID byte totals about once a second, in the
//!   same shape `etw::EtwEngine::totals` gives locally.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::protocol::{
    decode_response, encode_frame, Request, Response, ENGINE_PIPE_NAME, MAX_FRAME_BYTES,
    PROTOCOL_VERSION,
};

fn open() -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(ENGINE_PIPE_NAME)
        .ok()
}

fn round_trip(file: &mut std::fs::File, id: u64, command: &str, body: Value) -> Option<Response> {
    let req = Request {
        version: PROTOCOL_VERSION,
        id,
        command: command.to_string(),
        body,
    };
    let frame = encode_frame(&serde_json::to_string(&req).ok()?);
    file.write_all(&frame).ok()?;
    let mut len_buf = [0u8; 4];
    file.read_exact(&mut len_buf).ok()?;
    let len = i32::from_le_bytes(len_buf);
    if len < 0 || len as usize > MAX_FRAME_BYTES {
        return None;
    }
    let mut payload = vec![0u8; len as usize];
    file.read_exact(&mut payload).ok()?;
    let resp = decode_response(&payload)?;
    if !resp.ok {
        if let Some(err) = resp.error.as_deref() {
            crate::error_log::record("pipe", &format!("{command}: {err}"));
        }
    }
    Some(resp)
}

/// Whether the service's pipe answers right now.
pub fn available() -> bool {
    call("Version", json!({})).is_some()
}

/// One request on its own connection. `None` when the service
/// is not running (or the pipe broke mid-call).
pub fn call(command: &str, body: Value) -> Option<Response> {
    let mut file = open()?;
    round_trip(&mut file, 1, command, body)
}

/// What the window knows about the service's ETW session.
#[derive(Default)]
struct RemoteState {
    /// The pipe answered on the last attempt.
    connected: bool,
    /// The service's ETW session is running.
    running: bool,
    /// The service's start stamp: it changes when the service
    /// restarts, and with it every PID total starts over.
    generation: u64,
    totals: HashMap<u32, (u64, u64)>,
    /// pid -> exe path, as the service (SYSTEM) resolved it:
    /// covers processes a normal user cannot open.
    paths: HashMap<u32, String>,
}

/// Per-PID byte totals measured by the service.
pub struct RemoteEtw {
    state: Arc<Mutex<RemoteState>>,
}

impl RemoteEtw {
    /// Start the reader thread. Returns at once.
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(RemoteState::default()));
        let worker = state.clone();
        std::thread::spawn(move || reader(worker));
        Self { state }
    }

    /// Connected and the service is measuring.
    pub fn is_running(&self) -> bool {
        self.state.lock().map(|s| s.connected && s.running).unwrap_or(false)
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().map(|s| s.generation).unwrap_or(0)
    }

    /// Cumulative per-PID (down, up) byte totals since the
    /// service started.
    pub fn totals(&self) -> HashMap<u32, (u64, u64)> {
        self.state.lock().map(|s| s.totals.clone()).unwrap_or_default()
    }

    /// The exe path the service resolved for a PID, if any.
    pub fn path(&self, pid: u32) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.paths.get(&pid).cloned())
    }
}

fn reader(state: Arc<Mutex<RemoteState>>) {
    loop {
        let Some(mut file) = open() else {
            if let Ok(mut s) = state.lock() {
                s.connected = false;
            }
            std::thread::sleep(Duration::from_secs(3));
            continue;
        };
        let mut id = 1u64;
        loop {
            let Some(resp) = round_trip(&mut file, id, "EtwTotals", json!({})) else {
                break;
            };
            id += 1;
            if let Ok(mut s) = state.lock() {
                s.connected = resp.ok;
                s.running = resp.body.get("running").and_then(Value::as_bool).unwrap_or(false);
                s.generation = resp.body.get("generation").and_then(Value::as_u64).unwrap_or(0);
                let mut totals = HashMap::new();
                let mut paths = HashMap::new();
                if let Some(list) = resp.body.get("totals").and_then(Value::as_array) {
                    for row in list {
                        let n = |i: usize| row.get(i).and_then(Value::as_u64).unwrap_or(0);
                        let pid = n(0) as u32;
                        totals.insert(pid, (n(1), n(2)));
                        if let Some(p) = row.get(3).and_then(Value::as_str).filter(|p| !p.is_empty()) {
                            paths.insert(pid, p.to_string());
                        }
                    }
                }
                s.totals = totals;
                s.paths = paths;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        if let Ok(mut s) = state.lock() {
            s.connected = false;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
