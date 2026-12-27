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

#[cfg_attr(not(windows), allow(dead_code))]
pub struct NetworkMonitor {
    networks: Networks,
    /// Per-adapter (received, transmitted) counters at the
    /// previous poll. Deltas are taken per adapter, so an
    /// adapter that appears mid-session starts from its own
    /// current counters (delta 0) instead of dumping its whole
    /// history into one poll, and one that disappears simply
    /// stops contributing.
    prev_if: HashMap<String, (u64, u64)>,
    /// The connected hardware adapters, re-read with the list.
    hardware: HashSet<String>,
    last_list_refresh: Instant,
    /// Today's per-app totals as loaded from the persistent
    /// store at startup (keyed like `path_totals`, the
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
    /// The service's ETW session, read over its pipe: the
    /// source when the service is installed (the window then
    /// runs without administrator rights).
    #[cfg(windows)]
    remote: crate::svc_link::RemoteEtw,
    /// Which totals the per-PID state was last built from
    /// (service generation, or 0 for the local session). A
    /// change means the totals started over: re-baseline.
    #[cfg(windows)]
    source: Option<u64>,
    /// Which exe each PID's bytes belong to. A recycled PID is
    /// told apart by its creation time; what was counted under it
    /// before stays with the old process, because bytes are
    /// credited as they grow.
    pid_paths: crate::pid_paths::PidPaths,
    /// pid -> engine totals at the previous poll.
    pid_raw: HashMap<u32, (u64, u64)>,
    /// pid -> engine totals to leave out: what a new source had
    /// counted before this window read it.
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
    ///
    /// Session totals per path, accumulated from per-PID
    /// deltas (monotonic: a path's total never goes down, no
    /// matter how its PIDs' attribution changes between polls).
    path_totals: HashMap<String, (u64, u64)>,
    /// pid -> offset-adjusted engine cumulative at the previous
    /// poll; deltas are taken PER PID, never per path.
    pid_prev: HashMap<u32, (u64, u64)>,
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
            hardware: hardware_adapters(),
            last_list_refresh: Instant::now(),
            seed: HashMap::new(),
            last_time: Instant::now(),
            down_history: Vec::new(),
            up_history: Vec::new(),
            #[cfg(windows)]
            etw: Some(crate::etw::EtwEngine::start()),
            #[cfg(windows)]
            remote: crate::svc_link::RemoteEtw::start(),
            #[cfg(windows)]
            source: None,
            pid_paths: Default::default(),
            pid_raw: HashMap::new(),
            pid_offsets: HashMap::new(),
            current_day: crate::stats::today_string(),
            day_baseline: HashMap::new(),
            path_totals: HashMap::new(),
            pid_prev: HashMap::new(),
            seen_apps: Vec::new(),
            seen_index: HashMap::new(),
        }
    }

    /// End this process's measuring session. Windows keeps an ETW
    /// session running after the process that started it.
    pub fn stop(&mut self) {
        #[cfg(windows)]
        if let Some(etw) = self.etw.take() {
            etw.stop();
        }
    }

    pub fn poll(&mut self) -> Snapshot {
        self.poll_with_interval(LIST_REFRESH_EVERY)
    }

    pub fn poll_with_interval(&mut self, list_refresh: Duration) -> Snapshot {
        if self.last_list_refresh.elapsed() >= list_refresh {
            self.networks.refresh_list();
            self.hardware = hardware_adapters();
            self.last_list_refresh = Instant::now();
        } else {
            self.networks.refresh();
        }
        let now_if = interface_counters(&self.networks);
        let dt = self.last_time.elapsed().as_secs_f64().max(0.001);
        let (d_recv, d_sent) = interface_deltas(&self.prev_if, &now_if, &self.hardware);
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
            self.day_baseline = self.path_totals.clone();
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
        // The service measures for the window when it runs;
        // otherwise this process's own session (elevated only).
        let remote_on = self.remote.is_running();
        snap.etw_active = remote_on || etw.is_running();
        if !remote_on {
            if let crate::etw::EtwStatus::Failed(code) = etw.status() {
                snap.etw_error = Some(code);
            }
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
        // Resolve each PID to its exe path (lowercased key; PIDs
        // 0/4 and unresolvable PIDs land on the empty path, the
        // System row's key) and collect offset-adjusted samples.
        let (source, totals) = if remote_on {
            (self.remote.generation().max(1), self.remote.totals())
        } else {
            (0, etw.totals())
        };
        if self.source != Some(source) {
            // A new source (or a restarted service): its PID
            // totals have a different zero. Count only what
            // grows from here on, never the history before it.
            let first = self.source.is_none();
            self.source = Some(source);
            self.pid_prev.clear();
            self.pid_raw.clear();
            self.pid_offsets.clear();
            if !first || remote_on {
                for (pid, t) in &totals {
                    self.pid_offsets.insert(*pid, *t);
                }
            }
        }
        let mut samples: Vec<(u32, String, u64, u64)> = Vec::new();
        // path key -> (pid, path as Windows writes it).
        let mut resolved: HashMap<String, (u32, String)> = HashMap::new();
        for (pid, (down, up)) in totals {
            // Nothing new since the last poll, so nothing to
            // attribute. Most PIDs here ended long ago, and asking
            // Windows about each of them every second is wasted.
            if self.pid_raw.insert(pid, (down, up)) == Some((down, up)) {
                continue;
            }
            let path = if pid <= 4 {
                String::new()
            } else {
                self.pid_paths.resolve(
                    pid,
                    crate::win_tables::pid_creation(pid),
                    || crate::win_tables::pid_path(pid),
                    || if remote_on { self.remote.path(pid) } else { etw.image(pid) },
                )
            };
            if !path.is_empty() {
                resolved.insert(path.to_ascii_lowercase(), (pid, path.clone()));
            }
            let (od, ou) = self.pid_offsets.get(&pid).copied().unwrap_or((0, 0));
            samples.push((
                pid,
                path.to_ascii_lowercase(),
                down.saturating_sub(od),
                up.saturating_sub(ou),
            ));
        }
        let deltas = apply_pid_deltas(&mut self.pid_prev, &mut self.path_totals, &samples);

        // An app that came and went between two polls was never in
        // the connection table: give it a row, so its bytes show.
        let listed: HashSet<String> = snap.apps.iter().map(|a| a.exe_path.to_ascii_lowercase()).collect();
        for (key, (pid, path)) in resolved {
            let moved = deltas.get(&key).is_some_and(|&(d, u)| d + u > 0);
            if moved && !listed.contains(&key) && !self.seen_index.contains_key(&key) {
                let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
                snap.apps.push(AppTraffic { pid, name, exe_path: path, ..Default::default() });
            }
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
            // stored seed plus this session's total since the
            // day baseline (or the seed alone for an app that
            // has a stored total but no traffic yet this
            // session).
            let (sd, su) = self.seed.get(&key).copied().unwrap_or((0, 0));
            let (bd, bu) = self.day_baseline.get(&key).copied().unwrap_or((0, 0));
            if let Some(&(down, up)) = self.path_totals.get(&key) {
                app.down_bytes = sd + down.saturating_sub(bd);
                app.up_bytes = su + up.saturating_sub(bu);
                let (dd, du) = deltas.get(&key).copied().unwrap_or((0, 0));
                app.down_rate = dd as f64 / dt;
                app.up_rate = du as f64 / dt;
            } else if sd > 0 || su > 0 {
                app.down_bytes = sd;
                app.up_bytes = su;
            }
        }
        // Session rows for apps with no connections at this
        // poll are not in `snap.apps`; refresh their totals
        // from the same per-path figures.
        for row in &mut self.seen_apps {
            let key = if row.exe_path.is_empty() {
                if row.name != "System" {
                    continue;
                }
                String::new()
            } else {
                row.exe_path.to_ascii_lowercase()
            };
            if let Some(&(down, up)) = self.path_totals.get(&key) {
                let (sd, su) = self.seed.get(&key).copied().unwrap_or((0, 0));
                let (bd, bu) = self.day_baseline.get(&key).copied().unwrap_or((0, 0));
                row.down_bytes = sd + down.saturating_sub(bd);
                row.up_bytes = su + up.saturating_sub(bu);
            }
        }
        // This poll's deltas for the persistent per-app store.
        snap.app_deltas = deltas
            .into_iter()
            .filter(|(_, (dd, du))| *dd != 0 || *du != 0)
            .map(|(path, (dd, du))| {
                let key = if path.is_empty() { "System".to_string() } else { path };
                (key, dd, du)
            })
            .collect();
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

/// Fold one poll's per-PID cumulative samples into per-path
/// session totals and return this poll's per-path deltas.
///
/// Deltas are taken per PID (whose engine cumulative only ever
/// grows) and only then attributed to the path the PID resolves
/// to NOW. Taking them per path instead re-counted a PID's whole
/// cumulative every time its attribution flipped (resolution
/// failing once -> System, resolving again -> its exe), which
/// inflated per-app totals far past the adapter's (8.7 GB of apps
/// against a 3.3 GB card on 2026-11-27). A PID's first sample
/// counts from zero (the engine's whole total for it is today's
/// traffic in this session).
#[cfg_attr(not(windows), allow(dead_code))]
fn apply_pid_deltas(
    pid_prev: &mut HashMap<u32, (u64, u64)>,
    path_totals: &mut HashMap<String, (u64, u64)>,
    samples: &[(u32, String, u64, u64)],
) -> HashMap<String, (u64, u64)> {
    let mut deltas: HashMap<String, (u64, u64)> = HashMap::new();
    for (pid, path, down, up) in samples {
        let (pd, pu) = pid_prev.get(pid).copied().unwrap_or((0, 0));
        let (dd, du) = (down.saturating_sub(pd), up.saturating_sub(pu));
        pid_prev.insert(*pid, (*down, *up));
        let t = path_totals.entry(path.clone()).or_insert((0, 0));
        t.0 += dd;
        t.1 += du;
        let d = deltas.entry(path.clone()).or_insert((0, 0));
        d.0 += dd;
        d.1 += du;
    }
    deltas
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
///
/// Only `hardware` adapters count when any of them is there: what
/// goes through a VPN or a Hyper-V switch also goes through the
/// card under it, and adding both showed it twice.
fn interface_deltas(
    prev: &HashMap<String, (u64, u64)>,
    now: &HashMap<String, (u64, u64)>,
    hardware: &HashSet<String>,
) -> (u64, u64) {
    let any_hardware = now.keys().any(|name| hardware.contains(name));
    now.iter().filter(|(name, _)| !any_hardware || hardware.contains(*name)).fold((0, 0), |(dr, ds), (name, &(r, s))| match prev.get(name) {
        Some(&(pr, ps)) => (dr + r.saturating_sub(pr), ds + s.saturating_sub(ps)),
        None => (dr, ds),
    })
}

#[cfg(windows)]
fn hardware_adapters() -> HashSet<String> {
    crate::win_tables::hardware_adapters()
}

#[cfg(not(windows))]
fn hardware_adapters() -> HashSet<String> {
    HashSet::new()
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
        assert_eq!(interface_deltas(&prev, &now, &HashSet::new()), (50, 2));
    }

    #[test]
    fn vpn_bytes_are_counted_once_on_the_card_below() {
        let prev = m(&[("Wi-Fi", 1000, 100), ("VPN", 0, 0)]);
        let now = m(&[("Wi-Fi", 1550, 160), ("VPN", 500, 50)]);
        let hardware = HashSet::from(["Wi-Fi".to_string()]);
        assert_eq!(interface_deltas(&prev, &now, &hardware), (550, 60));
        // Only a virtual adapter is connected: count it.
        let hardware = HashSet::from(["Ethernet".to_string()]);
        assert_eq!(interface_deltas(&m(&[("PPP", 0, 0)]), &m(&[("PPP", 7, 3)]), &hardware), (7, 3));
    }

    #[test]
    fn counter_reset_saturates_and_removed_adapter_ignored() {
        let prev = m(&[("eth0", 100, 10), ("vpn", 500, 500)]);
        let now = m(&[("eth0", 40, 30)]);
        assert_eq!(interface_deltas(&prev, &now, &HashSet::new()), (0, 20));
    }

    #[test]
    fn attribution_flip_does_not_recount_a_pids_bytes() {
        let mut prev = HashMap::new();
        let mut totals = HashMap::new();
        let pid = 100u32;
        // Poll 1: resolved to the exe, 1000 bytes so far.
        let d1 = apply_pid_deltas(&mut prev, &mut totals, &[(pid, "setup.exe".into(), 1000, 0)]);
        assert_eq!(d1["setup.exe"].0, 1000);
        // Poll 2: resolution failed -> System, 1500 so far.
        let d2 = apply_pid_deltas(&mut prev, &mut totals, &[(pid, "".into(), 1500, 0)]);
        assert_eq!(d2[""].0, 500);
        // Poll 3: resolved again, 1600 so far.
        let d3 = apply_pid_deltas(&mut prev, &mut totals, &[(pid, "setup.exe".into(), 1600, 0)]);
        assert_eq!(d3["setup.exe"].0, 100);
        let sum: u64 = totals.values().map(|t| t.0).sum();
        assert_eq!(sum, 1600, "bytes must be counted exactly once");
    }

    #[test]
    fn pids_sharing_a_path_are_summed_and_pid_start_counts_from_zero() {
        let mut prev = HashMap::new();
        let mut totals = HashMap::new();
        let d = apply_pid_deltas(
            &mut prev,
            &mut totals,
            &[(1, "a.exe".into(), 10, 1), (2, "a.exe".into(), 5, 2)],
        );
        assert_eq!(d["a.exe"], (15, 3));
        let d = apply_pid_deltas(
            &mut prev,
            &mut totals,
            &[(1, "a.exe".into(), 12, 1), (2, "a.exe".into(), 5, 2)],
        );
        assert_eq!(d["a.exe"], (2, 0));
    }

    #[test]
    fn all_adapters_are_summed() {
        let prev = m(&[("a", 10, 1), ("b", 20, 2)]);
        let now = m(&[("a", 15, 4), ("b", 30, 2)]);
        assert_eq!(interface_deltas(&prev, &now, &HashSet::new()), (15, 3));
    }
}
