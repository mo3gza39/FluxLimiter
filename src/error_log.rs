//! Rotating, deduplicated error log (`errors.log` in `%APPDATA%\FluxLimiter`)
//! plus privacy-safe diagnostic report generation for the "Have an issue?" page.
//!
//! Design goals:
//! * Bounded disk usage: rotates `errors.log` -> `errors.log.1` at ~512 KiB.
//! * Deduplicated: repeating the exact same error every second increments a
//!   counter instead of flooding the log; the repeat count is flushed when a
//!   different error arrives, on `flush()`, or before reading the report.
//! * Privacy-first: nothing is ever sent automatically, and `sanitize_text`
//!   strips usernames from file paths and redacts network/SSID names before
//!   anything is copied for a public GitHub issue.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::rules::user_data_dir;

/// Maximum size of `errors.log` before it rotates to `errors.log.1`.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;
const MAX_RECENT_ENTRIES: usize = 100;

/// One deduplicated error entry kept in memory for the UI.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub category: String,
    pub message: String,
    pub count: u64,
}

struct LoggerState {
    path: PathBuf,
    last_key: Option<(String, String)>,
    repeat_count: u64,
    recent: VecDeque<LogEntry>,
}

impl LoggerState {
    fn new(path: PathBuf) -> Self {
        let mut recent = VecDeque::new();
        // Seed recent entries from the tail of any existing log file so
        // crashes from the previous run are visible immediately.
        if let Ok(text) = std::fs::read_to_string(&path) {
            let lines: Vec<&str> = text.lines().collect();
            let start = lines.len().saturating_sub(MAX_RECENT_ENTRIES);
            for line in &lines[start..] {
                if let Some(entry) = parse_log_line(line) {
                    recent.push_back(entry);
                }
            }
        }
        Self {
            path,
            last_key: None,
            repeat_count: 0,
            recent,
        }
    }

    fn flush_repeats(&mut self) {
        if self.repeat_count > 1 {
            if let Some((cat, _)) = &self.last_key {
                let line = format!(
                    "[{}] [{}] (previous error repeated {} times total)\n",
                    now_timestamp(),
                    cat,
                    self.repeat_count
                );
                append_rotated(&self.path, &line, MAX_LOG_BYTES);
            }
            self.repeat_count = 1;
        }
    }

    fn record(&mut self, category: &str, message: &str) -> bool {
        let clean = message
            .replace(['\r', '\n'], " ")
            .trim()
            .chars()
            .take(500)
            .collect::<String>();
        if clean.is_empty() {
            return false;
        }
        let key = (category.to_string(), clean.clone());
        if self.last_key.as_ref() == Some(&key) {
            self.repeat_count += 1;
            if let Some(last) = self.recent.back_mut() {
                last.count = self.repeat_count;
            }
            return false;
        }

        self.flush_repeats();

        let ts = now_timestamp();
        let line = format!("[{ts}] [{category}] {clean}\n");
        append_rotated(&self.path, &line, MAX_LOG_BYTES);

        self.last_key = Some(key);
        self.repeat_count = 1;
        if self.recent.len() >= MAX_RECENT_ENTRIES {
            self.recent.pop_front();
        }
        self.recent.push_back(LogEntry {
            timestamp: ts,
            category: category.to_string(),
            message: clean,
            count: 1,
        });
        true
    }

    fn clear(&mut self) {
        self.last_key = None;
        self.repeat_count = 0;
        self.recent.clear();
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(rotated_path(&self.path));
    }
}

static ERROR_SEQ: AtomicU64 = AtomicU64::new(0);

fn global() -> &'static Mutex<LoggerState> {
    static LOGGER: OnceLock<Mutex<LoggerState>> = OnceLock::new();
    LOGGER.get_or_init(|| Mutex::new(LoggerState::new(log_path())))
}

/// Path to `%APPDATA%\FluxLimiter\errors.log`.
pub fn log_path() -> PathBuf {
    user_data_dir().join("errors.log")
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

fn append_rotated(path: &Path, line: &str, max_bytes: u64) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len().saturating_add(line.len() as u64) > max_bytes {
            let backup = rotated_path(path);
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(path, &backup);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Record an error under `category` (e.g. `"pipe"`, `"firewall"`,
/// `"save"`, `"engine"`, `"panic"`). Identical consecutive errors
/// are collapsed with a repeat counter instead of spamming the file.
pub fn record(category: &str, message: &str) {
    let is_new = global()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record(category, message);
    if is_new {
        ERROR_SEQ.fetch_add(1, Ordering::Relaxed);
    }
}

/// Flush any pending repeat-count summary to disk.
pub fn flush() {
    global()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .flush_repeats();
}

/// Monotonic sequence incremented on every new distinct error.
/// Used by the sidebar to show a dot until the user views the page.
pub fn sequence() -> u64 {
    ERROR_SEQ.load(Ordering::Relaxed)
}

/// Recent deduplicated entries (newest last).
pub fn recent_entries() -> Vec<LogEntry> {
    global()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .recent
        .iter()
        .cloned()
        .collect()
}

/// Delete `errors.log` (and `errors.log.1`) and clear the in-memory list.
pub fn clear() {
    global().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Read the last `max_lines` lines from `errors.log` (after flushing
/// any pending repeat summary).
pub fn tail_lines(max_lines: usize) -> Vec<String> {
    let path = {
        let mut g = global().lock().unwrap_or_else(|e| e.into_inner());
        g.flush_repeats();
        g.path.clone()
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(max_lines);
    all[start..].iter().map(|s| (*s).to_string()).collect()
}

/// Install a panic hook that writes crashes to `errors.log` while
/// preserving the previous hook.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!(" at {}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        record("panic", &format!("{payload}{loc}"));
        flush();
        prev(info);
    }));
}

fn parse_log_line(line: &str) -> Option<LogEntry> {
    // Format: [YYYY-MM-DD HH:MM:SS] [category] message
    let rest = line.strip_prefix('[')?;
    let (ts, rest) = rest.split_once("] [")?;
    let (cat, msg) = rest.split_once("] ")?;
    Some(LogEntry {
        timestamp: ts.to_string(),
        category: cat.to_string(),
        message: msg.to_string(),
        count: 1,
    })
}

fn now_timestamp() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let t = unsafe { GetLocalTime() };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
        // Howard Hinnant civil-from-days (UTC)
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let mo = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if mo <= 2 { y + 1 } else { y };
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
    }
}

/// Redact usernames in Windows/Unix paths and known network/SSID names
/// so reports are safe to paste into public GitHub issues.
pub fn sanitize_text(input: &str, network_names: &[String]) -> String {
    let mut out = redact_path_usernames(input);
    for net in network_names {
        let trimmed = net.trim();
        if trimmed.len() < 2 || is_generic_network_label(trimmed) {
            continue;
        }
        out = replace_case_insensitive(&out, trimmed, "<NETWORK>");
    }
    out
}

fn is_generic_network_label(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "all"
            | "all networks"
            | "ethernet"
            | "wi-fi"
            | "wifi"
            | "local area connection"
            | "unknown"
            | "network"
    )
}

fn redact_path_usernames(input: &str) -> String {
    let mut s = input.to_string();
    // Redact segments immediately following \Users\, /Users/, or /home/
    for prefix in [r"\Users\", r"\users\", "/Users/", "/users/", "/home/"] {
        s = redact_segment_after_ci(&s, prefix, "<USER>");
    }
    // Also redact the current OS username if present inside a path-like token
    if let Ok(user) = std::env::var("USERNAME").or_else(|_| std::env::var("USER")) {
        let u = user.trim();
        if u.len() >= 3 {
            for sep in ['\\', '/'] {
                let needle = format!("{sep}{u}{sep}");
                let repl = format!("{sep}<USER>{sep}");
                s = replace_case_insensitive(&s, &needle, &repl);
            }
        }
    }
    s
}

/// Case-insensitively find `prefix` and replace the single path segment
/// immediately following it (up to `\`, `/`, whitespace, quote, or end)
/// with `replacement`.
fn redact_segment_after_ci(input: &str, prefix: &str, replacement: &str) -> String {
    let prefix_lower = prefix.to_ascii_lowercase();
    let p_len = prefix_lower.len();
    let mut result = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let rest = &input[i..];
        if rest.len() >= p_len
            && rest.is_char_boundary(p_len)
            && rest[..p_len].to_ascii_lowercase() == prefix_lower
        {
            result.push_str(&rest[..p_len]);
            let after = &rest[p_len..];
            let seg_end = after
                .find(['\\', '/', ' ', '\t', '\r', '\n', '"', '\'', ')', ']'])
                .unwrap_or(after.len());
            if seg_end > 0 {
                result.push_str(replacement);
                i += p_len + seg_end;
            } else {
                i += p_len;
            }
        } else {
            let ch = rest.chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result
}

fn replace_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_string();
    }
    let needle_lower = needle.to_ascii_lowercase();
    let n_len = needle_lower.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let rest = &input[i..];
        if rest.len() >= n_len
            && rest.is_char_boundary(n_len)
            && rest[..n_len].to_ascii_lowercase() == needle_lower
        {
            out.push_str(replacement);
            i += n_len;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Percent-encode a string for a URL query parameter.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            b'\n' => out.push_str("%0A"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Build the GitHub "New Issue" URL pre-filled with basic environment info
/// and a placeholder where the user pastes their copied report.
pub fn github_issue_url(app_version: &str, os_version: &str, service_status: &str, engine_status: &str) -> String {
    let body = format!(
        "### Environment\n\
         - **FluxLimiter:** {app_version}\n\
         - **OS:** {os_version}\n\
         - **Service:** {service_status}\n\
         - **Engine:** {engine_status}\n\n\
         ### What happened?\n\
         <!-- Describe what you were doing and what went wrong -->\n\n\
         ### Diagnostic report\n\
         <!-- Click \"Copy report\" in FluxLimiter -> Have an issue? and paste it here -->\n"
    );
    format!(
        "https://github.com/mo3gza39/FluxLimiter/issues/new?title={}&body={}",
        url_encode("[Bug] "),
        url_encode(&body),
    )
}

/// Read the OS version string (Windows version + build from the registry
/// on Windows, or a generic label elsewhere).
pub fn os_version_string() -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
            REG_SZ, REG_VALUE_TYPE,
        };
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let read_str = |hkey: HKEY, name: &str| -> Option<String> {
            let wname = wide(name);
            let mut ty = REG_VALUE_TYPE(0);
            let mut size = 0u32;
            unsafe {
                if RegQueryValueExW(hkey, PCWSTR(wname.as_ptr()), None, Some(&mut ty), None, Some(&mut size)).is_err()
                    || ty != REG_SZ
                    || size < 2
                {
                    return None;
                }
                let mut buf = vec![0u16; (size as usize).div_ceil(2)];
                if RegQueryValueExW(
                    hkey,
                    PCWSTR(wname.as_ptr()),
                    None,
                    None,
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut size),
                )
                .is_err()
                {
                    return None;
                }
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                Some(String::from_utf16_lossy(&buf[..len]))
            }
        };
        let subkey = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey) }.is_ok() {
            let build = read_str(hkey, "CurrentBuildNumber").unwrap_or_default();
            let ubr = read_str(hkey, "DisplayVersion").unwrap_or_default();
            let build_num: u32 = build.parse().unwrap_or(0);
            let family = if build_num >= 22000 { "Windows 11" } else { "Windows 10" };
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if !ubr.is_empty() && !build.is_empty() {
                return format!("{family} {ubr} (Build {build})");
            }
            if !build.is_empty() {
                return format!("{family} (Build {build})");
            }
        }
        "Windows".to_string()
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_collapses_identical_consecutive_errors_and_rotates() {
        let dir = std::env::temp_dir().join(format!("flux-errlog-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("errors.log");

        let mut st = LoggerState::new(path.clone());
        assert!(st.record("pipe", "connection refused"));
        assert!(!st.record("pipe", "connection refused"));
        assert!(!st.record("pipe", "connection refused"));
        assert_eq!(st.recent.len(), 1);
        assert_eq!(st.recent[0].count, 3);

        // New error flushes the repeat summary for the previous one.
        assert!(st.record("firewall", "access denied"));
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("[pipe] connection refused"));
        assert!(content.contains("repeated 3 times total"));
        assert!(content.contains("[firewall] access denied"));

        // Rotation at small cap
        let small_path = dir.join("small.log");
        append_rotated(&small_path, &"a".repeat(80), 100);
        append_rotated(&small_path, &"b".repeat(80), 100);
        assert!(rotated_path(&small_path).exists());
        assert_eq!(std::fs::read_to_string(&small_path).unwrap().len(), 80);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_redacts_usernames_and_network_names() {
        let raw = r"Failed to open C:\Users\Ahmed\AppData\Roaming\FluxLimiter\rules.json on HomeWiFi_5G (also /home/alice/test)";
        let nets = vec!["HomeWiFi_5G".to_string(), "Ethernet".to_string()];
        let clean = sanitize_text(raw, &nets);
        assert!(!clean.contains("Ahmed"), "username leaked: {clean}");
        assert!(!clean.contains("alice"), "unix username leaked: {clean}");
        assert!(!clean.contains("HomeWiFi_5G"), "SSID leaked: {clean}");
        assert!(clean.contains(r"C:\Users\<USER>\AppData"));
        assert!(clean.contains("/home/<USER>/test"));
        assert!(clean.contains("<NETWORK>"));
    }

    #[test]
    fn github_issue_url_contains_basic_fields_only() {
        let url = github_issue_url("1.4.0", "Windows 11 24H2", "running (1.4.0)", "active");
        assert!(url.starts_with("https://github.com/mo3gza39/FluxLimiter/issues/new?"));
        assert!(url.contains("1.4.0"));
        assert!(url.contains("Windows%2011"));
    }
}
