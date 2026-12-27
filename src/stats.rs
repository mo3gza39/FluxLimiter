//! Daily usage totals, ported from the previous project's
//! `DailyUsageStore`: a JSON file with one entry per day,
//! flushed periodically. Two kinds of numbers live here and
//! are never conflated: the device-level totals (from the
//! interface counters) and, since step 4, per-app totals
//! folded in from the ETW engine's measured deltas only.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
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
    /// Set when new deltas were folded in since the last
    /// save.
    dirty: bool,
    saved_at: Instant,
    /// The background save under way; true when it worked.
    writer: Option<JoinHandle<bool>>,
}

const SAVE_EVERY: Duration = Duration::from_secs(120);
/// Per-app history kept, in days (a year and a bit, like the
/// per-network history). No page looks back further than a month.
const KEEP_APP_DAYS: usize = 400;

fn write_file(path: &Path, file: &DailyFile) -> bool {
    let tmp = path.with_extension("json.tmp");
    let ok = serde_json::to_string(file).is_ok_and(|text| std::fs::write(&tmp, text).is_ok())
        && std::fs::rename(&tmp, path).is_ok();
    if !ok {
        crate::error_log::record("save", &format!("failed to save {}", path.display()));
    }
    ok
}

#[cfg(windows)]
pub(crate) fn today_string() -> String {
    // Days are LOCAL calendar days: ask the OS for its local date so
    // day/month rollovers follow the user's timezone, not UTC.
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

#[cfg(not(windows))]
pub(crate) fn today_string() -> String {
    // Non-Windows fallback (library tests on other hosts): UTC date.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_from_days((secs / 86_400) as i64)
}

/// Inverse of `civil_from_days` (Hinnant's days-from-civil),
/// for date arithmetic on the stored local `yyyy-mm-dd`
/// strings: shift a date by whole days without a clock.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn date_shift(date: &str, delta_days: i64) -> String {
    // `get` instead of indexing: a hand-edited or truncated key
    // must not panic on a byte boundary.
    let (Some(ys), Some(ms), Some(ds)) = (date.get(0..4), date.get(5..7), date.get(8..10)) else {
        return date.to_string();
    };
    let (Ok(y), Ok(m), Ok(d)) = (ys.parse::<i64>(), ms.parse::<i64>(), ds.parse::<i64>()) else {
        return date.to_string();
    };
    civil_from_days(days_from_civil(y, m, d) + delta_days)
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
        let file = crate::json_store::load_or_quarantine(&path);
        Self { path, file, dirty: false, saved_at: Instant::now(), writer: None }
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
        day.received = day.received.saturating_add(received_delta);
        day.sent = day.sent.saturating_add(sent_delta);
        self.dirty = true;
    }

    /// Save in the background, at most every `SAVE_EVERY`. The
    /// file holds the whole history, so writing it after every
    /// one-second poll kept the disk busy and stalled the window.
    pub fn flush_soon(&mut self) {
        if !self.dirty || self.saved_at.elapsed() < SAVE_EVERY || self.writer.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        self.finish_writer();
        self.prune();
        self.dirty = false;
        self.saved_at = Instant::now();
        let (path, file) = (self.path.clone(), self.file.clone());
        self.writer = Some(std::thread::spawn(move || write_file(&path, &file)));
    }

    /// Save now, before returning. For when the app closes.
    pub fn flush(&mut self) {
        self.finish_writer();
        if self.dirty {
            self.prune();
            self.dirty = !write_file(&self.path, &self.file);
            self.saved_at = Instant::now();
        }
    }

    /// Wait for the background save; a failed one stays due.
    fn finish_writer(&mut self) {
        if let Some(w) = self.writer.take() {
            if !w.join().unwrap_or(false) {
                self.dirty = true;
            }
        }
    }

    /// Drop the oldest per-app days beyond `KEEP_APP_DAYS`. The
    /// daily totals are one short line a day and all stay.
    fn prune(&mut self) {
        while self.file.apps.len() > KEEP_APP_DAYS {
            self.file.apps.pop_first();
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
        entry.received = entry.received.saturating_add(received_delta);
        entry.sent = entry.sent.saturating_add(sent_delta);
        self.dirty = true;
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
        v.sort_by(|a, b| b.2.saturating_add(b.3).cmp(&a.2.saturating_add(a.3)));
        v
    }

    pub fn today_apps(&self) -> Vec<(String, String, u64, u64)> {
        self.apps_on(&today_string())
    }

    /// Per-app usage summed over every stored day in the
    /// inclusive range [start, end] (`yyyy-mm-dd` strings,
    /// which sort chronologically), biggest total first —
    /// the same tuple shape as `apps_on`.
    pub fn apps_between(&self, start: &str, end: &str) -> Vec<(String, String, u64, u64)> {
        // BTreeMap::range panics on an inverted range; the
        // callers build sane ranges, but never trust that.
        if start > end {
            return Vec::new();
        }
        let mut acc: std::collections::HashMap<String, (String, u64, u64)> =
            std::collections::HashMap::new();
        for day in self
            .file
            .apps
            .range(start.to_string()..=end.to_string())
            .map(|(_, day)| day)
        {
            for (path, u) in day {
                let e = acc
                    .entry(path.clone())
                    .or_insert_with(|| (u.name.clone(), 0, 0));
                if e.0.is_empty() && !u.name.is_empty() {
                    e.0 = u.name.clone();
                }
                e.1 = e.1.saturating_add(u.received);
                e.2 = e.2.saturating_add(u.sent);
            }
        }
        let mut v: Vec<(String, String, u64, u64)> = acc
            .into_iter()
            .map(|(p, (n, r, s))| (p, n, r, s))
            .collect();
        v.sort_by(|a, b| b.2.saturating_add(b.3).cmp(&a.2.saturating_add(a.3)));
        v
    }

    /// Per-app usage for the last `n` days including today.
    pub fn apps_last_days(&self, n: i64) -> Vec<(String, String, u64, u64)> {
        let today = today_string();
        self.apps_between(&date_shift(&today, -(n.max(1) - 1)), &today)
    }

    /// Per-app usage for the current calendar month.
    pub fn apps_current_month(&self) -> Vec<(String, String, u64, u64)> {
        let today = today_string();
        self.apps_between(&format!("{}-01", &today[..7]), &today)
    }

    // (Today's stored per-app usage also seeds the monitor
    // at startup — see `NetworkMonitor::set_seed`, which
    // takes `today_apps` directly.)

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
                r = r.saturating_add(d.received);
                s = s.saturating_add(d.sent);
            }
        }
        (r, s)
    }

    pub fn current_month(&self) -> (u64, u64) {
        let t = today_string();
        self.month(&t[..7])
    }

    /// The last `n` days ending today, oldest first: (date, received, sent).
    /// Anchored on the LOCAL calendar day like everything
    /// else in this store — deriving "today" from the UTC
    /// clock here shifted every chart window by a day
    /// whenever the local date differed from UTC.
    pub fn last_days(&self, n: usize) -> Vec<(String, u64, u64)> {
        let today = today_string();
        (0..n)
            .rev()
            .map(|i| {
                let date = date_shift(&today, -(i as i64));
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
    fn apps_between_sums_the_whole_range() {
        let mut s = temp_store("between");
        s.add_app_on("2026-11-15", "c:\\apps\\curl.exe", "curl.exe", 10, 1);
        s.add_app_on("2026-11-16", "c:\\apps\\curl.exe", "curl.exe", 20, 2);
        s.add_app_on("2026-11-17", "c:\\apps\\curl.exe", "curl.exe", 40, 4);
        s.add_app_on("2026-11-17", "System", "System", 5, 5);
        s.add_app_on("2026-11-10", "c:\\apps\\curl.exe", "curl.exe", 999, 0);
        // Inclusive range: the 10th is outside, the rest sum.
        let v = s.apps_between("2026-11-15", "2026-11-17");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "c:\\apps\\curl.exe");
        assert_eq!((v[0].2, v[0].3), (70, 7));
        assert_eq!(v[1].0, "System");
        // A single-day range matches apps_on.
        assert_eq!(
            s.apps_between("2026-11-17", "2026-11-17"),
            s.apps_on("2026-11-17")
        );
        // Date shifting crosses month and year boundaries.
        assert_eq!(date_shift("2026-11-17", -6), "2026-11-11");
        assert_eq!(date_shift("2026-01-01", -1), "2025-12-31");
    }

    #[test]
    fn saving_waits_its_turn_runs_behind_and_ends_complete() {
        let mut s = temp_store("soon");
        s.add_on("2026-11-17", 1, 1);
        s.flush_soon();
        assert!(!s.path.exists(), "saved too early");
        s.saved_at = Instant::now().checked_sub(SAVE_EVERY).unwrap();
        s.flush_soon();
        // Counted while the background save may still run.
        s.add_on("2026-11-17", 4, 4);
        s.flush();
        assert_eq!(StatsStore::load(s.path.clone()).day("2026-11-17"), (5, 5));
        let _ = std::fs::remove_file(&s.path);
    }

    #[test]
    fn a_failed_save_is_tried_again() {
        let mut s = temp_store("fail");
        let good = s.path.clone();
        s.path = good.join("no-such-folder").join("x.json");
        s.add_on("2026-11-17", 3, 0);
        s.flush();
        assert!(s.dirty);
        s.path = good.clone();
        s.flush();
        assert_eq!(StatsStore::load(good.clone()).day("2026-11-17"), (3, 0));
        let _ = std::fs::remove_file(&good);
    }

    #[test]
    fn only_old_per_app_days_are_dropped() {
        let mut s = temp_store("prune");
        for i in 0..KEEP_APP_DAYS as i64 + 5 {
            let d = date_shift("2025-01-01", i);
            s.add_on(&d, 1, 0);
            s.add_app_on(&d, "c:\\a.exe", "a.exe", 1, 0);
        }
        s.prune();
        assert_eq!(s.file.apps.len(), KEEP_APP_DAYS);
        assert!(s.apps_on("2025-01-05").is_empty());
        assert_eq!(s.apps_on("2025-01-06").len(), 1);
        assert_eq!(s.day("2025-01-01"), (1, 0));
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
