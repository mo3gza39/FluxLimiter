//! Network monitor.
//!
//! * Total speeds: OS interface counters (sysinfo's Networks, which on
//!   Windows reads the IP Helper statistics). Rates are computed on the
//!   monitor's own 1-second tick - a lesson carried from the previous
//!   project, where rates measured inside the 5 s grid reload jumped.
//! * Active applications: processes owning TCP/UDP connections. On
//!   Windows this comes from GetExtendedTcpTable / GetExtendedUdpTable
//!   (see `win_tables`, phase 1b); elsewhere the list is honestly empty
//!   rather than filled with invented rows.
//! * Per-app byte accounting comes from the ETW engine
//!   (`crate::etw`), whose method the `--etw-spike` probe
//!   validated against a known-size transfer on 2026-11-16.
//!   The engine needs elevation; without it `etw_active` is
//!   false and the byte fields stay zero (shown as dashes),
//!   never invented numbers.

use std::collections::{HashMap, HashSet};
use std::time::Instant;
use sysinfo::Networks;

#[derive(Debug, Clone, Default)]
pub struct AppTraffic {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
    pub connections: u32,
    /// Cumulative bytes since the ETW engine started.
    pub down_bytes: u64,
    pub up_bytes: u64,
    /// Live per-app rates (bytes/second), from the delta of
    /// the cumulative totals between polls.
    pub down_rate: f64,
    pub up_rate: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub down_bps: f64,
    pub up_bps: f64,
    pub down_delta: u64,
    pub up_delta: u64,
    pub apps: Vec<AppTraffic>,
    /// True while the ETW engine is running; when false the
    /// per-app byte fields carry no data.
    pub etw_active: bool,
    /// The Windows error code when the ETW engine failed to
    /// start (5 = access denied, i.e. the app itself is not
    /// running as administrator), so the UI can say exactly
    /// what is wrong instead of guessing.
    pub etw_error: Option<u32>,
    /// This poll's measured per-app deltas: (exe path key —
    /// lowercased path, or "System" — down bytes, up bytes).
    /// The GUI folds these into the persistent per-app daily
    /// store (step 4); on an app's first sight the delta is
    /// its whole total since the engine started, which is
    /// exactly the traffic it made today in this session.
    pub app_deltas: Vec<(String, u64, u64)>,
}

pub struct NetworkMonitor {
    networks: Networks,
    /// Today's per-app totals as loaded from the persistent
    /// store at startup (keyed like `prev_path_totals`, the
    /// System row under ""). Displayed totals are seed +
    /// this session's engine totals; the store itself keeps
    /// accumulating only the session's deltas, so nothing is
    /// ever counted twice.
    seed: HashMap<String, (u64, u64)>,
    last_recv: u64,
    last_sent: u64,
    last_time: Instant,
    pub down_history: Vec<f64>,
    pub up_history: Vec<f64>,
    #[cfg(windows)]
    etw: Option<crate::etw::EtwEngine>,
    /// pid -> exe path cache for ETW attribution.
    pid_paths: HashMap<u32, String>,
    /// lowercased exe path -> cumulative (down, up) at the
    /// previous poll, for per-app rate computation.
    prev_path_totals: HashMap<String, (u64, u64)>,
    /// Every application seen this session, in first-seen
    /// order. An app that used the network stays listed after
    /// it disconnects or exits (connections and rates fall to
    /// zero, its totals remain) instead of vanishing from the
    /// table — the user's explicit request.
    seen_apps: Vec<AppTraffic>,
    seen_index: HashMap<String, usize>,
}

impl Default for NetworkMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkMonitor {
    /// Load today's stored per-app usage (from
    /// `StatsStore::today_apps`) at startup. Two things are
    /// seeded from it:
    /// * the display baseline, so a running app's totals
    ///   show the whole day (seed + this session), and
    /// * the session list itself, so an app that was used
    ///   today but has not run since the restart still has
    ///   its row — stored totals, zero connections — instead
    ///   of vanishing from the table.
    /// The store's "System" key maps to this monitor's
    /// empty-path key, like the engine's own attribution;
    /// the seeded System row keys exactly like the live one
    /// ("name:system"), so the two merge into one row.
    pub fn set_seed(&mut self, seed: Vec<(String, String, u64, u64)>) {
        for (key, name, down, up) in seed {
            let is_system = key == "System";
            let path = if is_system {
                String::new()
            } else {
                key.to_ascii_lowercase()
            };
            self.seed.insert(path.clone(), (down, up));
            let name = if name.is_empty() {
                path.rsplit('\\').next().unwrap_or(&path).to_string()
            } else {
                name
            };
            let row = AppTraffic {
                pid: 0,
                name,
                exe_path: path,
                connections: 0,
                down_bytes: down,
                up_bytes: up,
                down_rate: 0.0,
                up_rate: 0.0,
            };
            let row_key = if row.exe_path.is_empty() {
                format!("name:{}", row.name.to_ascii_lowercase())
            } else {
                row.exe_path.to_ascii_lowercase()
            };
            if !self.seen_index.contains_key(&row_key) {
                self.seen_index.insert(row_key, self.seen_apps.len());
                self.seen_apps.push(row);
            }
        }
    }

    pub fn new() -> Self {
        let networks = Networks::new_with_refreshed_list();
        let (r, s) = totals(&networks);
        Self {
            networks,
            seed: HashMap::new(),
            last_recv: r,
            last_sent: s,
            last_time: Instant::now(),
            down_history: Vec::new(),
            up_history: Vec::new(),
            #[cfg(windows)]
            etw: Some(crate::etw::EtwEngine::start()),
            pid_paths: HashMap::new(),
            prev_path_totals: HashMap::new(),
            seen_apps: Vec::new(),
            seen_index: HashMap::new(),
        }
    }

    pub fn poll(&mut self) -> Snapshot {
        self.networks.refresh();
        let (recv, sent) = totals(&self.networks);
        let dt = self.last_time.elapsed().as_secs_f64().max(0.001);
        let d_recv = recv.saturating_sub(self.last_recv);
        let d_sent = sent.saturating_sub(self.last_sent);
        self.last_recv = recv;
        self.last_sent = sent;
        self.last_time = Instant::now();

        let mut snap = Snapshot {
            down_bps: d_recv as f64 / dt,
            up_bps: d_sent as f64 / dt,
            down_delta: d_recv,
            up_delta: d_sent,
            apps: active_apps(),
            etw_active: false,
            etw_error: None,
            app_deltas: Vec::new(),
        };
        #[cfg(windows)]
        self.attach_bytes(&mut snap, dt);
        self.merge_seen(&mut snap);
        self.down_history.push(snap.down_bps);
        self.up_history.push(snap.up_bps);
        if self.down_history.len() > 60 {
            self.down_history.remove(0);
            self.up_history.remove(0);
        }
        snap
    }

    /// Fold the ETW engine's per-PID totals into the
    /// snapshot's per-app rows, aggregated by exe path (the
    /// product rule: one entry per exe, shared by its PIDs),
    /// and derive live per-app rates from the delta since
    /// the previous poll.
    #[cfg(windows)]
    fn attach_bytes(&mut self, snap: &mut Snapshot, dt: f64) {
        let etw = match &self.etw {
            Some(e) => e,
            None => return,
        };
        snap.etw_active = etw.is_running();
        if let crate::etw::EtwStatus::Failed(code) = etw.status() {
            snap.etw_error = Some(code);
        }
        if !snap.etw_active {
            return;
        }
        // Aggregate per exe path (lowercased key). PIDs 0/4
        // and unresolvable PIDs land on the empty path, which
        // is the System row's key.
        let mut per_path: HashMap<String, (u64, u64)> = HashMap::new();
        for (pid, (down, up)) in etw.totals() {
            let path = if pid <= 4 {
                String::new()
            } else if let Some(p) = self.pid_paths.get(&pid) {
                p.clone()
            } else {
                let p = crate::win_tables::pid_path(pid);
                self.pid_paths.insert(pid, p.clone());
                p
            };
            let entry = per_path.entry(path.to_ascii_lowercase()).or_insert((0, 0));
            entry.0 += down;
            entry.1 += up;
        }
        for app in &mut snap.apps {
            let key = app.exe_path.to_ascii_lowercase();
            // Displayed totals are the whole day's: the
            // stored seed plus this session's engine total
            // (or the seed alone for an app that has a stored
            // total but no traffic yet this session).
            let (sd, su) = self.seed.get(&key).copied().unwrap_or((0, 0));
            if let Some(&(down, up)) = per_path.get(&key) {
                app.down_bytes = sd + down;
                app.up_bytes = su + up;
                if let Some(&(prev_down, prev_up)) = self.prev_path_totals.get(&key) {
                    app.down_rate = (down.saturating_sub(prev_down) as f64 / dt).max(0.0);
                    app.up_rate = (up.saturating_sub(prev_up) as f64 / dt).max(0.0);
                }
            } else if sd > 0 || su > 0 {
                app.down_bytes = sd;
                app.up_bytes = su;
            }
        }
        // The deltas this poll adds, for the persistent
        // per-app store. A path with no previous total is
        // counted from zero, so its first delta carries
        // everything the engine has seen from it; a total
        // that went DOWN (engine restarted) saturates to 0
        // and counting resumes from the new baseline.
        snap.app_deltas = per_path
            .iter()
            .filter_map(|(path, &(down, up))| {
                let (pd, pu) = self
                    .prev_path_totals
                    .get(path)
                    .copied()
                    .unwrap_or((0, 0));
                let (dd, du) = (down.saturating_sub(pd), up.saturating_sub(pu));
                if dd == 0 && du == 0 {
                    None
                } else {
                    let key = if path.is_empty() {
                        "System".to_string()
                    } else {
                        path.clone()
                    };
                    Some((key, dd, du))
                }
            })
            .collect();
        self.prev_path_totals = per_path;
    }

    /// Fold this poll's applications into the session list:
    /// update the ones still present, remember the new ones,
    /// and idle the ones that disappeared (connections and
    /// rates to zero, totals kept). The snapshot then carries
    /// the full session list.
    fn merge_seen(&mut self, snap: &mut Snapshot) {
        fn row_key(app: &AppTraffic) -> String {
            if app.exe_path.is_empty() {
                format!("name:{}", app.name.to_ascii_lowercase())
            } else {
                app.exe_path.to_ascii_lowercase()
            }
        }
        let mut present: HashSet<String> = HashSet::new();
        for app in &snap.apps {
            let key = row_key(app);
            present.insert(key.clone());
            match self.seen_index.get(&key) {
                Some(&i) => {
                    let stored = &mut self.seen_apps[i];
                    stored.pid = app.pid;
                    stored.name = app.name.clone();
                    stored.exe_path = app.exe_path.clone();
                    stored.connections = app.connections;
                    stored.down_bytes = app.down_bytes;
                    stored.up_bytes = app.up_bytes;
                    stored.down_rate = app.down_rate;
                    stored.up_rate = app.up_rate;
                }
                None => {
                    self.seen_index.insert(key, self.seen_apps.len());
                    self.seen_apps.push(app.clone());
                }
            }
        }
        for (key, &i) in &self.seen_index {
            if !present.contains(key) {
                let stored = &mut self.seen_apps[i];
                stored.connections = 0;
                stored.down_rate = 0.0;
                stored.up_rate = 0.0;
            }
        }
        snap.apps = self.seen_apps.clone();
    }
}

fn totals(networks: &Networks) -> (u64, u64) {
    networks
        .values()
        .fold((0u64, 0u64), |(r, s), n| (r + n.total_received(), s + n.total_transmitted()))
}

/// Processes with active network connections.
#[cfg(windows)]
fn active_apps() -> Vec<AppTraffic> {
    crate::win_tables::active_apps()
}

#[cfg(not(windows))]
fn active_apps() -> Vec<AppTraffic> {
    Vec::new()
}
