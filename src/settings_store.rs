//! User preferences persistence (`settings.json`) and taskbar dock font settings.

use crate::decor;
use serde::{Deserialize, Serialize};

/// The taskbar speed text's font (Options > General).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DockFont {
    pub(crate) face: String,
    /// Size as a percentage of half the taskbar's height
    /// (40..=80; 56 is the original look).
    pub(crate) size_pct: u8,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

impl Default for DockFont {
    fn default() -> Self {
        Self { face: "Segoe UI".to_string(), size_pct: 56, bold: true, italic: false }
    }
}

/// Fonts offered for the taskbar text: ones that ship with
/// Windows 10 and 11.
pub(crate) const DOCK_FACES: [&str; 8] = [
    "Segoe UI",
    "Segoe UI Variable Display",
    "Bahnschrift",
    "Calibri",
    "Arial",
    "Tahoma",
    "Consolas",
    "Cascadia Mono",
];

/// The small settings file (alongside the rules). Parsed
/// properly with serde since v0.3.7 — the old substring
/// checks and whole-file rewrite could neither quarantine
/// a corrupt file nor grow a new key safely. Defaults:
/// bits are the speed unit (the user's call in v0.2.7 —
/// NetLimiter migrants expect bits), so only an explicit
/// saved `"use_bits": false` turns byte units back on; the
/// taskbar strip starts visible.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub(crate) light_mode: bool,
    pub(crate) use_bits: bool,
    pub(crate) show_strip: bool,
    /// Monthly data limit in GB (the user's spec file,
    /// 2026-11-25: the old compile-time 200 GB quota became
    /// an editable setting). Container-level serde default
    /// fills 200.0 for files written before this field.
    pub(crate) monthly_limit_gb: f64,
    /// Day of month the usage cycle restarts (1..=31,
    /// clamped to the month's length when applied).
    pub(crate) cycle_day: u8,
    pub(crate) dock_font: DockFont,
    /// Whether the Applications page's app pane is open.
    pub(crate) detail_open: bool,
    pub(crate) hidden_cols: Vec<String>,
    pub(crate) skip_version: String,
    pub(crate) last_update_check: u64,
    /// Options > General (since 1.2.0).
    pub(crate) auto_update: bool,
    pub(crate) notify_update: bool,
    pub(crate) close_to_tray: bool,
    pub(crate) start_minimized: bool,
    /// Options > Appearance (since 1.3.0).
    pub(crate) decor_on: bool,
    pub(crate) decor_grid: decor::GridStyle,
    /// Monthly quota alert thresholds & auto-actions.
    pub(crate) quota_alerts: fluxlimiter::quota_alerts::QuotaAlertConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light_mode: false,
            use_bits: true,
            show_strip: true,
            monthly_limit_gb: 200.0,
            cycle_day: 1,
            dock_font: DockFont::default(),
            detail_open: false,
            hidden_cols: Vec::new(),
            skip_version: String::new(),
            last_update_check: 0,
            auto_update: true,
            notify_update: true,
            close_to_tray: true,
            start_minimized: true,
            decor_on: true,
            decor_grid: decor::GridStyle::Halo,
            quota_alerts: fluxlimiter::quota_alerts::QuotaAlertConfig::default(),
        }
    }
}

pub(crate) fn load_settings() -> Settings {
    let path = fluxlimiter::rules::user_data_dir().join("settings.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(_) => {
                // Quarantine instead of silently resetting
                // every preference on the next save.
                let bad = path.with_extension("json.corrupt");
                let _ = std::fs::rename(&path, bad);
                Settings::default()
            }
        },
        Err(_) => Settings::default(),
    }
}

pub(crate) fn save_settings(settings: &Settings) -> Result<(), String> {
    let dir = fluxlimiter::rules::user_data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create dir {}: {e}", dir.display()))?;
    let path = dir.join("settings.json");
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        // On Windows, rename can fail if target exists on some filesystems; retry once after remove.
        let _ = std::fs::remove_file(&path);
        std::fs::rename(&tmp, &path).map_err(|e2| format!("rename {}: {e} / {e2}", path.display()))?;
    }
    Ok(())
}
