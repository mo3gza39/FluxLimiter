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
use std::time::{Duration, Instant};
use sysinfo::Networks;

/// How often the adapter list itself is re-read (new adapters:
/// VPN, Wi-Fi reconnect, Hyper-V...). `Networks::refresh()` only
/// updates adapters it already knows, so without this a VPN
/// connected after startup was never counted in the card.
const LIST_REFRESH_EVERY: Duration = Duration::from_secs(5);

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
    /// Per-adapter (received, transmitted) counters at the
    /// previous poll. Deltas are taken per adapter, so an
    /// adapter that appears mid-session starts from its own
    /// current counters (delta 0) instead of dumping its whole
    /// history into one poll, and one that disappears simply
    /// stops contributing.
    prev_if: HashMap<String, (u64, u64)>,
    last_list_refresh: Instant,
    /// Today's per-app totals as loaded from the persistent
    /// store at startup (keyed like `prev_path_totals`, the
    /// System row under ""). Displayed totals are seed +
    /// this session's engine totals; the store itself keeps
    /// accumulating only the session's deltas, so nothing is
    /// ever counted twice.
    seed: HashMap<String, (u64, u64)>,
    last_time: Instant,
    pub down_history: Vec<f64>,
    pub up_history: Vec<f64>,
    #[cfg(windows)]
    etw: Option<crate::etw::EtwEngine>,
    /// pid -> (exe path, creation time) cache for ETW
    /// attribution. The creation time guards against PID
    /// reuse: when a recycled PID belongs to a different
    /// process, the cached path is re-resolved and the
    /// engine total accumulated under that PID so far is
    /// moved into `pid_offsets`, so the old process's bytes
    /// are never credited to the new one.
    pid_paths: HashMap<u32, (String, u64)>,
    /// pid -> engine totals at the moment its identity
    /// last changed; subtracted before aggregation.
    pid_offsets: HashMap<u32, (u64, u64)>,
    /// The local calendar day the seed/baseline belong
    /// to. When a poll finds a new day, the seed (which
    /// holds the old day's stored totals) is dropped and
    /// the per-path session totals are baselined, so the
    /// live table shows the new day only — matching what
    /// the persistent store reports after midnight.
    current_day: String,
    /// Per-path cumulative engine totals at the last
    /// midnight rollover; display subtracts them.
    day_baseline: HashMap<String, (u64, u64)>,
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
        let prev_if = interface_counters(&networks);
        Self {
            networks,
            prev_if,
            last_list_refresh: Instant::now(),
            seed: HashMap::new(),
            last_time: Instant::now(),
            down_history: Vec::new(),
            up_history: Vec::new(),
            #[cfg(windows)]
            etw: Some(crate::etw::EtwEngine::start()),
            pid_paths: HashMap::new(),
            pid_offsets: HashMap::new(),
            current_day: crate::stats::today_string(),
            day_baseline: HashMap::new(),
            prev_path_totals: HashMap::new(),
            seen_apps: Vec::new(),
            seen_index: HashMap::new(),
        }
    }

    pub fn poll(&mut self) -> Snapshot {
        if self.last_list_refresh.elapsed() >= LIST_REFRESH_EVERY {
            self.networks.refresh_list();
            self.last_list_refresh = Instant::now();
        } else {
            self.networks.refresh();
        }
        let now_if = interface_counters(&self.networks);
        let dt = self.last_time.elapsed().as_secs_f64().max(0.001);
        let (d_recv, d_sent) = interface_deltas(&self.prev_if, &now_if);
        self.prev_if = now_if;
        self.last_time = Instant::now();

        // Midnight rollover: the seed holds the OLD day's
        // stored totals, so keeping it (or the raw session
        // totals) past midnight would show yesterday inside
        // today. Baseline the session totals, drop the seed,
        // and zero the session rows; the store itself keys
        // new deltas to the new day on its own.
        let today = crate::stats::today_string();
        if today != self.current_day {
            self.current_day = today;
            self.day_baseline = self.prev_path_totals.clone();
            self.seed.clear();
            for row in &mut self.seen_apps {
                row.down_bytes = 0;
                row.up_bytes = 0;
            }
        }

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
            // No live measurement, but the day's stored
            // totals are still real: show them (the merge
            // below would otherwise overwrite the seeded
            // session rows with the zeros these rows carry).
            // The empty key belongs to the System row only.
            for app in &mut snap.apps {
                if app.exe_path.is_empty() && app.name != "System" {
                    continue;
                }
                let key = app.exe_path.to_ascii_lowercase();
                if let Some(&(sd, su)) = self.seed.get(&key) {
                    app.down_bytes = sd;
                    app.up_bytes = su;
                }
            }
            return;
        }
        // Aggregate per exe path (lowercased key). PIDs 0/4
        // and unresolvable PIDs land on the empty path, which
        // is the System row's key.
        let mut per_path: HashMap<String, (u64, u64)> = HashMap::new();
        for (pid, (down, up)) in etw.totals() {
            let path = if pid <= 4 {
                String::new()
            } else {
                let created = crate::win_tables::pid_creation(pid);
                let cached = self.pid_paths.get(&pid);
                let cache_hit = matches!(
                    cached,
                    Some((_, c)) if *c != 0 && created != 0 && *c == created
                );
                if cache_hit {
                    cached.map(|(p, _)| p.clone()).unwrap_or_default()
                } else {
                    // First sight, a dead cache entry, or a
                    // recycled PID: when the creation time
                    // proves the PID changed hands, the
                    // engine total so far belongs to the old
                    // process — offset it away so the new
                    // process starts from its own zero.
                    if let Some((_, old_created)) = cached {
                        if created != 0 && *old_created != 0 && created != *old_created {
                            self.pid_offsets.insert(pid, (down, up));
                        }
                    }
                    let p = crate::win_tables::pid_path(pid);
                    if p.is_empty() {
                        // Never cache a failure: the process
                        // may only be briefly unqueryable,
                        // and a cached "" would merge its
                        // bytes into System for the whole
                        // session.
                        self.pid_paths.remove(&pid);
                    } else {
                        self.pid_paths.insert(pid, (p.clone(), created));
                    }
                    p
                }
            };
            let (od, ou) = self.pid_offsets.get(&pid).copied().unwrap_or((0, 0));
            let entry = per_path.entry(path.to_ascii_lowercase()).or_insert((0, 0));
            entry.0 += down.saturating_sub(od);
            entry.1 += up.saturating_sub(ou);
        }
        for app in &mut snap.apps {
            let key = app.exe_path.to_ascii_lowercase();
            // A path-less row that is not the System row has
            // no honest claim on the empty key's totals —
            // copying them here duplicated the whole System
            // total onto unrelated protected processes.
            if key.is_empty() && app.name != "System" {
                continue;
            }
            // Displayed totals are the whole day's: the
            // stored seed plus this session's engine total
            // since the day baseline (or the seed alone for
            // an app that has a stored total but no traffic
            // yet this session).
            let (sd, su) = self.seed.get(&key).copied().unwrap_or((0, 0));
            let (bd, bu) = self.day_baseline.get(&key).copied().unwrap_or((0, 0));
            if let Some(&(down, up)) = per_path.get(&key) {
                app.down_bytes = sd + down.saturating_sub(bd);
                app.up_bytes = su + up.saturating_sub(bu);
                if let Some(&(prev_down, prev_up)) = self.prev_path_totals.get(&key) {
                    app.down_rate = (down.saturating_sub(prev_down) as f64 / dt).max(0.0);
                    app.up_rate = (up.saturating_sub(prev_up) as f64 / dt).max(0.0);
                }
            } else if sd > 0 || su > 0 {
                app.down_bytes = sd;
                app.up_bytes = su;
            }
        }
        // Session rows for apps with no connections at this
        // poll (between connections, or already exited) are
        // not in `snap.apps`, so the loop above never reaches
        // them — refresh their stored totals from the same
        // per-path figures, or an app's final bytes would
        // never render in the table even though the engine
        // measured them (they do reach the persistent store
        // via `app_deltas` below either way).
        for row in &mut self.seen_apps {
            let key = if row.exe_path.is_empty() {
                if row.name != "System" {
                    continue;
                }
                String::new()
            } else {
                row.exe_path.to_ascii_lowercase()
            };
            if let Some(&(down, up)) = per_path.get(&key) {
                let (sd, su) = self.seed.get(&key).copied().unwrap_or((0, 0));
                let (bd, bu) = self.day_baseline.get(&key).copied().unwrap_or((0, 0));
                row.down_bytes = sd + down.saturating_sub(bd);
                row.up_bytes = su + up.saturating_sub(bu);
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

fn interface_counters(networks: &Networks) -> HashMap<String, (u64, u64)> {
    networks
        .iter()
        .map(|(name, n)| (name.clone(), (n.total_received(), n.total_transmitted())))
        .collect()
}

/// Sum of per-adapter counter growth between two polls. An
/// adapter absent from `prev` (just appeared) contributes 0 this
/// poll; a counter that went down (adapter reset) saturates to 0.
fn interface_deltas(
    prev: &HashMap<String, (u64, u64)>,
    now: &HashMap<String, (u64, u64)>,
) -> (u64, u64) {
    now.iter().fold((0, 0), |(dr, ds), (name, &(r, s))| match prev.get(name) {
        Some(&(pr, ps)) => (dr + r.saturating_sub(pr), ds + s.saturating_sub(ps)),
        None => (dr, ds),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[(&str, u64, u64)]) -> HashMap<String, (u64, u64)> {
        v.iter().map(|(n, r, s)| (n.to_string(), (*r, *s))).collect()
    }

    #[test]
    fn new_adapter_does_not_dump_its_history() {
        let prev = m(&[("eth0", 100, 10)]);
        let now = m(&[("eth0", 150, 12), ("vpn", 9_000_000, 5_000_000)]);
        assert_eq!(interface_deltas(&prev, &now), (50, 2));
    }

    #[test]
    fn counter_reset_saturates_and_removed_adapter_ignored() {
        let prev = m(&[("eth0", 100, 10), ("vpn", 500, 500)]);
        let now = m(&[("eth0", 40, 30)]);
        assert_eq!(interface_deltas(&prev, &now), (0, 20));
    }

    #[test]
    fn all_adapters_are_summed() {
        let prev = m(&[("a", 10, 1), ("b", 20, 2)]);
        let now = m(&[("a", 15, 4), ("b", 30, 2)]);
        assert_eq!(interface_deltas(&prev, &now), (15, 3));
    }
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
