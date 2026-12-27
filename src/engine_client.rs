//! The GUI's link to the limiting engine.
//!
//! Two hosts can own the engine: this process itself (the
//! single-file design — the GUI extracts the WinDivert files
//! it carries and enforces in-process when it runs elevated),
//! or `fluxlimiter-service` over the engine pipe. A single
//! worker thread drives whichever host is active. The UI
//! thread hands it the full desired limit map (built from the
//! active profile's rules) whenever that map changes; the
//! worker diffs it against what it last applied and publishes
//! live state into the shared [`EngineView`] the UI paints
//! from, polling about once a second either way.
//!
//! Everything here is best-effort by design: when neither
//! host can enforce (the app is not elevated and no service
//! is running) the worker keeps retrying, the view reports
//! `connected: false` with the reason in `error`, and the GUI
//! keeps monitoring — limits stay "saved, not enforced",
//! exactly as the UI labels them. Nothing in this module can
//! block traffic on its own; only a running engine shapes,
//! and only while limits exist there.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fluxlimiter::protocol::{
    decode_response, encode_frame, Request, Response, ENGINE_PIPE_NAME, PROTOCOL_VERSION,
};
use serde_json::{json, Value};

/// How often an engine that holds limits but failed to start is
/// tried again (by the service, and by the built-in engine).
pub(crate) const RETRY_EVERY: Duration = Duration::from_secs(30);

/// exe path (lowercase) -> (download KB/s, upload KB/s);
/// `None` on a side means unlimited there.
pub type DesiredLimits = BTreeMap<String, (Option<u32>, Option<u32>)>;

/// One app's live engine state, as reported by Status.
#[derive(Debug, Clone, Default)]
pub struct LiveLimit {
    pub down_kbps: Option<u32>,
    pub up_kbps: Option<u32>,
    /// Live shaped rates (KB/s) over the last poll interval.
    /// Part of the engine's Status reply; no view shows them now.
    #[allow(dead_code)]
    pub down_rate_kbps: f64,
    #[allow(dead_code)]
    pub up_rate_kbps: f64,
    pub queued: u64,
    pub dropped: u64,
}

/// What the UI knows about the engine right now.
#[derive(Debug, Clone, Default)]
pub struct EngineView {
    /// An engine host is reachable (the built-in engine is
    /// running, or the pipe connection to the service is up).
    pub connected: bool,
    /// The enforcing engine lives in this process rather than
    /// in the service.
    pub local: bool,
    /// The engine holds WinDivert handles (at least one limit
    /// is being enforced).
    pub running: bool,
    /// The last engine error, if any (e.g. the app or the
    /// service is not elevated).
    pub error: Option<String>,
    /// Per-app live state for every exe the engine holds a
    /// limit for, keyed by lowercase exe path.
    pub apps: HashMap<String, LiveLimit>,
}

impl EngineView {
    /// Whether `exe` (lowercase path) is really being limited
    /// now. The engine lists every limit it has been given, even
    /// when it could not start, so being listed is not enough.
    pub fn enforces(&self, exe: &str) -> bool {
        self.connected && self.running && self.apps.contains_key(exe)
    }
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
    // The desired map a built-in-engine start last failed for,
    // and when: a failed start is retried when the map changes
    // or after RETRY_EVERY, so a non-elevated app does not spin
    // on WinDivertOpen.
    let mut local_failed: Option<(DesiredLimits, Instant)> = None;
    'worker: loop {
        // (Re)connect. While disconnected, keep collecting
        // the newest desired map so the first thing sent after
        // a reconnect is current.
        let mut file = loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(map) => desired = map,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
            // The service first: when it is installed it owns
            // the engine (one engine per machine), and the
            // window needs no administrator rights.
            if let Ok(f) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(ENGINE_PIPE_NAME)
            {
                break f;
            }
            // No service: with limits to enforce, try the
            // built-in engine (works when this app is
            // elevated). It runs until the service appears.
            let wait = matches!(&local_failed, Some((map, at)) if *map == desired && at.elapsed() < RETRY_EVERY);
            if !desired.is_empty() && !wait {
                match start_local_engine(&desired) {
                    Ok(engine) => {
                        let Some(map) = run_local_session(engine, desired, &rx, &view) else {
                            return;
                        };
                        desired = map;
                        local_failed = None;
                        continue 'worker;
                    }
                    Err(e) => {
                        fluxlimiter::error_log::record("engine", &e);
                        local_failed = Some((desired.clone(), Instant::now()));
                        if let Ok(mut v) = view.lock() {
                            v.error = Some(e);
                        }
                    }
                }
            }
            if let Ok(mut v) = view.lock() {
                v.connected = false;
                v.local = false;
                v.running = false;
                v.apps.clear();
            }
            std::thread::sleep(Duration::from_secs(2));
        };
        if let Ok(mut v) = view.lock() {
            v.connected = true;
            v.local = false;
        }
        let mut client = Client { file: &mut file, next_id: 1 };
        // Start from what the service already holds (it keeps
        // limits across restarts), so limits this window no
        // longer wants are cleared, not left behind.
        let mut sent: DesiredLimits = BTreeMap::new();
        if let Some(resp) = client.call("ListLimits", json!({})) {
            if resp.ok {
                let list = resp.body.get("limits").and_then(Value::as_array).cloned().unwrap_or_default();
                for l in list {
                    if let Some(exe) = l.get("exe").and_then(Value::as_str) {
                        let lim = |k: &str| l.get(k).and_then(Value::as_u64).map(|n| n as u32);
                        sent.insert(exe.to_string(), (lim("down_kbps"), lim("up_kbps")));
                    }
                }
            }
        }
        // Connected session: push diffs, poll Status on the
        // same ~1 s cadence the channel wait provides.
        'session: loop {
            if !sync_limits(&mut client, &desired, &mut sent) {
                fluxlimiter::error_log::record("pipe", "lost connection to the FluxLimiter service pipe");
                break 'session;
            }
            match client.call("Status", json!({})) {
                Some(resp) if resp.ok => {
                    if let Some(err) = resp.body.get("error").and_then(Value::as_str) {
                        fluxlimiter::error_log::record("engine", err);
                    }
                    update_view(&view, &resp.body);
                }
                Some(resp) => {
                    if let Some(err) = resp.error.as_deref() {
                        fluxlimiter::error_log::record("pipe", err);
                    }
                }
                None => {
                    fluxlimiter::error_log::record("pipe", "lost connection to the FluxLimiter service pipe");
                    break 'session;
                }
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
                Some(resp) => {
                    if let Some(err) = resp.error.as_deref() {
                        fluxlimiter::error_log::record("engine", err);
                    }
                    // The engine could not start. The service has
                    // recorded the limit and retries the start on
                    // its own timer, so do not send it again every
                    // second; until then Status says `running:
                    // false` and the UI shows it as saved only.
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

/// Extract the WinDivert files the executable carries
/// (base85 in `assets/`, decoded with the same helper as the
/// icon) into the app's data folder and point the engine's
/// loader at them. Files are rewritten only when their
/// contents differ, so a running driver is never disturbed
/// by a redundant write.
pub(crate) fn ensure_driver_files() -> Result<(), String> {
    let dir = fluxlimiter::rules::user_data_dir().join("windivert");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create the driver folder: {e}"))?;
    write_if_changed(
        &dir.join("WinDivert.dll"),
        include_bytes!("../assets/WinDivert.dll"),
    )?;
    write_if_changed(
        &dir.join("WinDivert64.sys"),
        include_bytes!("../assets/WinDivert64.sys"),
    )?;
    let license = dir.join("WinDivert-LICENSE.txt");
    if !license.exists() {
        let _ = std::fs::write(&license, include_str!("../assets/windivert-license.txt"));
    }
    flux_engine::set_driver_dir(dir);
    Ok(())
}

fn write_if_changed(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    match std::fs::read(path) {
        Ok(cur) if cur == bytes => Ok(()),
        _ => std::fs::write(path, bytes)
            .map_err(|e| format!("cannot write {}: {e}", path.display())),
    }
}

/// Start the built-in engine and apply the desired limits.
/// Fails when the engine cannot start (not elevated, the
/// driver refused to load): the limits stay recorded inside
/// the engine, but with no handles open nothing is enforced,
/// and the caller falls back to the service pipe.
fn start_local_engine(desired: &DesiredLimits) -> Result<flux_engine::Engine, String> {
    ensure_driver_files()?;
    let engine = flux_engine::Engine::new();
    let mut last_err: Option<String> = None;
    for (exe, limits) in desired {
        if let Err(e) = engine.set_limit(exe, limits.0, limits.1) {
            last_err = Some(e);
        }
    }
    if engine.is_running() {
        Ok(engine)
    } else {
        Err(last_err.unwrap_or_else(|| "the built-in engine did not start".to_string()))
    }
}

/// The local session: own the in-process engine until the
/// service answers (it was installed or started while this window
/// ran). The engine then stops and the newest desired map is
/// returned for the service: it knew nothing of these limits, so
/// they used to end when the window closed. `None` when the UI is
/// gone. Applies desired-map diffs and
/// publishes the same view shape the pipe path builds from
/// Status — rates diffed between snapshots, exactly like the
/// service computes them.
fn run_local_session(
    engine: flux_engine::Engine,
    mut desired: DesiredLimits,
    rx: &Receiver<DesiredLimits>,
    view: &Arc<Mutex<EngineView>>,
) -> Option<DesiredLimits> {
    let mut applied: DesiredLimits = BTreeMap::new();
    for (exe, limits) in &desired {
        applied.insert(exe.clone(), *limits);
    }
    let mut last_counts: HashMap<String, (u64, u64)> = HashMap::new();
    let mut last_at = Instant::now();
    let mut last_try = Instant::now();
    loop {
        // Cheap while there is no service: the pipe is missing.
        if fluxlimiter::svc_link::available() {
            return Some(desired);
        }
        // A limit set below can fail to start the engine (it
        // stops when the last limit goes): the engine keeps the
        // limit, and this starts it again.
        if last_try.elapsed() >= RETRY_EVERY {
            engine.retry_start();
            last_try = Instant::now();
        }
        for (exe, limits) in &desired {
            if applied.get(exe) != Some(limits) {
                let _ = engine.set_limit(exe, limits.0, limits.1);
                applied.insert(exe.clone(), *limits);
            }
        }
        let removed: Vec<String> = applied
            .keys()
            .filter(|exe| !desired.contains_key(*exe))
            .cloned()
            .collect();
        for exe in removed {
            engine.clear_limit(&exe);
            applied.remove(&exe);
        }
        let now = Instant::now();
        let dt = now.duration_since(last_at).as_secs_f64().max(0.001);
        last_at = now;
        let limits_now = engine.limits();
        let mut apps = HashMap::new();
        for st in engine.snapshot() {
            let (pd, pu) = last_counts.get(&st.exe).copied().unwrap_or((0, 0));
            last_counts.insert(st.exe.clone(), (st.down_bytes, st.up_bytes));
            let lim = limits_now
                .iter()
                .find(|(e, _)| e == &st.exe)
                .map(|(_, l)| *l);
            apps.insert(
                st.exe.clone(),
                LiveLimit {
                    down_kbps: lim.and_then(|l| l.down_kbps),
                    up_kbps: lim.and_then(|l| l.up_kbps),
                    down_rate_kbps: (st.down_bytes.saturating_sub(pd)) as f64 / dt / 1024.0,
                    up_rate_kbps: (st.up_bytes.saturating_sub(pu)) as f64 / dt / 1024.0,
                    queued: st.queued,
                    dropped: st.dropped,
                },
            );
        }
        if let Ok(mut v) = view.lock() {
            v.connected = true;
            v.local = true;
            v.running = engine.is_running();
            v.error = engine.last_error();
            v.apps = apps;
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(map) => desired = map,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_limit_is_enforced_only_while_the_engine_runs() {
        let mut v = EngineView { connected: true, running: true, ..Default::default() };
        v.apps.insert("c:\\a.exe".to_string(), LiveLimit::default());
        assert!(v.enforces("c:\\a.exe"));
        assert!(!v.enforces("c:\\b.exe"));
        v.running = false;
        assert!(!v.enforces("c:\\a.exe"));
        v.running = true;
        v.connected = false;
        assert!(!v.enforces("c:\\a.exe"));
    }
}
