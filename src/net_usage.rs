//! Usage per network (Wi-Fi name or wired network), per day.
//!
//! Two sources, never added together: what FluxLimiter itself
//! counted while connected to a network (`rx`/`tx`), and what
//! Windows recorded for that network on that day (`wrx`/`wtx`,
//! the numbers behind Settings > Network > Data usage, kept by
//! Windows for about 30 days). A day's figure is the larger of
//! the two, so days the app wasn't running still count, and a
//! day is never counted twice.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub rx: u64,
    pub tx: u64,
    pub wrx: u64,
    pub wtx: u64,
}

impl Entry {
    pub fn total(&self) -> u64 {
        (self.rx + self.tx).max(self.wrx + self.wtx)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct NetFile {
    /// date (yyyy-mm-dd, local) -> network name -> usage.
    days: BTreeMap<String, BTreeMap<String, Entry>>,
}

pub struct NetUsage {
    path: PathBuf,
    file: NetFile,
    dirty: bool,
    flushed: Instant,
}

/// One Windows reading: (date, network, received, sent).
pub type WinRow = (String, String, u64, u64);

impl NetUsage {
    pub fn load_default() -> Self {
        let path = fluxlimiter::rules::user_data_dir().join("network_usage.json");
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        NetUsage { path, file, dirty: false, flushed: Instant::now() }
    }

    /// Count a poll's bytes for the connected network.
    pub fn add(&mut self, net: &str, rx: u64, tx: u64) {
        if net.is_empty() || rx + tx == 0 {
            return;
        }
        let e = self.file.days.entry(today()).or_default().entry(net.to_string()).or_default();
        e.rx += rx;
        e.tx += tx;
        self.dirty = true;
    }

    /// Take in Windows' readings (each replaces the earlier
    /// reading for that day and network).
    pub fn merge_windows(&mut self, rows: Vec<WinRow>) {
        for (date, net, rx, tx) in rows {
            if rx + tx == 0 && !self.file.days.get(&date).is_some_and(|d| d.contains_key(&net)) {
                continue;
            }
            let e = self.file.days.entry(date).or_default().entry(net).or_default();
            e.wrx = rx;
            e.wtx = tx;
            self.dirty = true;
        }
        self.flush(true);
    }

    /// Write at most every 15 s (or now when `force`).
    pub fn flush(&mut self, force: bool) {
        if !self.dirty || (!force && self.flushed.elapsed() < Duration::from_secs(15)) {
            return;
        }
        // Keep about a year and a bit.
        while self.file.days.len() > 400 {
            let first = self.file.days.keys().next().cloned().unwrap_or_default();
            self.file.days.remove(&first);
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string(&self.file) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
        self.dirty = false;
        self.flushed = Instant::now();
    }

    /// Each network's usage from `start` (yyyy-mm-dd) to
    /// today, largest first.
    pub fn totals_since(&self, start: &str) -> Vec<(String, u64)> {
        let mut m: BTreeMap<&str, u64> = BTreeMap::new();
        for (_, nets) in self.file.days.range(start.to_string()..) {
            for (net, e) in nets {
                *m.entry(net.as_str()).or_default() += e.total();
            }
        }
        let mut v: Vec<(String, u64)> = m.into_iter().filter(|(_, b)| *b > 0).map(|(n, b)| (n.to_string(), b)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v
    }
}

// ---------------------------------------------------------------
// Dates (local calendar days, like the daily statistics).
// ---------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn civil_from_days(z: i64) -> String {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn day_number(date: &str) -> Option<i64> {
    let y = date.get(0..4)?.parse().ok()?;
    let m = date.get(5..7)?.parse().ok()?;
    let d = date.get(8..10)?.parse().ok()?;
    Some(days_from_civil(y, m, d))
}

#[cfg(windows)]
fn today() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

#[cfg(not(windows))]
fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    civil_from_days((secs / 86_400) as i64)
}

/// The last `n` local dates, oldest first, ending today.
pub fn last_dates(n: i64) -> Vec<String> {
    let t = day_number(&today()).unwrap_or(0);
    (0..n).rev().map(|k| civil_from_days(t - k)).collect()
}

// ---------------------------------------------------------------
// Windows' own record (WinRT NetworkInformation).
// ---------------------------------------------------------------

/// Windows' usage for every network it knows, for each of
/// `dates`. Slow (one query per network and day): call it on
/// a worker thread. Errors give an empty list.
#[cfg(windows)]
pub fn read_windows(dates: &[String]) -> Vec<WinRow> {
    use windows::Foundation::DateTime;
    use windows::Networking::Connectivity::{DataUsageGranularity, NetworkInformation, NetworkUsageStates, TriStates};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // Local midnight as Windows time (100 ns ticks since 1601,
    // UTC): the date's midnight minus the local UTC offset.
    let offset_ticks: i64 = unsafe {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        use windows::Win32::System::Time::SystemTimeToFileTime;
        let (l, u) = (GetLocalTime(), GetSystemTime());
        let (mut lf, mut uf) = (FILETIME::default(), FILETIME::default());
        let _ = SystemTimeToFileTime(&l, &mut lf);
        let _ = SystemTimeToFileTime(&u, &mut uf);
        let f = |t: FILETIME| ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64;
        // Round to whole minutes.
        let d = f(lf) - f(uf);
        (d as f64 / 600_000_000.0).round() as i64 * 600_000_000
    };
    let midnight = |day: i64| -> i64 { (day * 86_400 + 11_644_473_600) * 10_000_000 - offset_ticks };

    let mut out = Vec::new();
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let res = (|| -> windows::core::Result<()> {
        let profiles = NetworkInformation::GetConnectionProfiles()?;
        let states = NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare };
        let mut seen: std::collections::HashSet<String> = Default::default();
        for p in profiles {
            let name = p.ProfileName().map(|h| h.to_string()).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            // Profiles sharing a name are one network to the user.
            let first = seen.insert(name.clone());
            for date in dates {
                let Some(day) = day_number(date) else { continue };
                let (s, e) = (DateTime { UniversalTime: midnight(day) }, DateTime { UniversalTime: midnight(day + 1) });
                let Ok(op) = p.GetNetworkUsageAsync(s, e, DataUsageGranularity::Total, states) else { continue };
                let Ok(list) = op.get() else { continue };
                let (mut rx, mut tx) = (0u64, 0u64);
                for u in list {
                    rx += u.BytesReceived().unwrap_or(0);
                    tx += u.BytesSent().unwrap_or(0);
                }
                if first {
                    out.push((date.clone(), name.clone(), rx, tx));
                } else if let Some(row) = out.iter_mut().find(|r| &r.0 == date && r.1 == name) {
                    row.2 += rx;
                    row.3 += tx;
                }
            }
        }
        Ok(())
    })();
    let _ = res;
    if init {
        unsafe { CoUninitialize() };
    }
    out
}

#[cfg(not(windows))]
pub fn read_windows(_dates: &[String]) -> Vec<WinRow> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        let n = day_number("2026-12-07").unwrap();
        assert_eq!(civil_from_days(n), "2026-12-07");
        assert_eq!(civil_from_days(n - 7), "2026-11-30");
    }

    #[test]
    fn larger_source_wins() {
        let e = Entry { rx: 10, tx: 5, wrx: 30, wtx: 0 };
        assert_eq!(e.total(), 30);
    }
}
