//! Engine command dispatch — the service half that owns the
//! `flux-engine` limiter.
//!
//! Commands (on `protocol::ENGINE_PIPE_NAME`):
//! * `ping` — liveness + whether enforcement is live.
//! * `SetLimit {exe, down_kbps, up_kbps}` — set/replace one
//!   exe's limits; `null` on a side means unlimited there, but
//!   at least one side must carry a value (use ClearLimit to
//!   remove a limit entirely).
//! * `ClearLimit {exe}` — remove one exe's limits.
//! * `ListLimits` — every limit the engine currently holds.
//! * `Status` — engine state plus, per limited exe, the live
//!   shaped rates (KB/s, measured between Status calls), the
//!   queued packet count and the cumulative drop count.
//!
//! Limits persist to `engine-limits.json` in the app's config
//! directory (`rules::user_data_dir`) on every change and are
//! re-applied when the service starts, so enforcement resumes
//! without the GUI. While no limit exists the engine holds no
//! WinDivert handles and shapes nothing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use fluxlimiter::protocol::{Request, Response, PROTOCOL_VERSION};
use fluxlimiter::rules::user_data_dir;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[cfg(windows)]
use flux_engine::Engine;

#[derive(Serialize, Deserialize, Clone)]
struct PersistedLimit {
    exe: String,
    down_kbps: Option<u32>,
    up_kbps: Option<u32>,
}

pub struct EngineService {
    #[cfg(windows)]
    engine: Engine,
    store_path: PathBuf,
    last_counts: HashMap<String, (u64, u64)>,
    last_at: Instant,
}

impl EngineService {
    pub fn new() -> Self {
        let store_path = user_data_dir().join("engine-limits.json");
        #[cfg(windows)]
        let engine = {
            let engine = Engine::new();
            if let Ok(text) = std::fs::read_to_string(&store_path) {
                if let Ok(list) = serde_json::from_str::<Vec<PersistedLimit>>(&text) {
                    for l in list {
                        // A failed start (e.g. not elevated) is
                        // kept in the engine's last_error and
                        // reported by Status/ping; the limits
                        // themselves stay recorded.
                        let _ = engine.set_limit(&l.exe, l.down_kbps, l.up_kbps);
                    }
                }
            }
            engine
        };
        Self {
            #[cfg(windows)]
            engine,
            store_path,
            last_counts: HashMap::new(),
            last_at: Instant::now(),
        }
    }

    /// Start the engine again if it holds limits but could not
    /// start; see `Engine::retry_start`. Called on a timer by
    /// the installed service (the stand-alone host has none).
    #[cfg(windows)]
    #[allow(dead_code)]
    pub fn retry_start(&self) {
        self.engine.retry_start();
    }

    /// Stop the engine synchronously on service shutdown so
    /// queued packets flush and WinDivert handles close cleanly.
    #[cfg(windows)]
    #[allow(dead_code)]
    pub fn stop(&self) {
        self.engine.stop();
    }

    #[cfg(windows)]
    fn persist(&self) {
        let list: Vec<PersistedLimit> = self
            .engine
            .limits()
            .into_iter()
            .map(|(exe, l)| PersistedLimit {
                exe,
                down_kbps: l.down_kbps,
                up_kbps: l.up_kbps,
            })
            .collect();
        let Ok(text) = serde_json::to_string_pretty(&list) else {
            return;
        };
        // Atomic replace, the same pattern the app settings use.
        if let Some(parent) = self.store_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = self.store_path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.store_path);
        }
    }

    pub fn handle(&mut self, req: &Request) -> Response {
        let err = |msg: &str| Response {
            id: req.id,
            ok: false,
            error: Some(msg.to_string()),
            body: Value::Null,
        };
        if req.version != PROTOCOL_VERSION {
            return err("unsupported protocol version");
        }
        #[cfg(not(windows))]
        {
            let _ = &self.store_path;
            return err("the limiting engine requires Windows (WinDivert)");
        }
        #[cfg(windows)]
        match req.command.as_str() {
            "ping" => Response {
                id: req.id,
                ok: true,
                error: None,
                body: json!({
                    "service": "fluxlimiter-engine",
                    "version": PROTOCOL_VERSION,
                    "enforcement": if self.engine.limits().is_empty() { "off" } else { "windivert" },
                    "running": self.engine.is_running(),
                    "error": self.engine.last_error(),
                }),
            },
            "SetLimit" => {
                let exe = req.body.get("exe").and_then(Value::as_str).unwrap_or("");
                if exe.trim().is_empty() {
                    return err("SetLimit needs a non-empty exe");
                }
                let (down, up) = match (parse_limit(&req.body, "down_kbps"), parse_limit(&req.body, "up_kbps")) {
                    (Ok(d), Ok(u)) => (d, u),
                    _ => return err("down_kbps/up_kbps must be null or a positive integer"),
                };
                if down.is_none() && up.is_none() {
                    return err("SetLimit needs at least one of down_kbps/up_kbps; use ClearLimit to remove a limit");
                }
                let result = self.engine.set_limit(exe, down, up);
                // The engine records the limit even when starting
                // WinDivert failed (not elevated, driver missing),
                // so persist either way: a restart must not lose it.
                self.persist();
                match result {
                    Ok(()) => Response {
                        id: req.id,
                        ok: true,
                        error: None,
                        body: json!({ "exe": exe.trim().to_lowercase(), "down_kbps": down, "up_kbps": up }),
                    },
                    Err(e) => err(&e),
                }
            }
            "ClearLimit" => {
                let exe = req.body.get("exe").and_then(Value::as_str).unwrap_or("");
                if exe.trim().is_empty() {
                    return err("ClearLimit needs a non-empty exe");
                }
                let existed = self
                    .engine
                    .limits()
                    .iter()
                    .any(|(e, _)| *e == exe.trim().to_lowercase());
                self.engine.clear_limit(exe);
                self.persist();
                Response {
                    id: req.id,
                    ok: true,
                    error: None,
                    body: json!({ "cleared": existed }),
                }
            }
            "ListLimits" => {
                let limits: Vec<Value> = self
                    .engine
                    .limits()
                    .into_iter()
                    .map(|(exe, l)| {
                        json!({ "exe": exe, "down_kbps": l.down_kbps, "up_kbps": l.up_kbps })
                    })
                    .collect();
                Response {
                    id: req.id,
                    ok: true,
                    error: None,
                    body: json!({ "limits": limits }),
                }
            }
            "Status" => {
                let elapsed = self.last_at.elapsed().as_secs_f64().max(0.001);
                let limits: HashMap<String, (Option<u32>, Option<u32>)> = self
                    .engine
                    .limits()
                    .into_iter()
                    .map(|(exe, l)| (exe, (l.down_kbps, l.up_kbps)))
                    .collect();
                let mut apps = Vec::new();
                let mut current: HashMap<String, (u64, u64)> = HashMap::new();
                for stat in self.engine.snapshot() {
                    let (pd, pu) = self
                        .last_counts
                        .get(&stat.exe)
                        .copied()
                        .unwrap_or((stat.down_bytes, stat.up_bytes));
                    current.insert(stat.exe.clone(), (stat.down_bytes, stat.up_bytes));
                    let (dl, ul) = limits.get(&stat.exe).copied().unwrap_or((None, None));
                    apps.push(json!({
                        "exe": stat.exe,
                        "down_kbps": dl,
                        "up_kbps": ul,
                        "down_rate_kbps": stat.down_bytes.saturating_sub(pd) as f64 / elapsed / 1024.0,
                        "up_rate_kbps": stat.up_bytes.saturating_sub(pu) as f64 / elapsed / 1024.0,
                        "queued": stat.queued,
                        "dropped": stat.dropped,
                    }));
                }
                self.last_counts = current;
                self.last_at = Instant::now();
                Response {
                    id: req.id,
                    ok: true,
                    error: None,
                    body: json!({
                        "running": self.engine.is_running(),
                        "error": self.engine.last_error(),
                        "apps": apps,
                    }),
                }
            }
            other => err(&format!("unknown command: {other}")),
        }
    }
}

/// One limit field: missing or `null` -> `None`; a positive
/// integer -> `Some`; anything else is an error.
#[cfg(windows)]
fn parse_limit(body: &Value, key: &str) -> Result<Option<u32>, ()> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 && n <= u32::MAX as u64 => Ok(Some(n as u32)),
            _ => Err(()),
        },
    }
}
