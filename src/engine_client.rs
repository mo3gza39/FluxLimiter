//! The GUI's link to the limiting engine in
//! `fluxlimiter-service`.
//!
//! A single worker thread owns the engine-pipe connection.
//! The UI thread hands it the full desired limit map (built
//! from the active profile's rules) whenever that map changes;
//! the worker diffs it against what it last sent and issues
//! SetLimit/ClearLimit calls, and polls Status once a second
//! into the shared [`EngineView`] the UI paints from.
//!
//! Everything here is best-effort by design: when the service
//! is not running the worker simply keeps retrying every few
//! seconds, the view reports `connected: false`, and the GUI
//! keeps monitoring — limits stay "saved, not enforced",
//! exactly as the UI labels them. Nothing in this module can
//! block traffic; only the service's engine shapes, and only
//! while limits exist there.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fluxlimiter::protocol::{
    decode_response, encode_frame, Request, Response, ENGINE_PIPE_NAME, PROTOCOL_VERSION,
};
use serde_json::{json, Value};

/// exe path (lowercase) -> (download KB/s, upload KB/s);
/// `None` on a side means unlimited there.
pub type DesiredLimits = BTreeMap<String, (Option<u32>, Option<u32>)>;

/// One app's live engine state, as reported by Status.
#[derive(Debug, Clone, Default)]
pub struct LiveLimit {
    pub down_kbps: Option<u32>,
    pub up_kbps: Option<u32>,
    /// Live shaped rates (KB/s) over the last poll interval.
    pub down_rate_kbps: f64,
    pub up_rate_kbps: f64,
    pub queued: u64,
    pub dropped: u64,
}

/// What the UI knows about the engine right now.
#[derive(Debug, Clone, Default)]
pub struct EngineView {
    /// The pipe connection to the service is up.
    pub connected: bool,
    /// The engine holds WinDivert handles (at least one limit
    /// is being enforced).
    pub running: bool,
    /// The service's last engine error, if any (e.g. the
    /// service itself is not elevated).
    pub error: Option<String>,
    /// Per-app live state for every exe the engine holds a
    /// limit for, keyed by lowercase exe path.
    pub apps: HashMap<String, LiveLimit>,
}

/// Spawn the worker thread. Returns the channel the UI pushes
/// desired-limit maps into, and the shared view it reads.
pub fn spawn() -> (Sender<DesiredLimits>, Arc<Mutex<EngineView>>) {
    let (tx, rx) = std::sync::mpsc::channel::<DesiredLimits>();
    let view = Arc::new(Mutex::new(EngineView::default()));
    let worker_view = view.clone();
    std::thread::spawn(move || worker(rx, worker_view));
    (tx, view)
}

fn worker(rx: Receiver<DesiredLimits>, view: Arc<Mutex<EngineView>>) {
    let mut desired: DesiredLimits = BTreeMap::new();
    loop {
        // (Re)connect. While disconnected, keep collecting
        // the newest desired map so the first thing sent after
        // a reconnect is current.
        let mut file = loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(map) => desired = map,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(ENGINE_PIPE_NAME)
            {
                Ok(f) => break f,
                Err(_) => {
                    if let Ok(mut v) = view.lock() {
                        v.connected = false;
                        v.running = false;
                        v.apps.clear();
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        };
        if let Ok(mut v) = view.lock() {
            v.connected = true;
        }
        let mut client = Client { file: &mut file, next_id: 1 };
        let mut sent: DesiredLimits = BTreeMap::new();
        // Connected session: push diffs, poll Status on the
        // same ~1 s cadence the channel wait provides.
        'session: loop {
            if !sync_limits(&mut client, &desired, &mut sent) {
                break 'session;
            }
            match client.call("Status", json!({})) {
                Some(resp) if resp.ok => update_view(&view, &resp.body),
                Some(_) => {}
                None => break 'session,
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(map) => desired = map,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        if let Ok(mut v) = view.lock() {
            v.connected = false;
            v.running = false;
            v.apps.clear();
        }
    }
}

/// Diff the desired map against what the service was last
/// told and send the changes. Returns false when the pipe
/// broke (the caller reconnects and resends from scratch).
fn sync_limits(
    client: &mut Client,
    desired: &DesiredLimits,
    sent: &mut DesiredLimits,
) -> bool {
    for (exe, limits) in desired {
        if sent.get(exe) != Some(limits) {
            let body = json!({
                "exe": exe,
                "down_kbps": limits.0,
                "up_kbps": limits.1,
            });
            match client.call("SetLimit", body) {
                Some(resp) if resp.ok => {
                    sent.insert(exe.clone(), *limits);
                }
                Some(_) => {
                    // Refused (e.g. the service is not
                    // elevated): leave it unsent so a later
                    // sync retries, but do not spin on it.
                    sent.insert(exe.clone(), *limits);
                }
                None => return false,
            }
        }
    }
    let removed: Vec<String> = sent
        .keys()
        .filter(|exe| !desired.contains_key(*exe))
        .cloned()
        .collect();
    for exe in removed {
        match client.call("ClearLimit", json!({ "exe": exe })) {
            Some(_) => {
                sent.remove(&exe);
            }
            None => return false,
        }
    }
    true
}

fn update_view(view: &Arc<Mutex<EngineView>>, body: &Value) {
    let mut apps = HashMap::new();
    if let Some(list) = body.get("apps").and_then(Value::as_array) {
        for a in list {
            let Some(exe) = a.get("exe").and_then(Value::as_str) else {
                continue;
            };
            let lim = |k: &str| a.get(k).and_then(Value::as_u64).map(|n| n as u32);
            apps.insert(
                exe.to_string(),
                LiveLimit {
                    down_kbps: lim("down_kbps"),
                    up_kbps: lim("up_kbps"),
                    down_rate_kbps: a
                        .get("down_rate_kbps")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    up_rate_kbps: a
                        .get("up_rate_kbps")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    queued: a.get("queued").and_then(Value::as_u64).unwrap_or(0),
                    dropped: a.get("dropped").and_then(Value::as_u64).unwrap_or(0),
                },
            );
        }
    }
    if let Ok(mut v) = view.lock() {
        v.running = body
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        v.error = body
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string);
        v.apps = apps;
    }
}

/// One request/response round trip over the pipe, using the
/// protocol's length-prefixed JSON frames.
struct Client<'a> {
    file: &'a mut std::fs::File,
    next_id: u64,
}

impl Client<'_> {
    fn call(&mut self, command: &str, body: Value) -> Option<Response> {
        let req = Request {
            version: PROTOCOL_VERSION,
            id: self.next_id,
            command: command.to_string(),
            body,
        };
        self.next_id += 1;
        let frame = encode_frame(&serde_json::to_string(&req).ok()?);
        self.file.write_all(&frame).ok()?;
        let mut len_buf = [0u8; 4];
        self.file.read_exact(&mut len_buf).ok()?;
        let len = i32::from_le_bytes(len_buf);
        if len < 0 || len as usize > fluxlimiter::protocol::MAX_FRAME_BYTES {
            return None;
        }
        let mut payload = vec![0u8; len as usize];
        self.file.read_exact(&mut payload).ok()?;
        decode_response(&payload)
    }
}
