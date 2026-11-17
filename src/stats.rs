//! Daily usage totals, ported from the previous project's
//! `DailyUsageStore`: a JSON file with one entry per day,
//! flushed periodically. Two kinds of numbers live here and
//! are never conflated: the device-level totals (from the
//! interface counters) and, since step 4, per-app totals
//! folded in from the ETW engine's measured deltas only.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::rules::user_data_dir;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DayUsage {
    pub date: String, // yyyy-mm-dd
    pub received: u64,
    pub sent: u64,
}

/// One executable's usage on one day, from the ETW engine's
/// measured per-app deltas (step 4). Keyed in the file by
/// the lowercased exe path — or the literal "System" for
/// the system process, matching its firewall rule key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppDayUsage {
    pub name: String,
    pub received: u64,
    pub sent: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DailyFile {
    days: BTreeMap<String, DayUsage>,
    /// date -> exe path -> that app's usage for the day.
    /// `serde(default)` keeps files written before step 4
    /// loading unchanged.
    #[serde(default)]
    apps: BTreeMap<String, BTreeMap<String, AppDayUsage>>,
}

pub struct StatsStore {
    path: PathBuf,
    file: DailyFile,
}

#[cfg(windows)]
fn today_string() -> String {
    // Days are LOCAL calendar days: ask the OS for its local date so
    // day/month rollovers follow the user's timezone, not UTC.
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

#[cfg(not(windows))]
fn today_string() -> String {
    // Non-Windows fallback (library tests on other hosts): UTC date.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_from_days((secs / 86_400) as i64)
}

/// Howard Hinnant's civil-from-days algorithm (public domain math).
fn civil_from_days(z: i64) -> String {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

impl StatsStore {
    pub fn load_default() -> Self {
        Self::load(user_data_dir().join("daily_usage.json"))
    }

    pub fn load(path: PathBuf) -> Self {
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self { path, file }
    }

    pub fn add(&mut self, received_delta: u64, sent_delta: u64) {
        self.add_on(&today_string(), received_delta, sent_delta);
    }

    pub fn add_on(&mut self, date: &str, received_delta: u64, sent_delta: u64) {
        if received_delta == 0 && sent_delta == 0 {
            return;
        }
        let day = self.file.days.entry(date.to_string()).or_insert_with(|| DayUsage {
            date: date.to_string(),
            ..Default::default()
        });
        day.received += received_delta;
        day.sent += sent_delta;
    }

    pub fn flush(&self) {
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(&self.file) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    /// Fold one poll's measured per-app delta into today's
    /// totals for that executable.
    pub fn add_app(&mut self, path: &str, name: &str, received_delta: u64, sent_delta: u64) {
        self.add_app_on(&today_string(), path, name, received_delta, sent_delta);
    }

    pub fn add_app_on(
        &mut self,
        date: &str,
        path: &str,
        name: &str,
        received_delta: u64,
        sent_delta: u64,
    ) {
        if (received_delta == 0 && sent_delta == 0) || path.is_empty() {
            return;
        }
        let day = self.file.apps.entry(date.to_string()).or_default();
        let entry = day.entry(path.to_string()).or_insert_with(|| AppDayUsage {
            name: name.to_string(),
            ..Default::default()
        });
        if !name.is_empty() {
            entry.name = name.to_string();
        }
        entry.received += received_delta;
        entry.sent += sent_delta;
    }

    /// A day's per-app usage, biggest total first:
    /// (exe path, display name, received, sent).
    pub fn apps_on(&self, date: &str) -> Vec<(String, String, u64, u64)> {
        let mut v: Vec<(String, String, u64, u64)> = self
            .file
            .apps
            .get(date)
            .map(|day| {
                day.iter()
                    .map(|(p, u)| (p.clone(), u.name.clone(), u.received, u.sent))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| (b.2 + b.3).cmp(&(a.2 + a.3)));
        v
    }

    pub fn today_apps(&self) -> Vec<(String, String, u64, u64)> {
        self.apps_on(&today_string())
    }

    /// Today's per-app totals as (key, received, sent): the
    /// seed the monitor adds this session's measured totals
    /// onto at startup, so the apps table shows the whole
    /// day's usage, not just the current session's.
    pub fn today_seed(&self) -> Vec<(String, u64, u64)> {
        self.today_apps()
            .into_iter()
            .map(|(p, _name, r, s)| (p, r, s))
            .collect()
    }

    pub fn day(&self, date: &str) -> (u64, u64) {
        self.file
            .days
            .get(date)
            .map(|d| (d.received, d.sent))
            .unwrap_or((0, 0))
    }

    pub fn today(&self) -> (u64, u64) {
        self.day(&today_string())
    }

    /// Sum of all days whose date starts with `yyyy-mm`.
    pub fn month(&self, yyyy_mm: &str) -> (u64, u64) {
        let (mut r, mut s) = (0u64, 0u64);
        for (date, d) in &self.file.days {
            if date.starts_with(yyyy_mm) {
                r += d.received;
                s += d.sent;
            }
        }
        (r, s)
    }

    pub fn current_month(&self) -> (u64, u64) {
        let t = today_string();
        self.month(&t[..7])
    }

    /// The last `n` days ending today, oldest first: (date, received, sent).
    pub fn last_days(&self, n: usize) -> Vec<(String, u64, u64)> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let today_days = (secs / 86_400) as i64;
        (0..n)
            .rev()
            .map(|i| {
                let date = civil_from_days(today_days - i as i64);
                let (r, s) = self.day(&date);
                (date, r, s)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> StatsStore {
        let path = std::env::temp_dir().join(format!(
            "fluxlimiter-stats-test-{}-{}.json",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_file(&path);
        StatsStore::load(path)
    }

    #[test]
    fn app_deltas_accumulate_per_day_and_path() {
        let mut s = temp_store("accum");
        s.add_app_on("2026-11-17", "c:\\apps\\curl.exe", "curl.exe", 100, 5);
        s.add_app_on("2026-11-17", "c:\\apps\\curl.exe", "curl.exe", 50, 5);
        s.add_app_on("2026-11-17", "System", "System", 10, 10);
        s.add_app_on("2026-11-16", "c:\\apps\\curl.exe", "curl.exe", 999, 0);
        // Zero deltas and empty paths are ignored.
        s.add_app_on("2026-11-17", "c:\\apps\\idle.exe", "idle.exe", 0, 0);
        s.add_app_on("2026-11-17", "", "ghost", 10, 10);

        let apps = s.apps_on("2026-11-17");
        assert_eq!(apps.len(), 2);
        // Biggest total first: curl (160) ahead of System (20).
        assert_eq!(apps[0].0, "c:\\apps\\curl.exe");
        assert_eq!(apps[0].1, "curl.exe");
        assert_eq!((apps[0].2, apps[0].3), (150, 10));
        assert_eq!(apps[1].0, "System");
        // The other day is kept separate.
        assert_eq!(s.apps_on("2026-11-16")[0].2, 999);
    }

    #[test]
    fn app_usage_survives_a_reload() {
        let path = std::env::temp_dir().join(format!(
            "fluxlimiter-stats-test-{}-reload.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let mut s = StatsStore::load(path.clone());
            s.add_app_on("2026-11-17", "c:\\apps\\brave.exe", "brave.exe", 7, 3);
            s.add_on("2026-11-17", 70, 30);
            s.flush();
        }
        let s = StatsStore::load(path.clone());
        let apps = s.apps_on("2026-11-17");
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].2, apps[0].3), (7, 3));
        assert_eq!(s.day("2026-11-17"), (70, 30));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pre_step4_files_still_load() {
        // A daily file written before per-app data existed
        // has no "apps" key at all; it must load with an
        // empty per-app map, not fall back to defaults that
        // would also drop the device days.
        let path = std::env::temp_dir().join(format!(
            "fluxlimiter-stats-test-{}-legacy.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "{\"days\":{\"2026-11-17\":{\"date\":\"2026-11-17\",\"received\":5,\"sent\":6}}}",
        )
        .unwrap();
        let s = StatsStore::load(path.clone());
        assert_eq!(s.day("2026-11-17"), (5, 6));
        assert!(s.apps_on("2026-11-17").is_empty());
        let _ = std::fs::remove_file(&path);
    }
}
