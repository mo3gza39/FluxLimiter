//! CSV and JSON export helpers for Statistics and active Connections.
//!
//! Exports are written atomically to `%APPDATA%\FluxLimiter\exports\`
//! (or `~/.fluxlimiter/exports/` off Windows) with RFC 4180 CSV escaping.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// One connection row formatted for CSV / JSON export.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ExportConnRow {
    pub app: String,
    pub exe: String,
    pub protocol: String,
    pub local: String,
    pub remote: String,
    pub state: String,
    pub pid: u32,
}

#[derive(Debug, Serialize)]
struct ExportDayRow<'a> {
    date: &'a str,
    download_bytes: u64,
    upload_bytes: u64,
    total_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ExportAppRow<'a> {
    exe_path: &'a str,
    name: &'a str,
    download_bytes: u64,
    upload_bytes: u64,
    total_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ExportNetRow<'a> {
    network: &'a str,
    total_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ExportStatsDoc<'a> {
    period: &'a str,
    daily: Vec<ExportDayRow<'a>>,
    apps: Vec<ExportAppRow<'a>>,
    networks: Vec<ExportNetRow<'a>>,
}

/// Escape a single CSV cell per RFC 4180.
pub fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Format Statistics (daily totals, per-app totals, per-network totals) as CSV.
pub fn stats_to_csv(
    period: &str,
    days: &[(String, u64, u64)],
    apps: &[(String, String, u64, u64)],
    networks: &[(String, u64)],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# FluxLimiter Statistics ({})\n", csv_escape(period)));
    out.push_str("section,key,name,download_bytes,upload_bytes,total_bytes\n");
    for (date, rx, tx) in days {
        out.push_str(&format!(
            "daily,{},,{},{},{}\n",
            csv_escape(date),
            rx,
            tx,
            rx.saturating_add(*tx)
        ));
    }
    for (exe, name, rx, tx) in apps {
        out.push_str(&format!(
            "app,{},{},{},{},{}\n",
            csv_escape(exe),
            csv_escape(name),
            rx,
            tx,
            rx.saturating_add(*tx)
        ));
    }
    for (net, total) in networks {
        out.push_str(&format!("network,{},,,,{}\n", csv_escape(net), total));
    }
    out
}

/// Format Statistics as pretty JSON.
pub fn stats_to_json(
    period: &str,
    days: &[(String, u64, u64)],
    apps: &[(String, String, u64, u64)],
    networks: &[(String, u64)],
) -> String {
    let doc = ExportStatsDoc {
        period,
        daily: days
            .iter()
            .map(|(d, rx, tx)| ExportDayRow {
                date: d,
                download_bytes: *rx,
                upload_bytes: *tx,
                total_bytes: rx.saturating_add(*tx),
            })
            .collect(),
        apps: apps
            .iter()
            .map(|(exe, name, rx, tx)| ExportAppRow {
                exe_path: exe,
                name,
                download_bytes: *rx,
                upload_bytes: *tx,
                total_bytes: rx.saturating_add(*tx),
            })
            .collect(),
        networks: networks
            .iter()
            .map(|(net, total)| ExportNetRow {
                network: net,
                total_bytes: *total,
            })
            .collect(),
    };
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
}

/// Format active Connections as CSV.
pub fn connections_to_csv(rows: &[ExportConnRow]) -> String {
    let mut out = String::from("app,exe,protocol,local,remote,state,pid\n");
    for r in rows {
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            csv_escape(&r.app),
            csv_escape(&r.exe),
            csv_escape(&r.protocol),
            csv_escape(&r.local),
            csv_escape(&r.remote),
            csv_escape(&r.state),
            r.pid
        ));
    }
    out
}

/// Format active Connections as pretty JSON.
pub fn connections_to_json(rows: &[ExportConnRow]) -> String {
    serde_json::to_string_pretty(rows).unwrap_or_else(|_| "[]".to_string())
}

/// Directory where exported CSV / JSON files are saved.
pub fn exports_dir() -> PathBuf {
    let dir = crate::rules::user_data_dir().join("exports");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Write an export file inside `dir` with a timestamped name (`<prefix>-<ts>.<ext>`).
pub fn write_export_in(dir: &Path, prefix: &str, ext: &str, content: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("{prefix}-{ts}.{ext}"));
    let tmp = path.with_extension(format!("{ext}.tmp"));
    std::fs::write(&tmp, content)
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| {
            let msg = format!("failed to write export {}: {e}", path.display());
            crate::error_log::record("save", &msg);
            msg
        })?;
    Ok(path)
}

/// Write an export file into the default `%APPDATA%\FluxLimiter\exports\` folder.
pub fn write_export(prefix: &str, ext: &str, content: &str) -> Result<PathBuf, String> {
    write_export_in(&exports_dir(), prefix, ext, content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_escaping_handles_commas_and_quotes() {
        assert_eq!(csv_escape("plain"), "plain");
        assert_eq!(csv_escape("a,b"), "\"a,b\"");
        assert_eq!(csv_escape("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn stats_and_connections_export_roundtrip() {
        let days = vec![("2026-12-27".to_string(), 1000, 500)];
        let apps = vec![(r"C:\Apps\foo,bar.exe".to_string(), "foo,bar.exe".to_string(), 800, 200)];
        let nets = vec![("Home-WiFi".to_string(), 1500)];

        let csv = stats_to_csv("Last 7 days", &days, &apps, &nets);
        assert!(csv.contains("daily,2026-12-27,,1000,500,1500"));
        assert!(csv.contains("\"C:\\Apps\\foo,bar.exe\",\"foo,bar.exe\",800,200,1000"));
        assert!(csv.contains("network,Home-WiFi,,,,1500"));

        let json = stats_to_json("Last 7 days", &days, &apps, &nets);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["period"], "Last 7 days");
        assert_eq!(parsed["daily"][0]["total_bytes"], 1500);

        let conns = vec![ExportConnRow {
            app: "brave.exe".into(),
            exe: r"C:\Apps\brave.exe".into(),
            protocol: "TCP".into(),
            local: "192.168.1.5:51234".into(),
            remote: "142.250.185.78:443".into(),
            state: "Established".into(),
            pid: 4242,
        }];
        let c_csv = connections_to_csv(&conns);
        assert!(c_csv.contains("brave.exe,C:\\Apps\\brave.exe,TCP,192.168.1.5:51234,142.250.185.78:443,Established,4242"));
        let c_json = connections_to_json(&conns);
        let c_val: serde_json::Value = serde_json::from_str(&c_json).unwrap();
        assert_eq!(c_val[0]["pid"], 4242);
    }
}
