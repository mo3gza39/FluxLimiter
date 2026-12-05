#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! FluxLimiter - entirely-Rust edition.
//!
//! Layout follows the approved dashboard design: dark sidebar, four
//! stat cards, Top Applications, 7-day stacked chart, Active
//! Applications table with per-app limit dropdowns. Plus the
//! TrafficMonitor-style taskbar speed strip (plain text, no themes).
//! Speeds and limits are KB/s by the user's decision (settings can
//! switch the speed display to bits).
//!
//! Design language: one card style (fill + 1px border + 12px
//! rounding), small muted labels over large values, real sparklines
//! from the measured 1-second samples, an honest amber banner while
//! limits are stored-but-not-enforced, and ASCII-only text (egui's
//! default font has no arrows/emoji glyphs).

use eframe::egui;
use egui::{Color32, RichText, Stroke, Vec2};
use fluxlimiter::format::{format_bytes, format_speed, limit_label, parse_limit_kbps, LIMIT_PRESETS_KBPS};
use fluxlimiter::monitor::{AppTraffic, NetworkMonitor, Snapshot};
use fluxlimiter::connections::{endpoint, ConnRow};
use fluxlimiter::rules::{ProfileId, Rule, RulesStore};
use fluxlimiter::stats::StatsStore;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod engine_client;
mod icons;
mod flow_ui;
mod taskbar_dock;

/// Decode base85 text (the project's sync channel carries text
/// only, so binary assets travel as base85).
fn b85_decode(text: &str) -> Vec<u8> {
    // Python base64.b85 alphabet (index = digit value).
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
    let mut rev = [u8::MAX; 256];
    for (i, &c) in ALPHABET.iter().enumerate() {
        rev[c as usize] = i as u8;
    }
    let digits: Vec<u8> = text
        .bytes()
        .filter_map(|b| match rev[b as usize] {
            u8::MAX => None,
            v => Some(v),
        })
        .collect();
    let mut out = Vec::with_capacity(digits.len() * 4 / 5 + 4);
    for chunk in digits.chunks(5) {
        let mut acc: u64 = 0;
        for &d in chunk {
            acc = acc * 85 + d as u64;
        }
        let nbytes = if chunk.len() == 5 {
            4
        } else {
            for _ in chunk.len()..5 {
                acc = acc * 85 + 84;
            }
            chunk.len() - 1
        };
        let be = (acc as u32).to_be_bytes();
        out.extend_from_slice(&be[..nbytes]);
    }
    out
}

/// The application icon: the glowing gauge mark the user
/// supplied (2026-11-26), stored as 64x64 RGBA in base85.
fn app_icon() -> egui::IconData {
    let rgba = b85_decode(include_str!("../assets/icon_rgba.b85"));
    if rgba.len() == 64 * 64 * 4 {
        egui::IconData { rgba, width: 64, height: 64 }
    } else {
        egui::IconData::default()
    }
}

/// Apps-table sort keys, chosen by clicking a column header.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Connections,
    Down,
    Up,
}

/// One clickable apps-table header cell. Returns true when
/// clicked; the arrow marks the active sort column and its
/// direction.

/// The sidebar's main pages.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Dashboard,
    Applications,
    Flow,
    Rules,
    Profiles,
    Monthly,
    Statistics,
    Settings,
    Connections,
    Firewall,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Dashboard => "Dashboard",
            Page::Applications => "Applications",
            Page::Flow => "Flow",
            Page::Rules => "Rules",
            Page::Profiles => "Profiles",
            Page::Monthly => "Monthly Usage",
            Page::Statistics => "Statistics",
            Page::Settings => "Settings",
            Page::Connections => "Connections",
            Page::Firewall => "Firewall",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Page::Dashboard => "Overview of your network usage and active applications",
            Page::Applications => "Every application with active connections, and its rule",
            Page::Flow => "Traffic as water - drag a gate on a stream to set its limit",
            Page::Rules => "Saved limits and blocks - one rule per executable",
            Page::Profiles => "Ready-made limit sets - one click switches every rule",
            Page::Monthly => "Day-by-day totals for the current month",
            Page::Statistics => "Totals across everything FluxLimiter has recorded",
            Page::Settings => "Preferences, data location and about",
            Page::Connections => "Every open TCP and UDP socket, by process",
            Page::Firewall => "Applications blocked through Windows Firewall",
        }
    }
}

/// The concept icon and tone for each page (see `icons.rs`;
/// the same pairs the sidebar rows use).
fn page_icon(page: Page) -> (&'static str, &'static str) {
    match page {
        Page::Dashboard => ("dash", "blue"),
        Page::Applications => ("all", "blue"),
        Page::Flow => ("flow", "teal"),
        Page::Rules => ("rules", "purple"),
        Page::Profiles => ("prof", "purple"),
        Page::Monthly => ("cal", "yellow"),
        Page::Statistics => ("stats", "yellow"),
        Page::Settings => ("opts", "muted"),
        Page::Connections => ("conn", "teal"),
        Page::Firewall => ("fw", "green"),
    }
}

/// The concept's named accent tones, per theme. Sidebar icons
/// carry these hues (identity only; labels stay in text inks).
fn tone(name: &str) -> Color32 {
    let l = LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed);
    let (lt, dk) = match name {
        "blue" => ((31, 111, 209), (76, 157, 255)),
        "teal" => ((19, 150, 138), (47, 194, 180)),
        "yellow" => ((179, 138, 0), (232, 197, 71)),
        "purple" => ((122, 82, 224), (177, 140, 255)),
        "green" => ((31, 138, 76), (63, 185, 107)),
        "orange" => ((184, 101, 15), (240, 161, 74)),
        "red" => ((210, 60, 60), (239, 91, 91)),
        _ => ((107, 114, 124), (141, 147, 155)),
    };
    let (r, g, b) = if l { lt } else { dk };
    Color32::from_rgb(r, g, b)
}

/// The selected-row border (the concept's --selb).
fn sel_border() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(156, 194, 245)
    } else {
        Color32::from_rgb(47, 90, 150)
    }
}

/// One Connections-page row: a socket plus its owning
/// process's name and executable path.
#[derive(Clone)]
struct ConnView {
    row: ConnRow,
    name: String,
    exe: String,
}

/// Display name of a socket's state ("-" for UDP).
fn conn_state_label(state: &str) -> &str {
    match state {
        "" => "-",
        "Listen" => "Listening",
        s => s,
    }
}

/// Read the socket tables and resolve each owning PID once.
fn read_connections() -> Vec<ConnView> {
    let rows = fluxlimiter::connections::snapshot();
    let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
    let info = fluxlimiter::connections::process_info(&pids);
    let mut out: Vec<ConnView> = rows
        .into_iter()
        .map(|row| {
            let (name, exe) = info
                .get(&row.pid)
                .cloned()
                .unwrap_or_else(|| (format!("PID {}", row.pid), String::new()));
            ConnView { row, name, exe }
        })
        .collect();
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(b.row.tcp.cmp(&a.row.tcp))
            .then(a.row.local.1.cmp(&b.row.local.1))
    });
    out
}

/// Where a sidebar row leads.
#[derive(Clone, Copy, PartialEq)]
enum NavTarget {
    Page(Page),
    /// Applications filtered by category: 1 User, 2 System.
    Cat(u8),
    /// Applications filtered by state: 1 Limited, 2 Blocked, 3 Idle.
    Status(u8),
    /// Activate a ready-made profile.
    Profile(ProfileId),
}

/// Per-app firewall apply state, tracked from the moment a
/// block/unblock is queued until its worker reports back
/// (review point 2: the Block button must show whether the
/// last change actually landed in Windows Firewall).
#[derive(Clone, Copy, PartialEq, Eq)]
enum FwState {
    Pending,
    Applied,
    Failed,
}

/// Actions the taskbar strip's context menu can request; the main
/// window drains this once per frame.
#[derive(Clone, Copy, PartialEq)]
enum StripAction {
    FocusMain,
    ToggleBits,
    HideStrip,
    Exit,
}

/// The app's colours as a switchable palette: the original
/// dark navy, and a light mode taken from the user's
/// reference page (near-white blue-grey surfaces, deep navy
/// lettering, one bright blue accent). The accent hues below
/// (green / blue / amber / red) are shared by both palettes;
/// every structural colour goes through `pal()`.
struct Palette {
    bg: Color32,
    sidebar: Color32,
    card: Color32,
    card_inner: Color32,
    tile: Color32,
    border: Color32,
    bar_track: Color32,
    tile_green: (Color32, Color32),
    tile_blue: (Color32, Color32),
    tile_purple: (Color32, Color32),
    row_line: Color32,
    muted: Color32,
    text: Color32,
    amber_bg: Color32,
    dd_fill: Color32,
    dd_hover: Color32,
    dd_stroke: Color32,
    nav_sel: Color32,
    nav_hov: Color32,
    nav_text: Color32,
}

/// Dark palette (restyle): one accent. Surfaces are layered by tone
/// (page darkest, card one step lighter) and cards rely on tone, not
/// on visible borders. Cyan is the only brand accent; colour is
/// otherwise reserved for data (down = cyan, up = violet, warning =
/// amber, danger = red, connected = green).
const DARK_PALETTE: Palette = Palette {
    bg: Color32::from_rgb(13, 14, 16),
    sidebar: Color32::from_rgb(18, 20, 23),
    card: Color32::from_rgb(21, 23, 26),
    card_inner: Color32::from_rgb(26, 29, 33),
    tile: Color32::from_rgb(29, 32, 37),
    border: Color32::from_rgb(34, 37, 42),
    bar_track: Color32::from_rgb(35, 38, 43),
    tile_green: (Color32::from_rgb(22, 48, 31), Color32::from_rgb(29, 61, 40)),
    tile_blue: (Color32::from_rgb(27, 42, 64), Color32::from_rgb(34, 53, 83)),
    tile_purple: (Color32::from_rgb(38, 31, 61), Color32::from_rgb(48, 39, 77)),
    row_line: Color32::from_rgb(27, 30, 34),
    muted: Color32::from_rgb(154, 160, 166),
    text: Color32::from_rgb(230, 232, 235),
    amber_bg: Color32::from_rgb(58, 42, 20),
    dd_fill: Color32::from_rgb(26, 29, 33),
    dd_hover: Color32::from_rgb(35, 39, 45),
    dd_stroke: Color32::from_rgb(42, 46, 52),
    nav_sel: Color32::from_rgb(27, 42, 64),
    nav_hov: Color32::from_rgb(26, 29, 34),
    nav_text: Color32::from_rgb(201, 205, 211),
};

const LIGHT_PALETTE: Palette = Palette {
    bg: Color32::from_rgb(243, 244, 246),
    sidebar: Color32::from_rgb(247, 248, 250),
    card: Color32::from_rgb(255, 255, 255),
    card_inner: Color32::from_rgb(243, 244, 246),
    tile: Color32::from_rgb(238, 240, 243),
    border: Color32::from_rgb(225, 228, 232),
    bar_track: Color32::from_rgb(232, 234, 237),
    tile_green: (Color32::from_rgb(222, 243, 229), Color32::from_rgb(203, 234, 214)),
    tile_blue: (Color32::from_rgb(227, 238, 252), Color32::from_rgb(207, 226, 250)),
    tile_purple: (Color32::from_rgb(236, 230, 252), Color32::from_rgb(221, 211, 250)),
    row_line: Color32::from_rgb(238, 240, 242),
    muted: Color32::from_rgb(95, 102, 112),
    text: Color32::from_rgb(29, 32, 37),
    amber_bg: Color32::from_rgb(251, 236, 214),
    dd_fill: Color32::from_rgb(255, 255, 255),
    dd_hover: Color32::from_rgb(236, 238, 241),
    dd_stroke: Color32::from_rgb(208, 212, 218),
    nav_sel: Color32::from_rgb(227, 238, 252),
    nav_hov: Color32::from_rgb(236, 238, 241),
    nav_text: Color32::from_rgb(61, 67, 75),
};

static LIGHT_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn pal() -> &'static Palette {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        &LIGHT_PALETTE
    } else {
        &DARK_PALETTE
    }
}

/// The one capsule treatment (the user's standard, 2026-11-20): soft
/// glass — a near-transparent fill, a touch stronger on hover, one soft
/// 1px line. Runtime functions, not palette fields:
/// `Color32::from_rgba_unmultiplied` is not a const fn, so these colours
/// cannot live in the const palettes (CI caught exactly that, E0015).
fn cap_fill() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgba_unmultiplied(13, 27, 42, 10)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 15)
    }
}

fn cap_hover() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgba_unmultiplied(13, 27, 42, 18)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 26)
    }
}

fn cap_stroke() -> Color32 {
    // HARD-BORDER TRIAL (user, 2026-11-21, v0.2.7): the line is a
    // solid colour (the external c7 file's input border #2a4066)
    // instead of the soft translucent line, so he can judge the
    // harder look on the real app. Fills stay soft glass. If the
    // trial fails, this and cap_stroke_row go back to
    // (13, 27, 42, 38) / (255, 255, 255, 43).
    // Icon palette (2026-11-26): the line follows the
    // palette border #1E3573.
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(225, 228, 232)
    } else {
        Color32::from_rgb(42, 46, 52)
    }
}

/// Row-tile variant of the capsule treatment (user, 2026-11-21): the
/// row tiles are lighter than the sidebar and card surfaces, so at the
/// standard degree a capsule on a tile read faint in its fill and sharp
/// in its line. On-tile capsules get a fuller fill and a softer line.
fn cap_fill_row() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgba_unmultiplied(13, 27, 42, 21)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 26)
    }
}

fn cap_hover_row() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgba_unmultiplied(13, 27, 42, 28)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 36)
    }
}

fn cap_stroke_row() -> Color32 {
    // Same line as cap_stroke: the palette border colour.
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(225, 228, 232)
    } else {
        Color32::from_rgb(42, 46, 52)
    }
}

/// State colours adopted from the external c7 token file (user,
/// 2026-11-21: "take what's useful") — OK / WARN / DANGER trios
/// (text, fill, line) for the per-app state markers: the SAVED
/// ONLY tag on a set limit (warn), the BLOCKED badge (danger)
/// and the firewall apply state on the Block button (ok /
/// pending-warn / failed-danger). Dark values are the file's
/// own; the light values are derived mirrors (the file shipped
/// dark only).
fn ok_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(26, 122, 66)
    } else {
        Color32::from_rgb(95, 209, 138)
    }
}

fn green_text() -> Color32 {
    // Readable text accents for light mode (the user's
    // spec, 2026-11-24): the bright GREEN/BLUE/AMBER
    // fills stay for bars, dots and tiles, but TEXT in
    // those hues uses these darker steps on light
    // surfaces. Dark mode keeps the accent consts.
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(31, 138, 76)
    } else {
        GREEN
    }
}


/// Download accent: the concept's chart blue (#4c9dff dark,
/// #1f6fd1 light).
fn down_col() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(31, 111, 209)
    } else {
        Color32::from_rgb(76, 157, 255)
    }
}

/// Upload accent: the concept's orange (#f0a14a dark,
/// #b8650f light), a CVD-safe pair with the download blue.
fn up_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(184, 101, 15)
    } else {
        Color32::from_rgb(240, 161, 74)
    }
}

fn amber_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(184, 101, 15)
    } else {
        AMBER
    }
}

fn warn_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(154, 90, 11)
    } else {
        Color32::from_rgb(245, 185, 113)
    }
}

fn warn_bg() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(251, 236, 214)
    } else {
        Color32::from_rgb(58, 42, 20)
    }
}

fn warn_line() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(224, 168, 104)
    } else {
        Color32::from_rgb(90, 66, 32)
    }
}

fn danger_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(180, 35, 35)
    } else {
        Color32::from_rgb(255, 138, 138)
    }
}

fn danger_bg() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(251, 225, 225)
    } else {
        Color32::from_rgb(58, 26, 26)
    }
}

fn danger_line() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(240, 180, 180)
    } else {
        Color32::from_rgb(90, 42, 42)
    }
}

/// The soft drop shadow under cards and windows — the
/// design's depth cue. On the light palette it is the faint
/// blue-grey float of the user's reference page; on dark a
/// short black falloff that just lifts the card off the
/// background.
fn theme_shadow(light: bool) -> egui::epaint::Shadow {
    if light {
        egui::epaint::Shadow {
            offset: egui::Vec2::new(0.0, 2.0),
            blur: 10.0,
            spread: 0.0,
            color: Color32::from_rgba_unmultiplied(31, 58, 95, 22),
        }
    } else {
        egui::epaint::Shadow {
            offset: egui::Vec2::new(0.0, 1.0),
            blur: 6.0,
            spread: 0.0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 90),
        }
    }
}

fn card_shadow() -> egui::epaint::Shadow {
    theme_shadow(LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed))
}

/// egui's own widget colours for the active palette, so the
/// widgets the app does not paint by hand (popups, scroll
/// bars, text fields) follow the chosen mode too. Corner
/// radii follow the design's scale: windows 16, menus 12,
/// controls 10 (the final-look scale the user approved:
/// cards 16, tiles 12, controls 10, pills fully round).
fn theme_visuals(light: bool) -> egui::Visuals {
    let p = if light { &LIGHT_PALETTE } else { &DARK_PALETTE };
    let mut v = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.card_inner;
    v.faint_bg_color = p.card_inner;
    v.window_rounding = egui::Rounding::same(10.0);
    v.menu_rounding = egui::Rounding::same(8.0);
    v.window_shadow = theme_shadow(light);
    v.popup_shadow = theme_shadow(light);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = egui::Rounding::same(6.0);
    }
    // Every widget wears the dashboard limit capsule's
    // spec, generalized app-wide at the user's word
    // (2026-11-26): card_inner fill, a 1 px border
    // line, dd_hover on hover/open, radius 6 — so the
    // ComboBoxes, buttons, text fields and selectors
    // the app does not paint by hand match the painted
    // Unlimited capsules exactly.
    v.widgets.inactive.bg_fill = p.card_inner;
    v.widgets.inactive.weak_bg_fill = p.card_inner;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.hovered.bg_fill = p.dd_hover;
    v.widgets.hovered.weak_bg_fill = p.dd_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.active.bg_fill = p.dd_hover;
    v.widgets.active.weak_bg_fill = p.dd_hover;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.open.bg_fill = p.dd_hover;
    v.widgets.open.weak_bg_fill = p.dd_hover;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.border);
    v
}

const GREEN: Color32 = Color32::from_rgb(63, 185, 107); // concept --green #3fb96b (success states)
const CYAN: Color32 = Color32::from_rgb(76, 157, 255); // concept --blue #4c9dff (live / download)
const GRAD_INK: Color32 = Color32::WHITE; // ink on the primary surface (concept: #fff on --prim)
const MID_BLUE: Color32 = Color32::from_rgb(47, 111, 208); // concept --prim #2f6fd0
const AMBER: Color32 = Color32::from_rgb(240, 161, 74); // concept --orange #f0a14a
const RED: Color32 = Color32::from_rgb(239, 91, 91); // concept --red #ef5b5b
const PURPLE: Color32 = Color32::from_rgb(177, 140, 255); // concept --purple #b18cff
/// "200 GB" / "1.5 TB" rendering of the monthly-limit setting.
fn quota_label(gb: f64) -> String {
    if gb >= 1024.0 {
        let tb = gb / 1024.0;
        if tb.fract() == 0.0 {
            format!("{tb:.0} TB")
        } else {
            let t = format!("{tb:.2}");
            format!("{} TB", t.trim_end_matches('0').trim_end_matches('.'))
        }
    } else if gb.fract() == 0.0 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.1} GB")
    }
}

/// Days in a month, leap years included (cycle maths).
fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}
const HISTORY_LEN: usize = 40;

/// Load the system UI font (Segoe UI on Windows) so the app
/// looks native instead of using egui's bundled default face;
/// Consolas becomes the monospace font. Missing files simply
/// keep the defaults. Also sets a calmer base style: slightly
/// larger body text and softer spacing, easier on the eyes.
fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".to_owned());
    }
    // Inter (bundled, SIL OFL 1.1) leads the proportional family; Segoe UI
    // stays right behind it as the fallback for glyphs Inter lacks.
    fonts.font_data.insert(
        "inter".to_owned(),
        egui::FontData::from_static(include_bytes!("../assets/Inter-Regular.ttf")),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\consola.ttf") {
        fonts
            .font_data
            .insert("consolas".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".to_owned());
    }
    ctx.set_fonts(fonts);
    // Type scale (approved 2026-11-23, app-wide): six
    // steps only — 23 hero numbers, 15 titles, 13.5
    // primary list text / menus / buttons, 12.5
    // secondary, 12 muted, 11 column headers / badges.
    // No other sizes anywhere in the UI.
    let mut style = (*ctx.style()).clone();
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
    style.spacing.item_spacing = Vec2::new(8.0, 5.0);
    ctx.set_style(style);
}

fn main() -> eframe::Result<()> {
    // ETW spike (per-app byte engine, step 1): a console probe
    // that never opens the GUI. The release build is a GUI-
    // subsystem binary, so attach a console first.
    #[cfg(windows)]
    if std::env::args().any(|a| a == "--etw-spike") {
        unsafe {
            use windows::Win32::System::Console::{
                AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS,
            };
            if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
                let _ = AllocConsole();
            }
        }
        std::process::exit(fluxlimiter::etw_spike::run());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([980.0, 640.0])
            .with_icon(app_icon())
            .with_title("FluxLimiter"),
        ..Default::default()
    };
    eframe::run_native(
        "FluxLimiter",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = pal().bg;
            visuals.window_fill = pal().bg;
            cc.egui_ctx.set_visuals(visuals);
            setup_fonts(&cc.egui_ctx);
            Ok(Box::new(FluxApp::default()))
        }),
    )
}

/// State of the quick-limit popup for one application: the
/// limit fields are text (the same labels the rest of the app
/// uses - "256 KB/s", "1 MB/s", "Unlimited") and are parsed
/// only when Apply is pressed.
struct QuickLimit {
    exe_path: String,
    name: String,
    down_text: String,
    up_text: String,
    blocked: bool,
    /// Set when the window was opened from the context menu's
    /// "Add to profile": the save then lands in that profile
    /// instead of the active one, and its block waits for the
    /// profile's activation (no firewall call on save).
    target: Option<ProfileId>,
}

/// The Monthly-limit editor's working state (opened by
/// clicking the Monthly KPI card).
struct MonthlyEdit {
    limit_text: String,
    unit_tb: bool,
    cycle_text: String,
}

impl QuickLimit {
    fn from_rule(rule: &Rule) -> Self {
        Self {
            exe_path: rule.exe_path.clone(),
            name: rule.name.clone(),
            down_text: limit_label(rule.limit_down_kbps),
            up_text: limit_label(rule.limit_up_kbps),
            blocked: rule.blocked,
            target: None,
        }
    }
}

struct FluxApp {
    monitor: NetworkMonitor,
    stats: StatsStore,
    rules: RulesStore,
    snap: Snapshot,
    last_poll: Instant,
    use_bits: bool,
    bits_saved: bool,
    show_strip: bool,
    strip_saved: bool,
    light_mode: bool,
    light_saved: bool,
    theme_dirty: bool,
    /// The (use_bits, light_mode, show_strip) tuple the
    /// taskbar dock was last synced with — the dock is only
    /// re-synced on a poll or when one of these changes,
    /// not on every frame.
    dock_state: (bool, bool, bool),
    /// The data directory, resolved once at startup (the
    /// Settings page used to re-run its create_dir_all on
    /// every frame just to print the path).
    data_dir: std::path::PathBuf,
    search: String,
    /// Apps-table sorting: the clicked header's column and
    /// direction (None = the monitor's natural order).
    sort_col: Option<SortCol>,
    sort_asc: bool,
    /// Statistics Top Applications period: 0 = today,
    /// 1 = last 7 days, 2 = this month (session-only).
    stats_period: u8,
    /// Sidebar icon "pop" animation: the page last navigated
    /// to and when (in ctx time), driving a 0.30 s scale pop
    /// on that page's icon.
    nav_pop_target: NavTarget,
    nav_pop_start: f64,
    /// The quick-limit popup's state, when it is open.
    quick_limit: Option<QuickLimit>,
    /// Monthly limit (GB) and cycle start day — editable
    /// settings since v0.5.0 (the spec file's Monthly card
    /// requirements), persisted via persist_settings.
    monthly_limit_gb: f64,
    cycle_day: u8,
    /// The Monthly-limit editor window's state, when open.
    monthly_edit: Option<MonthlyEdit>,
    /// The title-bar theme last applied through DWM
    /// (Some(true) = dark applied); retried until it lands.
    titlebar_theme: Option<bool>,
    /// Rolling per-second (down, up) samples for the card sparklines.
    history: Vec<(f32, f32)>,
    /// Pending request from the taskbar strip's context menu.
    strip_action: Arc<Mutex<Option<StripAction>>>,
    /// Whether the strip has been given its initial position
    /// (bottom-right, next to the tray) yet.
    strip_placed: bool,
    /// TrafficMonitor-style taskbar dock (Windows only).
    #[cfg(windows)]
    dock: Option<Arc<taskbar_dock::DockShared>>,
    /// Latest firewall-apply result from a worker thread:
    /// (message, is_error). Shown under the banner.
    fw_result: Arc<Mutex<Option<(String, bool)>>>,
    fw_states: Arc<Mutex<std::collections::HashMap<String, FwState>>>,
    fw_note: Option<(String, bool)>,
    /// Currently shown sidebar page.
    page: Page,
    /// The real app icon as a GPU texture for the sidebar logo,
    /// loaded once from the same RGBA bytes as the window icon.
    logo: Option<egui::TextureHandle>,
    /// Per-executable icon textures (Explorer's icon for each
    /// app), loaded lazily and cached; `None` = no icon found.
    icon_cache: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    /// File-version strings for the detail panel, cached per
    /// executable (`None` = the file has no version resource).
    version_cache: std::collections::HashMap<String, Option<String>>,
    /// The apps-table row the user selected (its rule key:
    /// the exe path, "System", or "name:{name}"), whose
    /// detail panel shows beside the table. None = no panel.
    selected_app: Option<String>,
    /// Whether the user dismissed the floating "limits are
    /// not enforced yet" notice (persisted in settings.json).
    notice_dismissed: bool,
    /// Dashboard table: its own search text and connection
    /// filter (0 = all, 1 = active only, 2 = idle only),
    /// session-only, separate from the Applications page.
    dash_search: String,
    dash_filter: u8,
    /// Applications page filters set from the sidebar:
    /// category (0 all, 1 User, 2 System) and state
    /// (0 any, 1 Limited, 2 Blocked, 3 Idle).
    app_cat: u8,
    app_status: u8,
    /// Connections page: search text and the last socket
    /// table read (refreshed about once a second).
    conn_search: String,
    conn_cache: Option<(Instant, Vec<ConnView>)>,
    /// Background read of the socket tables: the result slot
    /// and a busy flag (the read includes a process scan, too
    /// slow for the UI thread).
    conn_job: Arc<Mutex<Option<Vec<ConnView>>>>,
    conn_busy: Arc<std::sync::atomic::AtomicBool>,
    /// Dashboard table header sorting (the user's word,
    /// 2026-11-24): 0 = automatic busiest-first, 1 =
    /// Download, 2 = Upload, 3 = Total; highest first
    /// unless the user reversed the column. Session-only.
    dash_sort: u8,
    dash_sort_desc: bool,
    /// The app key whose detail panel is open inside the
    /// dashboard table card (the user's word, 2026-11-24:
    /// the panel appears in the free space on the right).
    dash_panel: Option<String>,
    /// The connected Wi-Fi network (SSID, connected), read
    /// by a short-lived `netsh` thread for the Dashboard's
    /// Network card; refreshed at most every 20 s.
    net_info: Arc<Mutex<Option<(String, bool)>>>,
    net_info_at: Option<Instant>,
    /// The limiting-engine link (v0.6.0): the channel the
    /// periodic sync pushes the desired limit map into, the
    /// worker's live view of the service's engine, the map
    /// last pushed, and when the sync last ran.
    engine_tx: std::sync::mpsc::Sender<engine_client::DesiredLimits>,
    engine_view: Arc<Mutex<engine_client::EngineView>>,
    engine_sent: engine_client::DesiredLimits,
    engine_sync_at: Instant,
    /// The Flow page's state (springs, particles, drag).
    flow: flow_ui::FlowState,
}

impl Default for FluxApp {
    fn default() -> Self {
        let settings = load_settings();
        let stats = StatsStore::load_default();
        let mut monitor = NetworkMonitor::new();
        // Step 4: the table's per-app totals start from
        // today's stored usage, so a restart no longer
        // zeroes them; the session's measured deltas keep
        // accumulating on top (and only those are recorded,
        // so nothing double-counts).
        monitor.set_seed(stats.today_apps());
        let snap = monitor.poll();
        let strip_action = Arc::new(Mutex::new(None));
        // The engine link's worker thread (v0.6.0): retries
        // the service connection on its own; until the service
        // is there, limits stay saved-only, as labelled.
        let (engine_tx, engine_view) = engine_client::spawn();
        #[cfg(windows)]
        let dock = {
            let shared = Arc::new(taskbar_dock::DockShared::new(strip_action.clone()));
            taskbar_dock::spawn(shared.clone());
            Some(shared)
        };
        Self {
            monitor,
            stats,
            rules: RulesStore::load_default(),
            snap,
            last_poll: Instant::now(),
            use_bits: settings.use_bits,
            bits_saved: settings.use_bits,
            show_strip: settings.show_strip,
            strip_saved: settings.show_strip,
            light_mode: settings.light_mode,
            light_saved: settings.light_mode,
            theme_dirty: true,
            dock_state: (settings.use_bits, settings.light_mode, settings.show_strip),
            data_dir: fluxlimiter::rules::user_data_dir(),
            search: String::new(),
            sort_col: None,
            sort_asc: false,
            stats_period: 0,
            nav_pop_target: NavTarget::Page(Page::Dashboard),
            nav_pop_start: 0.0,
            quick_limit: None,
            monthly_limit_gb: if settings.monthly_limit_gb.is_finite() && settings.monthly_limit_gb > 0.0 { settings.monthly_limit_gb } else { 200.0 },
            cycle_day: settings.cycle_day.clamp(1, 31),
            monthly_edit: None,
            titlebar_theme: None,
            history: Vec::new(),
            strip_action,
            strip_placed: false,
            #[cfg(windows)]
            dock,
            fw_result: Arc::new(Mutex::new(None)),
            fw_states: Arc::new(Mutex::new(std::collections::HashMap::new())),
            fw_note: None,
            page: Page::Dashboard,
            logo: None,
            icon_cache: std::collections::HashMap::new(),
            version_cache: std::collections::HashMap::new(),
            selected_app: None,
            notice_dismissed: settings.notice_dismissed,
            dash_search: String::new(),
            dash_filter: 0,
            app_cat: 0,
            app_status: 0,
            conn_search: String::new(),
            conn_cache: None,
            conn_job: Arc::new(Mutex::new(None)),
            conn_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            dash_sort: 0,
            dash_sort_desc: true,
            dash_panel: None,
            net_info: Arc::new(Mutex::new(None)),
            net_info_at: None,
            engine_tx,
            engine_view,
            engine_sent: engine_client::DesiredLimits::new(),
            engine_sync_at: Instant::now() - std::time::Duration::from_secs(2),
            flow: flow_ui::FlowState::default(),
        }
    }
}

/// The connected network for the Dashboard's Network
/// card, read on a worker thread (COM / a console call —
/// never on the UI thread). The Network List Manager is
/// asked first: it is the source Windows itself uses for
/// the taskbar's network name, so it reports the real
/// SSID on Wi-Fi and the network name on a cable. The
/// `netsh wlan` parse below stays as a fallback for when
/// the COM call fails outright. Nothing found returns
/// None and the card falls back to a generic label.
fn spawn_net_info_refresh(slot: &Arc<Mutex<Option<(String, bool)>>>) {
    let slot = slot.clone();
    std::thread::spawn(move || {
        let info = query_net_info();
        if let Ok(mut g) = slot.lock() {
            *g = info;
        }
    });
}

#[cfg(windows)]
fn query_net_info() -> Option<(String, bool)> {
    network_name_nlm().or_else(query_net_info_netsh)
}

/// The Network List Manager lookup (COM, worker thread
/// only): the first connected network's name — for Wi-Fi
/// that name IS the SSID — plus `true`, because a network
/// returned by the connected enumeration is by definition
/// connected. Any failure along the way returns None so
/// the caller falls back to the netsh parse.
#[cfg(windows)]
fn network_name_nlm() -> Option<(String, bool)> {
    use windows::Win32::Networking::NetworkListManager::{
        INetwork, INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Option<(String, bool)> {
            let mgr: INetworkListManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
            let en = mgr.GetNetworks(NLM_ENUM_NETWORK_CONNECTED).ok()?;
            let mut arr: [Option<INetwork>; 1] = [None];
            let mut fetched: u32 = 0;
            en.Next(&mut arr, Some(&mut fetched)).ok()?;
            let net = arr[0].take()?;
            let name = net.GetName().ok()?.to_string();
            if name.is_empty() {
                return None;
            }
            Some((name, true))
        })();
        if init {
            CoUninitialize();
        }
        result
    }
}

#[cfg(windows)]
fn query_net_info_netsh() -> Option<(String, bool)> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("netsh")
        .args(["wlan", "show", "interfaces"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ssid: Option<String> = None;
    let mut connected = false;
    for line in text.lines() {
        let t = line.trim();
        if ssid.is_none() {
            if let Some(rest) = t.strip_prefix("SSID") {
                let v = rest.trim().trim_start_matches(':').trim();
                if !v.is_empty() {
                    ssid = Some(v.to_string());
                }
            }
        }
        if t.starts_with("State") {
            connected = t.contains("connected") && !t.contains("disconnected");
        }
    }
    ssid.map(|s| (s, connected))
}

#[cfg(not(windows))]
fn query_net_info() -> Option<(String, bool)> {
    None
}

/// The window background behind the page content.
fn paint_bg_gradient(p: &egui::Painter, rect: egui::Rect) {
    // Concept redesign: the window ground is one flat tone
    // (the design's --bg); depth comes from the card tones.
    p.rect_filled(rect, 0.0, pal().bg);
}

/// The reserved accent surface (active nav item, primary
/// buttons, leader bar, LIMITED badge accent).
fn icon_gradient(p: &egui::Painter, rect: egui::Rect, radius: f32, alpha: u8) {
    // Concept redesign: the reserved accent surface is the
    // flat primary blue (#2f6fd0), no multi-hue gradient.
    let c = Color32::from_rgba_unmultiplied(47, 111, 208, alpha);
    let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
    p.rect_filled(rect, r, c);
}

/// (bright, deep) gradient pair per profile — the Profiles
/// page's premium tiles (the user's mockup, approved
/// 2026-11-25): a saturated bright stop over a deep stop of
/// the same hue, with a coloured glow under the tile.
fn profile_accent(id: ProfileId) -> (Color32, Color32) {
    match id {
        // Concept tones (purple, blue, orange, green) over a
        // deeper step of the same hue.
        ProfileId::Gaming => (Color32::from_rgb(122, 82, 224), Color32::from_rgb(78, 52, 150)),
        ProfileId::Work => (Color32::from_rgb(47, 111, 208), Color32::from_rgb(29, 70, 135)),
        ProfileId::Balanced => (Color32::from_rgb(214, 135, 50), Color32::from_rgb(140, 82, 20)),
        ProfileId::Unrestricted => (Color32::from_rgb(46, 160, 95), Color32::from_rgb(25, 100, 58)),
    }
}

/// One profile tile: glow, two-tone body, top sheen, and a
/// hand-painted glyph (gamepad / briefcase / gauge /
/// shield-check) in near-white.
fn paint_profile_icon(p: &egui::Painter, rect: egui::Rect, id: ProfileId) {
    let (bright, deep) = profile_accent(id);
    for (exp, alpha) in [(6.0f32, 12u8), (4.0, 18), (2.0, 24)] {
        p.rect_filled(
            rect.expand(exp),
            13.0 + exp,
            Color32::from_rgba_unmultiplied(bright.r(), bright.g(), bright.b(), alpha),
        );
    }
    p.rect_filled(rect, 13.0, deep);
    p.rect_filled(
        rect,
        13.0,
        Color32::from_rgba_unmultiplied(bright.r(), bright.g(), bright.b(), 52),
    );
    let sheen = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + rect.height() * 0.55));
    p.with_clip_rect(sheen)
        .rect_filled(rect, 13.0, Color32::from_rgba_unmultiplied(255, 255, 255, 15));
    p.rect_stroke(
        rect,
        13.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)),
    );
    let c = rect.center();
    let ink = Color32::from_rgb(245, 247, 252);
    let st = Stroke::new(2.3, ink);
    match id {
        ProfileId::Gaming => {
            let body = egui::Rect::from_center_size(c, Vec2::new(34.0, 23.0));
            p.rect_stroke(body, 8.0, st);
            let dp = egui::pos2(c.x - 9.0, c.y);
            p.rect_filled(egui::Rect::from_center_size(dp, Vec2::new(10.0, 3.2)), 1.2, ink);
            p.rect_filled(egui::Rect::from_center_size(dp, Vec2::new(3.2, 10.0)), 1.2, ink);
            p.circle_filled(egui::pos2(c.x + 8.0, c.y - 3.5), 1.8, ink);
            p.circle_filled(egui::pos2(c.x + 12.0, c.y + 1.0), 1.8, ink);
        }
        ProfileId::Work => {
            let body = egui::Rect::from_center_size(egui::pos2(c.x, c.y + 2.5), Vec2::new(32.0, 21.0));
            p.rect_stroke(body, 3.0, st);
            let handle = egui::Rect::from_center_size(egui::pos2(c.x, c.y - 9.0), Vec2::new(12.0, 7.0));
            p.rect_stroke(handle, 2.5, st);
            p.line_segment(
                [egui::pos2(body.min.x, c.y + 2.5), egui::pos2(body.max.x, c.y + 2.5)],
                Stroke::new(1.8, ink),
            );
        }
        ProfileId::Balanced => {
            let cc = egui::pos2(c.x, c.y + 3.0);
            let pts = ellipse_points(cc, 12.5, 12.5, std::f32::consts::PI * 1.08, std::f32::consts::PI * 1.92, 20);
            p.add(egui::Shape::line(pts, st));
            p.line_segment([cc, egui::pos2(c.x + 6.0, c.y - 3.5)], st);
            p.circle_filled(cc, 2.0, ink);
        }
        ProfileId::Unrestricted => {
            let pts = vec![
                egui::pos2(c.x, c.y - 13.0),
                egui::pos2(c.x + 10.0, c.y - 9.5),
                egui::pos2(c.x + 10.0, c.y + 1.0),
                egui::pos2(c.x, c.y + 13.0),
                egui::pos2(c.x - 10.0, c.y + 1.0),
                egui::pos2(c.x - 10.0, c.y - 9.5),
                egui::pos2(c.x, c.y - 13.0),
            ];
            p.add(egui::Shape::line(pts, st));
            p.line_segment([egui::pos2(c.x - 5.0, c.y), egui::pos2(c.x - 1.5, c.y + 3.5)], st);
            p.line_segment([egui::pos2(c.x - 1.5, c.y + 3.5), egui::pos2(c.x + 5.5, c.y - 3.5)], st);
        }
    }
}

/// Points along an ellipse arc (angles in radians, screen
/// coordinates — y down), for the hand-painted card glyphs.
fn ellipse_points(c: egui::Pos2, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<egui::Pos2> {
    (0..=n)
        .map(|i| {
            let t = a0 + (a1 - a0) * i as f32 / n as f32;
            egui::pos2(c.x + rx * t.cos(), c.y + ry * t.sin())
        })
        .collect()
}

/// The Wi-Fi fan glyph (three arcs + the dot), painted —
/// Segoe UI has no reliable Wi-Fi character.
fn paint_wifi(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    use std::f32::consts::PI;
    let cc = egui::pos2(c.x, c.y + 3.0);
    for r in [8.0_f32, 15.0] {
        let pts = ellipse_points(cc, r, r, PI * 1.183, PI * 1.817, 18);
        p.add(egui::Shape::line(pts, Stroke::new(3.1_f32, color)));
    }
    p.circle_filled(cc, 2.6, color);
}

/// The Download / Upload arrow for the KPI tiles, painted
/// (from the user's dashboard file, approved 2026-11-23)
/// instead of the Segoe UI arrow characters: a shaft with
/// a two-line head, flipped for upload.
fn paint_arrow(p: &egui::Painter, c: egui::Pos2, color: Color32, down: bool) {
    // Concept icon set: the dl / ul stroke arrows.
    let r = egui::Rect::from_center_size(c, Vec2::splat(22.0));
    icons::paint(p, if down { "dl" } else { "ul" }, r, color, 2.0);
}

/// The database glyph for the Daily Usage tile: a cylinder
/// outline (top rim, sides, middle and bottom rims).
fn paint_database(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    use std::f32::consts::PI;
    let s = Stroke::new(1.9_f32, color);
    let top = egui::pos2(c.x, c.y - 6.5);
    p.add(egui::Shape::line(ellipse_points(top, 8.5, 3.2, 0.0, 2.0 * PI, 24), s));
    p.line_segment([egui::pos2(c.x - 8.5, c.y - 6.5), egui::pos2(c.x - 8.5, c.y + 6.5)], s);
    p.line_segment([egui::pos2(c.x + 8.5, c.y - 6.5), egui::pos2(c.x + 8.5, c.y + 6.5)], s);
    p.add(egui::Shape::line(ellipse_points(egui::pos2(c.x, c.y), 8.5, 3.2, 0.0, PI, 16), s));
    p.add(egui::Shape::line(ellipse_points(egui::pos2(c.x, c.y + 6.5), 8.5, 3.2, 0.0, PI, 16), s));
}

/// The calendar glyph for the Monthly Usage tile.
fn paint_calendar(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    icons::paint(p, "cal", egui::Rect::from_center_size(c, Vec2::splat(22.0)), color, 2.0);
}

/// Composite a translucent colour over an opaque
/// background (the stored channels are premultiplied,
/// so the composite is fg + bg * (1 - a)).
fn blend_over(fg: Color32, bg: Color32) -> Color32 {
    let a = fg.a();
    if a == 255 {
        return fg;
    }
    if a == 0 {
        return bg;
    }
    let rest = 1.0 - a as f32 / 255.0;
    let mix = |f: u8, b: u8| -> u8 { (f as f32 + b as f32 * rest).round().clamp(0.0, 255.0) as u8 };
    Color32::from_rgb(mix(fg.r(), bg.r()), mix(fg.g(), bg.g()), mix(fg.b(), bg.b()))
}

/// A right-edge fade for clipped text: a horizontal
/// gradient from transparent to the row's background,
/// painted over the last stretch of a name zone so a
/// long name dissolves into the row instead of ending
/// in a hard mid-letter cut (the user's ask,
/// 2026-11-26).
fn fade_right_edge(p: &egui::Painter, zone: egui::Rect, bg: Color32) {
    let steps = 16usize;
    let mut mesh = egui::Mesh::default();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = zone.min.x + zone.width() * t;
        let a = (t * t * 255.0).round() as u8;
        let col = Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), a);
        for y in [zone.min.y, zone.max.y] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: egui::pos2(x, y),
                uv: egui::Pos2::ZERO,
                color: col,
            });
        }
    }
    for i in 0..steps {
        let b = (i * 2) as u32;
        mesh.indices.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
    }
    p.add(egui::Shape::mesh(mesh));
}

fn paint_shield(p: &egui::Painter, rect: egui::Rect, blocked: bool, hovered: bool) {
    // Concept icon set: the block glyph while the app is
    // blocked, the firewall shield otherwise.
    let tint = if blocked {
        danger_text()
    } else if hovered {
        pal().text
    } else {
        pal().muted
    };
    let name = if blocked { "block" } else { "fw" };
    icons::paint(p, name, egui::Rect::from_center_size(rect.center(), Vec2::splat(17.0)), tint, 2.0);
}

/// The small settings file (alongside the rules). Parsed
/// properly with serde since v0.3.7 — the old substring
/// checks and whole-file rewrite could neither quarantine
/// a corrupt file nor grow a new key safely. Defaults:
/// bits are the speed unit (the user's call in v0.2.7 —
/// NetLimiter migrants expect bits), so only an explicit
/// saved `"use_bits": false` turns byte units back on; the
/// taskbar strip starts visible.
/// Tint the native Windows title bar to match the app
/// theme (the spec file's title-bar section, 2026-11-25):
/// immersive dark mode + an explicit caption colour
/// (#040C1C in dark mode, the app's own background). Only
/// the frame's colours change \u{2014} Windows keeps drawing
/// and handling the native buttons, dragging and resizing.
/// Returns false until the window exists so the caller
/// can retry on later frames.
#[cfg(windows)]
fn set_titlebar_theme(dark: bool) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attr: u32,
            pv: *const std::ffi::c_void,
            sz: u32,
        ) -> i32;
    }
    let title: Vec<u16> = "FluxLimiter\0".encode_utf16().collect();
    let hwnd = match unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) } {
        Ok(h) if !h.0.is_null() => h,
        _ => return false,
    };
    let h = hwnd.0 as isize;
    let on: i32 = if dark { 1 } else { 0 };
    let _ = unsafe {
        DwmSetWindowAttribute(h, 20, &on as *const i32 as *const std::ffi::c_void, 4)
    };
    let caption: u32 = if dark { 0x0030_140B } else { 0xFFFF_FFFF };
    let _ = unsafe {
        DwmSetWindowAttribute(h, 35, &caption as *const u32 as *const std::ffi::c_void, 4)
    };
    let textc: u32 = if dark { 0x00FF_ECE8 } else { 0xFFFF_FFFF };
    let _ = unsafe {
        DwmSetWindowAttribute(h, 36, &textc as *const u32 as *const std::ffi::c_void, 4)
    };
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    notice_dismissed: bool,
    light_mode: bool,
    use_bits: bool,
    show_strip: bool,
    /// Monthly data limit in GB (the user's spec file,
    /// 2026-11-25: the old compile-time 200 GB quota became
    /// an editable setting). Container-level serde default
    /// fills 200.0 for files written before this field.
    monthly_limit_gb: f64,
    /// Day of month the usage cycle restarts (1..=31,
    /// clamped to the month's length when applied).
    cycle_day: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notice_dismissed: false,
            light_mode: false,
            use_bits: true,
            show_strip: true,
            monthly_limit_gb: 200.0,
            cycle_day: 1,
        }
    }
}

fn load_settings() -> Settings {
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

fn save_settings(settings: &Settings) {
    let dir = fluxlimiter::rules::user_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("settings.json");
    let tmp = path.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Display name for a per-app store key (a lowercased exe
/// path, or "System"): the live/session row's name when one
/// matches, the file name when none does.
fn app_name_for_key(apps: &[AppTraffic], key: &str) -> String {
    if key == "System" {
        return "System".to_string();
    }
    for a in apps {
        if a.exe_path.to_ascii_lowercase() == key {
            return a.name.clone();
        }
    }
    key.rsplit('\\').next().unwrap_or(key).to_string()
}

/// "System" for executables inside the Windows directory —
/// and for path-less protected processes, which are always
/// system ones; "User" for everything else.
fn app_category(app: &AppTraffic) -> &'static str {
    if app.exe_path.is_empty() {
        return "System";
    }
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let root = ROOT
        .get_or_init(|| std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string()));
    let p = app.exe_path.replace('/', "\\").to_lowercase();
    let r = root.replace('/', "\\").to_lowercase();
    if p.starts_with(&r) {
        "System"
    } else {
        "User"
    }
}


/// A row's identity key — the same key its rule lives under:
/// the exe path, the literal "System" for the pid-4 row, or
/// "name:{name}" for a pathless process. Selection and the
/// detail panel address rows by this key.
fn app_key(app: &AppTraffic) -> String {
    if !app.exe_path.is_empty() {
        app.exe_path.clone()
    } else if app.name == "System" {
        "System".to_string()
    } else {
        format!("name:{}", app.name)
    }
}

impl FluxApp {
    /// The cached Explorer icon texture for an executable,
    /// loaded on first use.
    fn app_icon(&mut self, ctx: &egui::Context, exe_path: &str) -> Option<egui::TextureHandle> {
        if let Some(t) = self.icon_cache.get(exe_path) {
            return t.clone();
        }
        let tex = fluxlimiter::app_icons::load_icon_rgba(exe_path).map(|(rgba, w, h)| {
            let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            ctx.load_texture(
                format!("app-icon-{exe_path}"),
                image,
                egui::TextureOptions::LINEAR,
            )
        });
        self.icon_cache.insert(exe_path.to_string(), tex.clone());
        tex
    }

    /// The executable's file version for the detail panel,
    /// read from its version resource on first use and
    /// cached (`None` = no version resource).
    fn file_version_cached(&mut self, exe_path: &str) -> Option<String> {
        if let Some(v) = self.version_cache.get(exe_path) {
            return v.clone();
        }
        let v = fluxlimiter::app_icons::file_version(exe_path);
        self.version_cache.insert(exe_path.to_string(), v.clone());
        v
    }

    /// Draw an app's icon in a fixed 18px slot (empty when the
    /// app has no icon, so rows stay aligned).
    fn icon_slot(ui: &mut egui::Ui, tex: &Option<egui::TextureHandle>) {
        match tex {
            Some(t) => {
                ui.add(egui::Image::new((t.id(), Vec2::splat(18.0))));
            }
            None => {
                ui.allocate_space(Vec2::splat(18.0));
            }
        }
    }

    /// Persist the current preferences (called by the
    /// change watchers in `update`, never at startup —
    /// merely launching the app must not rewrite the file).
    fn persist_settings(&self) {
        save_settings(&Settings {
            notice_dismissed: self.notice_dismissed,
            light_mode: self.light_mode,
            use_bits: self.use_bits,
            show_strip: self.show_strip,
            monthly_limit_gb: self.monthly_limit_gb,
            cycle_day: self.cycle_day,
        });
    }

    /// Poll the monitor if a second has passed; returns
    /// whether a poll happened (the dock sync keys off it).
    fn poll_if_due(&mut self) -> bool {
        if self.last_poll.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.snap = self.monitor.poll();
        self.stats.add(self.snap.down_delta, self.snap.up_delta);
        // Step 4: fold this poll's measured per-app
        // deltas into the persistent daily store, so
        // per-app totals survive restarts.
        for (key, dd, du) in &self.snap.app_deltas {
            let name = app_name_for_key(&self.snap.apps, key);
            self.stats.add_app(key, &name, *dd, *du);
        }
        // Writes only when new deltas actually landed.
        self.stats.flush();
        self.history.push((self.snap.down_bps as f32, self.snap.up_bps as f32));
        if self.history.len() > HISTORY_LEN {
            self.history.remove(0);
        }
        self.last_poll = Instant::now();
        true
    }

    fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) {
        egui::Frame::none()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .shadow(card_shadow())
            .inner_margin(16.0)
            .show(ui, add);
    }

    /// The Dashboard KPI cards' frame (the user's call,
    /// 2026-11-24): same card styling, but a 5 pt vertical
    /// margin instead of 16, so with the 62 pt content the
    /// card totals exactly 72 pt tall — all five of them
    /// (the user's spec, 2026-11-24; 80 before that).
    /// The 44 pt tile keeps its air: 5 margin + (62 − 44) / 2
    /// centred = 14 pt between the tile and the card edge.
    fn kpi_card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) {
            egui::Frame::none()
                .fill(pal().card)
                .stroke(Stroke::new(1.0_f32, pal().border))
                .rounding(8.0)
                .shadow(card_shadow())
                .inner_margin(egui::Margin::symmetric(14.0, 6.0))
                .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                add(ui)
            });
        }

    fn kpi_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
        let (region, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 64.0),
            egui::Sense::hover(),
        );
        let mut cui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(region)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        cui.spacing_mut().item_spacing.x = 14.0;
        let r = add(&mut cui);
        egui::InnerResponse::new(r, resp)
    }

    fn divider(ui: &mut egui::Ui) {
        let r = ui.available_rect_before_wrap();
        let y = ui.cursor().min.y;
        ui.painter().line_segment(
            [egui::pos2(r.min.x, y), egui::pos2(r.max.x, y)],
            Stroke::new(1.0_f32, pal().row_line),
        );
    }

    /// Small muted card label, the design's section voice.
    /// The line under a limit / block: what will actually
    /// happen to it right now. `true` = warning styling
    /// (the engine could not start, so nothing is enforced).
    fn limit_notice(&self, has_limit: bool) -> (&'static str, bool) {
        let engine_err = self
            .engine_view
            .lock()
            .map(|v| v.error.is_some() && !v.running)
            .unwrap_or(false);
        if has_limit && engine_err {
            ("Limit saved, but not enforced: run FluxLimiter as administrator.", true)
        } else if has_limit {
            ("Limits are enforced by the engine while FluxLimiter runs as administrator.", false)
        } else {
            ("Blocked by a Windows Firewall rule.", false)
        }
    }

    fn card_label(ui: &mut egui::Ui, text: &str, color: Color32) {
        ui.label(RichText::new(text.to_uppercase()).color(color).size(11.0).strong());
    }

    /// Card header with an accent circular icon/badge on the right.
    fn card_header_with_badge(ui: &mut egui::Ui, text: &str, badge: &str, color: Color32) {
        ui.horizontal(|ui| {
            Self::card_label(ui, text, color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(19.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.circle_filled(rect.center(), 9.5, cap_fill());
                painter.circle_stroke(
                    rect.center(),
                    9.5,
                    Stroke::new(1.0_f32, cap_stroke()),
                );
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    badge,
                    egui::FontId::proportional(10.5),
                    color,
                );
            });
        });
    }

    /// Split a metric string like "0.6 KB/s" into large hero value and small muted unit.
    fn metric_value(ui: &mut egui::Ui, text: &str) {
        if let Some((val, unit)) = text.split_once(' ') {
            // One label, two spans (the user's notes,
            // 2026-11-24): the unit span is bottom-
            // aligned inside the job, so it sits on the
            // number's baseline, and the label takes only
            // the text's natural height. The v0.3.19
            // bottom-aligned ROW was the regression: a
            // left_to_right(Align::Max) layout inside the
            // card consumed the container's full
            // remaining height (the horizontal_centered
            // trap), dropped the value to the card's
            // bottom and pushed the Daily/Monthly third
            // line outside the card border.
            let mut job = egui::text::LayoutJob::default();
            job.append(
                val,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(23.0),
                    color: pal().text,
                    ..Default::default()
                },
            );
            job.append(
                unit,
                4.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(12.0),
                    color: pal().muted,
                    valign: egui::Align::Max,
                    ..Default::default()
                },
            );
            ui.add(egui::Label::new(job).truncate());
        } else {
            ui.add(egui::Label::new(RichText::new(text).size(23.0).strong().color(pal().text)).truncate());
        }
    }

    /// Thin rounded progress bar in the card style.
    fn progress_bar(ui: &mut egui::Ui, frac: f32, color: Color32) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 7.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.5, pal().card_inner);
        if frac > 0.0 {
            let mut fill = rect;
            fill.max.x = rect.min.x + w * frac.clamp(0.0, 1.0);
            ui.painter().rect_filled(fill, 3.5, color);
        }
    }

    /// Sparkline of one history component (0 = down, 1 = up).
    /// A modern on/off toggle switch: a pill track with a
    /// sliding knob (animated), used instead of checkboxes.
    fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
        let (rect, mut response) =
            ui.allocate_exact_size(Vec2::new(38.0, 21.0), egui::Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        let t = ui.ctx().animate_bool(response.id, *on);
        let track = if *on {
            MID_BLUE
        } else if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
            Color32::from_rgb(196, 200, 206) // concept --off
        } else {
            Color32::from_rgb(58, 62, 69) // concept --off
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 10.5, track);
        painter.rect_stroke(rect, 10.5, Stroke::new(1.0_f32, cap_stroke()));
        let knob_x = rect.min.x + 10.5 + t * (rect.width() - 21.0);
        painter.circle_filled(egui::pos2(knob_x, rect.center().y), 7.5, Color32::WHITE);
        response
    }

    /// A settings row: label on the left, toggle on the right.
    fn toggle_row(ui: &mut egui::Ui, label: &str, on: &mut bool) {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Self::toggle_switch(ui, on);
            });
        });
    }

    /// A settings row: the label with a one-line muted
    /// explanation under it, the switch on the right. The
    /// description is what lets a setting stand on its own
    /// without a help paragraph at the card's foot.
    fn toggle_row_desc(ui: &mut egui::Ui, label: &str, desc: &str, on: &mut bool) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(label).color(pal().text));
                ui.label(RichText::new(desc).color(pal().muted).size(12.0));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Self::toggle_switch(ui, on);
            });
        });
    }

    fn sparkline(ui: &mut egui::Ui, history: &[(f32, f32)], idx: usize, color: Color32) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 6.0, pal().card_inner);
        if history.len() < 2 {
            return;
        }
        let peak = history
            .iter()
            .map(|s| if idx == 0 { s.0 } else { s.1 })
            .fold(1.0_f32, f32::max);
        let step = rect.width() / (HISTORY_LEN - 1) as f32;
        let start_x = rect.min.x;
        let points: Vec<egui::Pos2> = history
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let v = if idx == 0 { s.0 } else { s.1 };
                let y = rect.max.y - 4.0 - (v / peak) * (rect.height() - 8.0);
                egui::pos2(start_x + step * i as f32, y)
            })
            .collect();
        let wash = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28);
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let ab = egui::pos2(a.x, rect.max.y);
            let bb = egui::pos2(b.x, rect.max.y);
            ui.painter().add(egui::Shape::convex_polygon(vec![a, b, bb], wash, Stroke::NONE));
            ui.painter().add(egui::Shape::convex_polygon(vec![a, bb, ab], wash, Stroke::NONE));
        }
        ui.painter().add(egui::Shape::line(points.clone(), Stroke::new(1.8_f32, color)));
        // Glowing head dot at the latest point
        if let Some(&last_pt) = points.last() {
            ui.painter().circle_filled(last_pt, 4.5, color.gamma_multiply(0.35));
            ui.painter().circle_filled(last_pt, 2.5, color);
            ui.painter().circle_filled(last_pt, 1.0, Color32::WHITE);
        }
    }

    /// Mirror the live numbers and toggles into the taskbar dock
    /// (Windows). Runs every frame; the dock thread paints on its
    /// own 500 ms timer.
    #[cfg(windows)]
    /// The hover balloon's text: today's traffic as a total
    /// with the upload/download split (TrafficMonitor's
    /// phrasing, at the user's reference), then this month.
    /// Traffic only — the user asked for exactly these
    /// lines, no system figures — laid out on THREE lines
    /// with the parenthesised split on the middle line.
    fn hover_text(&self) -> String {
        let (t_down, t_up) = self.stats.today();
        let (m_down, m_up) = self.stats.current_month();
        format!(
            "Traffic used today: {}\n(Upload: {} / Download: {})\nThis month: {}",
            format_bytes(t_down + t_up),
            format_bytes(t_up),
            format_bytes(t_down),
            format_bytes(m_down + m_up),
        )
    }

    fn sync_dock(&self) {
        use std::sync::atomic::Ordering;
        let Some(dock) = &self.dock else { return };
        if let Ok(mut s) = dock.down.lock() {
            *s = format_speed(self.snap.down_bps, self.use_bits);
        }
        if let Ok(mut s) = dock.up.lock() {
            *s = format_speed(self.snap.up_bps, self.use_bits);
        }
        // Limiter queue: one extra balloon line and the pressure dot.
        let gate = self.gate_pressure();
        if let Ok(mut s) = dock.hover.lock() {
            let mut text = self.hover_text();
            if let Some(line) = gate.hover_line() {
                text.push('\n');
                text.push_str(&line);
            }
            *s = text;
        }
        dock.pressure.store(
            fluxlimiter::flow_view::dock_pressure_level(gate.active, gate.max_queued, gate.recent_drop),
            Ordering::Relaxed,
        );
        dock.visible.store(self.show_strip, Ordering::Relaxed);
        dock.use_bits.store(self.use_bits, Ordering::Relaxed);
        dock.light.store(self.light_mode, Ordering::Relaxed);
    }

    fn taskbar_strip(&mut self, ctx: &egui::Context) {
        if !self.show_strip {
            return;
        }
        // While the real taskbar dock is alive it replaces the
        // floating strip entirely.
        #[cfg(windows)]
        if let Some(dock) = &self.dock {
            if dock.active.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
        }
        let down = format_speed(self.snap.down_bps, self.use_bits);
        let up = format_speed(self.snap.up_bps, self.use_bits);
        let hover_text = self.hover_text();
        let use_bits = self.use_bits;
        let action_slot = self.strip_action.clone();
        let mut builder = egui::ViewportBuilder::default()
            .with_title("FluxLimiter speed")
            .with_inner_size([200.0, 46.0])
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false);
        if !self.strip_placed {
            // First run only: start next to the tray (bottom-right
            // of the monitor, above the taskbar) instead of the
            // OS default spot. After that the user can drag it
            // wherever they like and it stays there.
            if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
                builder = builder.with_position([
                    (monitor.x - 216.0).max(0.0),
                    (monitor.y - 100.0).max(0.0),
                ]);
            }
            self.strip_placed = true;
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("taskbar_strip"),
            builder,
            move |vctx, _| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(Color32::from_rgb(13, 14, 16)))
                    .show(vctx, |ui| {
                        let rect = ui.max_rect();
                        let resp = ui.interact(rect, egui::Id::new("strip_area"), egui::Sense::click());
                        ui.label(RichText::new(format!("Up {up}")).color(up_text()).size(13.5));
                        ui.label(RichText::new(format!("Down {down}")).color(down_col()).size(13.5));
                        resp.clone().on_hover_text(&hover_text);
                        resp.context_menu(|ui| {
                            menu_item_style(ui);
                            ui.set_min_width(180.0);
                            let set = |a: StripAction| {
                                if let Ok(mut slot) = action_slot.lock() {
                                    *slot = Some(a);
                                }
                            };
                            if ui.button("Open FluxLimiter").clicked() {
                                set(StripAction::FocusMain);
                                ui.close_menu();
                            }
                            if ui.selectable_label(use_bits, "Show speeds in bits").clicked() {
                                set(StripAction::ToggleBits);
                                ui.close_menu();
                            }
                            if ui.button("Hide taskbar strip").clicked() {
                                set(StripAction::HideStrip);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("Exit FluxLimiter").clicked() {
                                set(StripAction::Exit);
                                ui.close_menu();
                            }
                        });
                    });
                if vctx.input(|i| i.viewport().close_requested()) {
                    // strip is controlled from the main window checkbox
                }
            },
        );
    }
    /// Ranked per-app usage rows (icon, name, bar, total)
    /// from stored (path, name, received, sent) entries —
    /// shared by the Statistics Top Applications card and
    /// the Monthly page's by-application card. Bars scale to
    /// the biggest entry shown.
    fn app_usage_rows(
        &mut self,
        ui: &mut egui::Ui,
        entries: &[(String, String, u64, u64)],
        limit: usize,
    ) {
        let peak = entries
            .iter()
            .take(limit)
            .map(|t| t.2.saturating_add(t.3))
            .max()
            .unwrap_or(1)
            .max(1);
        for entry in entries.iter().take(limit) {
            let (path, name, down, up) = (&entry.0, &entry.1, &entry.2, &entry.3);
            let total = down.saturating_add(*up);
            // A stand-in row so the icon, the click
            // and the context menu behave exactly
            // like the live table's rows. The System
            // entry keeps an empty path: no menu, no
            // quick-limit, just its measured usage.
            let app = AppTraffic {
                name: name.clone(),
                exe_path: if path == "System" {
                    String::new()
                } else {
                    path.clone()
                },
                down_bytes: *down,
                up_bytes: *up,
                ..Default::default()
            };
            let mut name_resp: Option<egui::Response> = None;
            let tex = self.app_icon(ui.ctx(), &app.exe_path);
            ui.horizontal(|ui| {
                Self::icon_slot(ui, &tex);
                // Fixed columns, mirroring the Dashboard's
                // Top Applications rows (v1.0.1): the name
                // slot and the value column are reserved
                // first and the bar takes what is left, so
                // every row's bar starts and ends on the
                // same vertical lines and the values form
                // one column — the old layout let the bar
                // zone and the value wander with each
                // name's length. The slot is wider than the
                // old 128: Inter runs wide, and a name like
                // "nectarlink-desktop.exe" overflowed 128
                // and spilled over the bar.
                let name_slot = ui.allocate_ui_with_layout(
                    Vec2::new(176.0, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(&app.name)
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                    },
                );
                name_resp = Some(
                    name_slot
                    .inner
                    .on_hover_text(format!(
                        "Download {} · Upload {}",
                        format_bytes(*down),
                        format_bytes(*up)
                    )),
                );
                let bar_w = (ui.available_width() - 12.0 - 86.0).max(40.0).min(220.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 9.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, pal().card_inner);
                let mut fill = rect;
                // The fill scales to the bar's own width
                // (the old code scaled to 150 inside a
                // fixed 160 slot, so even the top entry
                // never reached the end of its track).
                fill.max.x = rect.min.x + (bar_w * total as f32 / peak as f32).max(6.0);
                ui.painter().rect_filled(fill, 4.0, down_col());
                ui.allocate_ui_with_layout(
                    Vec2::new(86.0, 18.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.label(RichText::new(format_bytes(total)).color(pal().muted).size(12.0));
                    },
                );
            });
            if let Some(resp) = &name_resp {
                app_context_menu(resp, &app, &mut self.rules, &self.fw_result, &self.fw_states, &mut self.quick_limit);
                if resp.clicked() && !app.exe_path.is_empty() {
                    let cur = self.rules.get_or_default(&app.exe_path, &app.name);
                    self.quick_limit = Some(QuickLimit::from_rule(&cur));
                }
            }
            ui.add_space(3.0);
        }
    }

    /// Top Applications + the 7-day usage chart. These
    /// used to sit on the Dashboard; the user moved them to
    /// the Statistics page so the Dashboard is the stat
    /// cards plus the active applications table.
    fn usage_overview_cards(&mut self, ui: &mut egui::Ui) {
        // The period's stored entries, computed before the
        // columns so the two top cards can share one height:
        // the Top card's content grows with its selector and
        // row count while the chart's is fixed, and egui
        // columns do not stretch frames to match — the pair
        // must be given the same minimum height explicitly.
        let stored = match self.stats_period {
            1 => self.stats.apps_last_days(7),
            2 => self.stats.apps_current_month(),
            _ => self.stats.today_apps(),
        };
        let top_content = if stored.is_empty() {
            82.0 // title + subtitle + selector + one note line
        } else {
            67.0 + 21.0 * stored.len().min(5) as f32
        };
        let row_h = top_content.max(161.0); // the chart card's content
        // ---- middle row ----
        ui.columns(2, |cols| {
            Self::card(&mut cols[0], |ui| {
                ui.set_min_height(row_h);
                ui.label(RichText::new("Top Applications").size(15.0).strong().color(pal().text));
                ui.label(RichText::new("Ranked by measured data usage").color(pal().muted).size(12.0));
                // Period selector: the persistent per-app
                // store summed over today, the last 7 days,
                // or this calendar month.
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (idx, label) in [(0u8, "Today"), (1u8, "7 days"), (2u8, "Month")] {
                        let selected = self.stats_period == idx;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(12.5)
                                .color(if selected { pal().text } else { pal().muted }),
                        )
                        .fill(if selected { pal().dd_hover } else { pal().card_inner })
                        .stroke(Stroke::new(1.0_f32, pal().border));
                        if ui.add_sized([56.0, 22.0], btn).clicked() {
                            self.stats_period = idx;
                        }
                    }
                });
                ui.add_space(8.0);
                // Ranked by the persistent per-app store —
                // real measured bytes, including apps that
                // already exited and usage from before a
                // restart, summed over the chosen period
                // (the entries were computed above the
                // columns, where the shared height is set).
                if stored.is_empty() {
                    ui.label(RichText::new("No per-app usage recorded in this period — it builds up while the measurement engine runs.").color(pal().muted));
                }
                self.app_usage_rows(ui, &stored, 5);
            });
            Self::card(&mut cols[1], |ui| {
                ui.set_min_height(row_h);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Usage - Last 7 Days").size(15.0).strong().color(pal().text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Upload").color(up_text()).strong().size(12.0));
                        ui.label(RichText::new("Download").color(down_col()).strong().size(12.0));
                    });
                });
                ui.add_space(6.0);
                let days = self.stats.last_days(7);
                let peak = days.iter().map(|(_, r, s)| r + s).max().unwrap_or(1).max(1) as f32;
                let (peak_date, peak_down, peak_up) = days
                    .iter()
                    .max_by_key(|(_, r, s)| r + s)
                    .map(|(d, r, s)| (d.clone(), *r, *s))
                    .unwrap_or_default();
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 138.0), egui::Sense::hover());
                let slot = rect.width() / days.len() as f32;
                // baseline
                ui.painter().line_segment(
                    [egui::pos2(rect.min.x, rect.max.y - 18.0), egui::pos2(rect.max.x, rect.max.y - 18.0)],
                    Stroke::new(1.0_f32, pal().row_line),
                );
                for (i, (date, r, s)) in days.iter().enumerate() {
                    let total_h = (*r + *s) as f32 / peak * 106.0;
                    let down_h = *r as f32 / peak * 106.0;
                    let cx = rect.min.x + slot * i as f32 + slot / 2.0;
                    let bw = (slot * 0.5).min(42.0);
                    let base = rect.max.y - 18.0;
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(cx - bw / 2.0, base - down_h),
                            egui::pos2(cx + bw / 2.0, base),
                        ),
                        3.0, down_col());
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(cx - bw / 2.0, base - total_h),
                            egui::pos2(cx + bw / 2.0, base - down_h),
                        ),
                        3.0, up_text());
                    ui.painter().text(
                        egui::pos2(cx, base + 3.0),
                        egui::Align2::CENTER_TOP,
                        date.get(5..).unwrap_or(date.as_str()),
                        egui::FontId::proportional(10.0),
                        pal().muted);
                }
                ui.label(
                    RichText::new(format!(
                        "Peak day {}: {} down / {} up",
                        peak_date.get(5..).unwrap_or(peak_date.as_str()),
                        format_bytes(peak_down),
                        format_bytes(peak_up)
                    ))
                    .color(pal().muted)
                    .size(12.0),
                );
            });
        });
        ui.add_space(12.0);
    }

    /// The tile behind a KPI card's glyph (44 px): the
    /// concept's own treatment (measured from his concept
    /// image, 2026-11-23) — a DEEP tint of the accent with
    /// a 1 px rim a step lighter, the glyph in the full
    /// accent on top. Not the bright solid fill he
    /// rejected in v0.3.6, and not flat neutral either.
    fn kpi_tile(p: &egui::Painter, rect: egui::Rect, fill: Color32) {
        p.rect_filled(rect, 8.0, fill);
    }

    fn dashboard_body(&mut self, ui: &mut egui::Ui) {
        // ---- KPI cards (approved design, 2026-11-22;
        // the Network card joined the row as the fifth
        // card and every card's content is vertically
        // centred, 2026-11-23): a 44 px icon tile +
        // label + value; the Download / Upload
        // sparklines are gone at the user's word.
        // The five rectangles are FIXED and equal (his
        // word, 2026-11-23 16:05): a card's size never
        // follows its content — only the number inside
        // changes. The Frame shrink-wraps its content,
        // so each card first allocates an invisible
        // full-width strip that pins the Frame to the
        // column's full width; each card also clips its
        // content to its own rect and the long labels
        // truncate, so a long value or network name can
        // never widen or overflow its card. The content
        // block (tile + text) is centred in the card —
        // at the user's word (2026-11-24) the tiles sat
        // glued to the cards' left side with the rest of
        // each card empty.
        let (d_down, d_up) = self.stats.today();
        let month_total = self.cycle_month_total();
        let quota = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        let month_frac = month_total as f32 / quota as f32;
        // The Network card is the fifth KPI card now
        // (approved 2026-11-23; it lived in the page
        // header before). Same data and 20 s staleness
        // rule as the header version; clicking the card
        // forces a refresh.
        let stale = self
            .net_info_at
            .map(|t| t.elapsed() > std::time::Duration::from_secs(20))
            .unwrap_or(true);
        if stale {
            self.net_info_at = Some(Instant::now());
            spawn_net_info_refresh(&self.net_info);
        }
        let info = self.net_info.lock().ok().and_then(|g| g.clone());
        let (net_name, net_connected) = match &info {
            Some((ssid, conn)) => {
                let mut n = ssid.clone();
                if n.chars().count() > 24 {
                    n = n.chars().take(23).collect::<String>() + "\u{2026}";
                }
                (n, *conn)
            }
            None => ("Wi-Fi".to_string(), false),
        };
        let net_state_color = if net_connected { green_text() } else { pal().muted };
        let net_name_full = info
            .as_ref()
            .map(|(s, _)| s.clone())
            .unwrap_or_else(|| "Wi-Fi".to_string());
        let mut net_clicked = false;
        let mut open_monthly_edit = false;
        const KPI_H: f32 = 64.0;
        const TILE_SZ: f32 = 38.0;
        let g_col = down_col();
        let b_col = up_text();

        ui.columns(5, |cols| {
            // 1. Download
            Self::kpi_card(&mut cols[0], |ui| {
                ui.set_clip_rect(ui.max_rect());
                ui.set_min_height(KPI_H);
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 0.0), egui::Sense::hover());
                Self::kpi_row(ui, |ui| {
                    let (tile, _) = ui.allocate_exact_size(Vec2::splat(TILE_SZ), egui::Sense::hover());
                    Self::kpi_tile(ui.painter(), tile, pal().tile_blue.0);
                    paint_arrow(ui.painter(), tile.center(), g_col, true);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Download").size(12.5).color(pal().muted));
                        ui.label(
                            RichText::new(format_speed(self.snap.down_bps, self.use_bits))
                                .size(19.0)
                                .strong()
                                .color(pal().text),
                        );
                    });
                });
            });

            // 2. Upload
            Self::kpi_card(&mut cols[1], |ui| {
                ui.set_clip_rect(ui.max_rect());
                ui.set_min_height(KPI_H);
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 0.0), egui::Sense::hover());
                Self::kpi_row(ui, |ui| {
                    let (tile, _) = ui.allocate_exact_size(Vec2::splat(TILE_SZ), egui::Sense::hover());
                    Self::kpi_tile(ui.painter(), tile, pal().amber_bg);
                    paint_arrow(ui.painter(), tile.center(), b_col, false);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Upload").size(12.5).color(pal().muted));
                        ui.label(
                            RichText::new(format_speed(self.snap.up_bps, self.use_bits))
                                .size(19.0)
                                .strong()
                                .color(pal().text),
                        );
                    });
                });
            });

            // 3. Daily Usage
            Self::kpi_card(&mut cols[2], |ui| {
                ui.set_clip_rect(ui.max_rect());
                ui.set_min_height(KPI_H);
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 0.0), egui::Sense::hover());
                Self::kpi_row(ui, |ui| {
                    let (tile, _) = ui.allocate_exact_size(Vec2::splat(TILE_SZ), egui::Sense::hover());
                    Self::kpi_tile(ui.painter(), tile, pal().tile_purple.0);
                    let db_col = if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
                        PURPLE
                    } else {
                        tone("purple")
                    };
                    paint_database(ui.painter(), tile.center(), db_col);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Daily Usage").size(12.5).color(pal().muted));
                        ui.label(
                            RichText::new(format_bytes(d_down.saturating_add(d_up)))
                                .size(19.0)
                                .strong()
                                .color(pal().text),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.label(RichText::new("\u{2193}").color(g_col).size(12.0));
                            ui.label(RichText::new(format_bytes(d_down)).color(pal().nav_text).size(12.0));
                            ui.add_space(10.0);
                            ui.label(RichText::new("\u{2191}").color(b_col).size(12.0));
                            ui.label(RichText::new(format_bytes(d_up)).color(pal().nav_text).size(12.0));
                        });
                    });
                });
            });

            // 4. Monthly Usage
            Self::kpi_card(&mut cols[3], |ui| {
                ui.set_clip_rect(ui.max_rect());
                ui.set_min_height(KPI_H);
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 0.0), egui::Sense::hover());
                let row = Self::kpi_row(ui, |ui| {
                    let (tile, _) = ui.allocate_exact_size(Vec2::splat(TILE_SZ), egui::Sense::hover());
                    Self::kpi_tile(ui.painter(), tile, pal().tile_blue.0);
                    paint_calendar(ui.painter(), tile.center(), tone("yellow"));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Monthly Usage").size(12.5).color(pal().muted));
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{} / {}", format_bytes(month_total), quota_label(self.monthly_limit_gb)))
                                    .size(15.0)
                                    .strong()
                                    .color(pal().text),
                            )
                            .truncate(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let bar_color = if month_frac >= 0.9 { RED } else if month_frac >= 0.75 { AMBER } else { MID_BLUE };
                            let bw = (ui.available_width() - 36.0).max(20.0);
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(bw, 7.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 3.0, pal().bar_track);
                            let mut fill = rect;
                            fill.max.x = rect.min.x + bw * month_frac.clamp(0.0, 1.0);
                            if fill.width() > 0.5 {
                                ui.painter().rect_filled(fill, 3.0, bar_color);
                            }
                            ui.label(RichText::new(format!("{:.0}%", month_frac * 100.0)).size(12.0).color(pal().muted));
                        });
                    });
                });
                let resp = ui.interact(row.response.rect, egui::Id::new("monthly-kpi-card"), egui::Sense::click());
                if resp.clicked() {
                    open_monthly_edit = true;
                }
                resp.on_hover_text("Monthly limit \u{2014} click to edit")
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
            });

            // 5. Network
            Self::kpi_card(&mut cols[4], |ui| {
                ui.set_clip_rect(ui.max_rect());
                ui.set_min_height(KPI_H);
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 0.0), egui::Sense::hover());
                let row = Self::kpi_row(ui, |ui| {
                    let (tile, _) = ui.allocate_exact_size(Vec2::splat(TILE_SZ), egui::Sense::hover());
                    let tf = if net_connected { pal().tile_green.0 } else { pal().card_inner };
                    Self::kpi_tile(ui.painter(), tile, tf);
                    paint_wifi(ui.painter(), tile.center() + egui::vec2(0.0, 4.0), net_state_color);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.set_max_width((ui.available_width() - 20.0).max(40.0));
                        ui.label(RichText::new("Network").size(12.5).color(pal().muted));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&net_name).size(14.5).strong().color(pal().text),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&net_name_full);
                        ui.label(
                            RichText::new(if net_connected { "Connected" } else { "Not connected" })
                                .size(12.0)
                                .color(net_state_color),
                        );
                    });
                });
                let rr = row.response.rect;
                let chx = rr.max.x - 8.0;
                let chy = rr.center().y;
                let chs = Stroke::new(1.6_f32, pal().muted);
                let p = ui.painter();
                p.line_segment([egui::pos2(chx - 4.0, chy - 2.0), egui::pos2(chx, chy + 2.5)], chs);
                p.line_segment([egui::pos2(chx, chy + 2.5), egui::pos2(chx + 4.0, chy - 2.0)], chs);
                let resp = ui.interact(rr, egui::Id::new("net-kpi-card"), egui::Sense::click());
                if resp.clicked() {
                    net_clicked = true;
                }
                resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            });
        });
        if net_clicked {
            self.net_info_at = None;
        }
        ui.add_space(10.0);

        if open_monthly_edit && self.monthly_edit.is_none() {
            let gb = self.monthly_limit_gb;
            self.monthly_edit = Some(MonthlyEdit {
                limit_text: if gb >= 1024.0 {
                    let t = format!("{:.2}", gb / 1024.0);
                    t.trim_end_matches('0').trim_end_matches('.').to_string()
                } else if gb.fract() == 0.0 {
                    format!("{gb:.0}")
                } else {
                    format!("{gb:.1}")
                },
                unit_tb: gb >= 1024.0,
                cycle_text: self.cycle_day.to_string(),
            });
        }
        self.dashboard_top_cards(ui);
        ui.add_space(10.0);
        self.dashboard_apps_card(ui);
    }

    /// The Dashboard's middle row (approved design,
    /// 2026-11-22): Top Applications (Today) with a See All
    /// jump to the Applications page, beside the Daily
    /// Usage (Last 7 Days) stacked-bar chart with its GB
    /// axis and legend.
    fn dashboard_top_cards(&mut self, ui: &mut egui::Ui) {
        let total_w = ui.available_width();
        let gap = 12.0;
        let left_w = ((total_w - gap) * 0.46).max(280.0);
        let right_w = (total_w - gap - left_w).max(280.0);
        // Both middle cards are pinned to the same height
        // (the user's catch, 2026-11-24): the slots give
        // 206 pt of room (his spec, the same day) so the
        // Top list's 150 pt scroll viewport is never
        // clamped by its slot, and both card closures
        // carry the same 182 pt minimum inner height.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, 206.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    Self::card(ui, |ui| {
                        ui.set_min_height(182.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Top Applications").size(15.0).strong().color(pal().text));
                            ui.label(RichText::new("(Today)").size(12.0).color(pal().muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let r = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new("See All \u{2192}").size(12.5).color(MID_BLUE),
                                        )
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if r.clicked() {
                                    let now = ui.ctx().input(|i| i.time);
                                    self.navigate(NavTarget::Page(Page::Applications), now);
                                }
                            });
                        });
                        ui.add_space(10.0);
                        let entries = self.stats.today_apps();
                        // The list lives in a fixed-height
                        // scroll viewport (the user's call,
                        // 2026-11-23): this card's height is
                        // set by the shared middle-row slot,
                        // never by its content — extra rows
                        // scroll inside the card instead of
                        // stretching it.
                        egui::ScrollArea::vertical()
                            .id_salt("dash-top-apps")
                            .max_height(150.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if entries.is_empty() {
                                    ui.label(
                                        RichText::new("No per-app usage recorded yet today — it builds up while the measurement engine runs.")
                                            .color(pal().muted)
                                            .size(12.0),
                                    );
                                }
                                let peak = entries
                                    .iter()
                                    .take(5)
                                    .map(|t| t.2 + t.3)
                                    .max()
                                    .unwrap_or(1)
                                    .max(1) as f32;
                                let shown = entries.len().min(5);
                                for (i, e) in entries.iter().take(5).enumerate() {
                                let (key, name, down, up) = (&e.0, &e.1, e.2, e.3);
                                let total = down + up;
                                let exe = if key == "System" {
                                    String::new()
                                } else {
                                    key.clone()
                                };
                                let tex = self.app_icon(ui.ctx(), &exe);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    // 24 px icons and a LEFT-aligned
                                    // name, as in the approved design
                                    // (add_sized centred the name —
                                    // the mismatch the user flagged).
                                    // Plain horizontal, NOT
                                    // horizontal_centered: in egui
                                    // 0.29 that allocates the row the
                                    // parent's FULL remaining height
                                    // (available_size_before_wrap in
                                    // its source) and centres the row
                                    // inside it — the v0.3.1 bug that
                                    // stretched this card. The bar is
                                    // centred by painting instead.
                                    match &tex {
                                        Some(t) => {
                                            ui.add(egui::Image::new((t.id(), Vec2::splat(18.0))));
                                        }
                                        None => {
                                            ui.allocate_space(Vec2::splat(18.0));
                                        }
                                    }
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(156.0, 22.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            // Pinned to 156 pt (Inter runs wider than
                                            // Segoe UI) so short
                                            // names ("System",
                                            // "brave.exe") never shrink
                                            // the name column and every
                                            // bar starts on the same
                                            // vertical line (the user's
                                            // fix, 2026-11-24).
                                            ui.set_min_width(156.0);
                                            ui.set_max_width(156.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(name).size(13.5).color(pal().text),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                    // The concept's row division: a
                                    // fixed name zone, then a BOUNDED
                                    // bar column (max 220 px), then
                                    // the amount in its own reserved
                                    // column — the amount's 86 pt
                                    // (76 for the text + a 10 pt lane
                                    // keeping it clear of the scroll
                                    // bar) is reserved BEFORE the bar
                                    // is sized, so the bar can never
                                    // run under the amount and the
                                    // amount never hugs the card's
                                    // edge (the user's fix, 2026-11-26).
                                    let bar_w = (ui.available_width() - 12.0 - 86.0).max(40.0).min(220.0);
                                    let (region, _) =
                                        ui.allocate_exact_size(Vec2::new(bar_w, 22.0), egui::Sense::hover());
                                    let p = ui.painter();
                                    let track = egui::Rect::from_min_max(
                                        egui::pos2(region.min.x, region.center().y - 5.0),
                                        egui::pos2(region.max.x, region.center().y + 5.0),
                                    );
                                    p.rect_filled(track, 3.0, pal().bar_track);
                                    let mut fill = track;
                                    fill.max.x = track.min.x + (bar_w * total as f32 / peak).max(4.0);
                                    // One data colour for every bar (the
                                    // restyle: colour is for data, the
                                    // gradient is not).
                                    p.rect_filled(fill, 3.0, down_col());
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(86.0, 22.0),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            // The 10 pt lane goes
                                            // first so it lands on
                                            // the container's right
                                            // edge; the amount sits
                                            // against it, right-
                                            // aligned, clear of the
                                            // scroll bar.
                                            ui.allocate_space(Vec2::new(10.0, 1.0));
                                            ui.label(RichText::new(format_bytes(total)).size(12.5).color(pal().muted));
                                        },
                                    );
                                });
                                if i + 1 < shown {
                                    ui.add_space(5.0);
                                }
                            }
                            });
                    });
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 206.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    Self::card(ui, |ui| {
                        ui.set_min_height(182.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Daily Usage").size(15.0).strong().color(pal().text));
                            ui.label(RichText::new("(Last 7 Days)").size(12.0).color(pal().muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new("Upload").size(12.0).color(pal().text));
                                let (sq, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
                                ui.painter().rect_filled(sq, 2.0, up_text());
                                ui.add_space(6.0);
                                ui.label(RichText::new("Download").size(12.0).color(pal().text));
                                let (sq, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
                                ui.painter().rect_filled(sq, 2.0, down_col());
                            });
                        });
                        ui.add_space(10.0);
                        let days = self.stats.last_days(7);
                        const GB: u64 = 1024 * 1024 * 1024;
                        let peak = days.iter().map(|(_, r, s)| r + s).max().unwrap_or(0);
                        let axis_gb = [2u64, 4, 6, 8, 10, 12, 16, 20, 40, 60, 100, 200, 400]
                            .iter()
                            .copied()
                            .find(|g| g * GB >= peak)
                            .unwrap_or(400);
                        let axis = (axis_gb * GB) as f32;
                        // Plot height 136 pt (the user's
                        // spec, 2026-11-24), inside the
                        // shared 182 pt middle-row inner
                        // height both cards carry.
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 136.0),
                            egui::Sense::hover(),
                        );
                        let p = ui.painter();
                        let plot = egui::Rect::from_min_max(
                            egui::pos2(rect.min.x + 38.0, rect.min.y + 4.0),
                            egui::pos2(rect.max.x, rect.max.y - 20.0),
                        );
                        for i in 0..=4 {
                            let f = i as f32 / 4.0;
                            let y = plot.max.y - f * plot.height();
                            p.line_segment(
                                [egui::pos2(plot.min.x, y), egui::pos2(plot.max.x, y)],
                                Stroke::new(1.0_f32, pal().row_line),
                            );
                            let val = axis_gb as f32 * f;
                            let txt = if i == 0 {
                                "0".to_string()
                            } else if val == val.trunc() {
                                format!("{} GB", val as u64)
                            } else {
                                format!("{val:.1} GB")
                            };
                            p.text(
                                egui::pos2(rect.min.x + 32.0, y),
                                egui::Align2::RIGHT_CENTER,
                                txt,
                                egui::FontId::proportional(10.0),
                                pal().muted,
                            );
                        }
                        // The concept's full grid (approved
                        // 2026-11-23): a frame around the plot
                        // and a vertical division for every
                        // day column, under the bars.
                        p.rect_stroke(plot, 0.0, Stroke::new(1.0_f32, pal().row_line));
                        let slot = plot.width() / days.len() as f32;
                        for i in 1..days.len() {
                            let x = plot.min.x + slot * i as f32;
                            p.line_segment(
                                [egui::pos2(x, plot.min.y), egui::pos2(x, plot.max.y)],
                                Stroke::new(1.0_f32, pal().row_line),
                            );
                        }
                        const MON: [&str; 12] = [
                            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep",
                            "Oct", "Nov", "Dec",
                        ];
                        for (i, (date, r, s)) in days.iter().enumerate() {
                            let cx = plot.min.x + slot * i as f32 + slot / 2.0;
                            let bw = (slot * 0.62).min(54.0);
                            let down_h = *r as f32 / axis * plot.height();
                            let up_h = *s as f32 / axis * plot.height();
                            if down_h > 0.5 {
                                p.rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(cx - bw / 2.0, plot.max.y - down_h),
                                        egui::pos2(cx + bw / 2.0, plot.max.y),
                                    ),
                                    2.0,
                                    down_col(),
                                );
                            }
                            if up_h > 0.5 {
                                p.rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(cx - bw / 2.0, plot.max.y - down_h - up_h),
                                        egui::pos2(cx + bw / 2.0, plot.max.y - down_h),
                                    ),
                                    2.0,
                                    up_text(),
                                );
                            }
                            let label = match (date.get(5..7), date.get(8..10)) {
                                (Some(ms), Some(ds)) if date.len() == 10 => {
                                    let m: usize = ms.parse().unwrap_or(1);
                                    let d: u32 = ds.parse().unwrap_or(0);
                                    format!("{} {}", MON[m.saturating_sub(1).min(11)], d)
                                }
                                _ => date.clone(),
                            };
                            p.text(
                                egui::pos2(cx, rect.max.y - 15.0),
                                egui::Align2::CENTER_TOP,
                                label,
                                egui::FontId::proportional(10.5),
                                pal().muted,
                            );
                        }
                    });
                },
            );
        });
    }

    /// The Dashboard's Active Applications table (approved
    /// design, 2026-11-22): Application / Status / Download /
    /// Upload / Total / Limit Download / Limit Upload /
    /// Action — deliberately NO Rule column (the user's
    /// standing ruling). Limits are per-row dropdowns here;
    /// the shield toggles the firewall block with its apply
    /// state; the kebab carries the row's other actions.
    /// The Applications page keeps its detailed table.
    fn dashboard_apps_card(&mut self, ui: &mut egui::Ui) {
        let fw_states_snap: std::collections::HashMap<String, FwState> = self
            .fw_states
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        // Same once-per-frame snapshot for the limiting
        // engine's live view (v0.6.0): the rows paint a
        // LIMITED tag — instead of SAVED ONLY — for the exes
        // the service's engine is actually enforcing.
        let engine_snap: engine_client::EngineView = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        Self::card(ui, |ui| {
            // ---- card header: title, filter, search ----
            // The header row lives in a fixed 30 pt
            // container (the user's spec, 2026-11-24):
            // the right-to-left filter/search layout
            // inside it can no longer stretch the row
            // vertically.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 30.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Active Applications").size(15.0).strong().color(pal().text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let cur = ["All Connections", "Active only", "Idle only", "Limited Only"][self.dash_filter as usize];
                    // The filter wears the SEARCH pill's
                    // design (card-inner fill, card border,
                    // 9px corners, the same ~32px height) —
                    // the user's word: every control in this
                    // card header is one family.
                    // Painted like the row limit dropdowns
                    // (the user's spec, 2026-11-24): a 6px
                    // button with a thin stroked chevron and a
                    // popup_below_widget menu, card-inner fill
                    // and the card border — the filter now
                    // matches the table's own dropdowns instead
                    // of wearing the old ComboBox styling.
                    let btn_id = ui.make_persistent_id("dash-filter");
                    let popup_id = btn_id.with("popup");
                    let (frect, fresp) = ui.allocate_exact_size(
                        Vec2::new(148.0, 30.0),
                        egui::Sense::click(),
                    );
                    let fresp = fresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let is_open = ui.memory(|m| m.is_popup_open(popup_id));
                    let p = ui.painter();
                    let bg = if fresp.hovered() || is_open {
                        pal().dd_hover
                    } else {
                        pal().card_inner
                    };
                    p.rect_filled(frect, 6.0, bg);
                    p.rect_stroke(frect, 6.0, Stroke::new(1.0_f32, pal().border));
                    p.text(
                        egui::pos2(frect.min.x + 10.0, frect.center().y),
                        egui::Align2::LEFT_CENTER,
                        cur,
                        egui::FontId::proportional(12.5),
                        pal().text,
                    );
                    let chx = frect.max.x - 12.0;
                    let chy = frect.center().y;
                    let chs = Stroke::new(1.4_f32, pal().nav_text);
                    p.line_segment(
                        [egui::pos2(chx - 3.5, chy - 1.5), egui::pos2(chx, chy + 2.0)],
                        chs,
                    );
                    p.line_segment(
                        [egui::pos2(chx, chy + 2.0), egui::pos2(chx + 3.5, chy - 1.5)],
                        chs,
                    );
                    if fresp.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup_id));
                    }
                    egui::popup_below_widget(
                        ui,
                        popup_id,
                        &fresp,
                        egui::PopupCloseBehavior::CloseOnClick,
                        |ui| {
                            ui.set_min_width(148.0);
                            menu_item_style(ui);
                            for (idx, label) in ["All Connections", "Active only", "Idle only", "Limited Only"].iter().enumerate() {
                                let mut v = self.dash_filter;
                                if ui.selectable_value(&mut v, idx as u8, *label).changed() {
                                    self.dash_filter = v;
                                }
                            }
                        },
                    );
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(pal().card_inner)
                        .stroke(Stroke::new(1.0_f32, pal().border))
                        .rounding(6.0)
                        .inner_margin(egui::Margin::symmetric(9.0, 5.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(13.0),
                                    egui::Sense::hover(),
                                );
                                let c = egui::pos2(
                                    icon_rect.min.x + 5.5,
                                    icon_rect.center().y - 0.5,
                                );
                                let p = ui.painter();
                                p.circle_stroke(c, 4.2, Stroke::new(1.6_f32, pal().muted));
                                p.line_segment(
                                    [
                                        egui::pos2(c.x + 3.2, c.y + 3.2),
                                        egui::pos2(c.x + 6.2, c.y + 6.2),
                                    ],
                                    Stroke::new(1.6_f32, pal().muted),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.dash_search)
                                        .hint_text("Search applications...")
                                        .desired_width(150.0)
                                        .frame(false),
                                );
                                if !self.dash_search.is_empty() {
                                    if ui
                                        .add(egui::Button::new(RichText::new("\u{00d7}").size(12.0).color(pal().muted)).frame(false))
                                        .clicked()
                                    {
                                        self.dash_search.clear();
                                    }
                                }
                            });
                        });
                });
                },
            );
                },
            );
            ui.add_space(8.0);
            if !self.snap.etw_active {
                match self.snap.etw_error {
                    Some(5) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Per-app usage is off — the app itself must run as administrator.").color(pal().muted).size(12.0));
                            if ui.small_button("Restart as administrator").clicked()
                                && fluxlimiter::shell_actions::relaunch_elevated()
                            {
                                std::process::exit(0);
                            }
                        });
                    }
                    Some(code) => {
                        ui.label(
                            RichText::new(format!(
                                "Per-app usage is off — the measurement engine failed to start (Windows error {code})."
                            ))
                            .color(pal().muted)
                            .size(12.0),
                        );
                    }
                    None => {
                        ui.label(RichText::new("Per-app usage is starting\u{2026}").color(pal().muted).size(12.0));
                    }
                }
                ui.add_space(4.0);
            }

            // ---- rows, filtered + sorted (busiest first) ----
            let q = self.dash_search.to_lowercase();
            let mut apps: Vec<AppTraffic> = self
                .snap
                .apps
                .iter()
                .filter(|a| {
                    let active = a.connections > 0 || a.down_rate > 0.0 || a.up_rate > 0.0;
                    // "Limited Only" (from the user's
                    // dashboard file, approved 2026-11-23):
                    // the app has a saved limit or a block.
                    let limited = if self.dash_filter == 3 {
                        let r = self.rules.get_or_default(&app_key(a), &a.name);
                        r.limit_down_kbps.is_some() || r.limit_up_kbps.is_some() || r.blocked
                    } else {
                        false
                    };
                    (self.dash_filter == 0
                        || (self.dash_filter == 1 && active)
                        || (self.dash_filter == 2 && !active)
                        || (self.dash_filter == 3 && limited))
                        && (q.is_empty() || a.name.to_lowercase().contains(&q))
                })
                .cloned()
                .collect();
            apps.sort_by(|a, b| {
                (b.down_rate + b.up_rate)
                    .partial_cmp(&(a.down_rate + a.up_rate))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| (b.down_bytes + b.up_bytes).cmp(&(a.down_bytes + a.up_bytes)))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            // Header-click sorting (the user's word,
            // 2026-11-24): Download / Upload / Total,
            // highest first; a second click on the same
            // header reverses it. Column 0 keeps the
            // automatic busiest-first order above.
            match self.dash_sort {
                1 | 2 => {
                    let col = self.dash_sort;
                    let desc = self.dash_sort_desc;
                    apps.sort_by(|a, b| {
                        let (ka, kb) = if col == 1 {
                            (a.down_rate, b.down_rate)
                        } else {
                            (a.up_rate, b.up_rate)
                        };
                        let ord = if desc {
                            kb.partial_cmp(&ka)
                        } else {
                            ka.partial_cmp(&kb)
                        }
                        .unwrap_or(std::cmp::Ordering::Equal);
                        ord.then_with(|| {
                            (b.down_bytes + b.up_bytes).cmp(&(a.down_bytes + a.up_bytes))
                        })
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    });
                }
                3 => {
                    let desc = self.dash_sort_desc;
                    apps.sort_by(|a, b| {
                        let (ka, kb) = (
                            a.down_bytes + a.up_bytes,
                            b.down_bytes + b.up_bytes,
                        );
                        let ord = if desc { kb.cmp(&ka) } else { ka.cmp(&kb) };
                        ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    });
                }
                _ => {}
            }

            // The app whose detail panel is open in the
            // card's right-hand free space (if any).
            let panel_app: Option<AppTraffic> = self.dash_panel.as_ref().and_then(|k| {
                self.snap.apps.iter().find(|a| &app_key(a) == k).cloned()
            });
            if self.dash_panel.is_some() && panel_app.is_none() {
                self.dash_panel = None;
            }

            // ---- column geometry (header and rows share it) ----
            // The columns sit at their natural widths,
            // packed to the LEFT (the user's word,
            // 2026-11-24): the Application column no
            // longer stretches — the free space collects
            // on the right, where the detail panel opens.
            // 14 pt is held back for the rows'
            // vertical scrollbar (the user's spec,
            // 2026-11-24): the fixed columns total
            // 696 and Application takes the rest.
            let full_w = ui.available_width() - 14.0;
            let status_w = 78.0;
            let down_w = 104.0;
            let up_w = 104.0;
            let total_w = 76.0;
            let lim_w = 130.0;
            let action_w = 74.0;
            let panel_reserve = if panel_app.is_some() { 232.0 } else { 0.0 };
            let app_w = (full_w - 696.0 - panel_reserve).clamp(150.0, 260.0);
            let row_w = app_w + status_w + down_w + up_w + total_w + 2.0 * lim_w + action_w;
            let x_status = app_w;
            let x_down = x_status + status_w;
            let x_up = x_down + down_w;
            let x_total = x_up + up_w;
            let x_lim_d = x_total + total_w;
            let x_lim_u = x_lim_d + lim_w;
            let x_action = x_lim_u + lim_w;

            let body_h = (ui.available_height() - 4.0).max(190.0);
            let scroll_h = (body_h - 32.0).max(150.0);
            ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let table_area = ui.allocate_ui_with_layout(
                Vec2::new(row_w + 14.0, body_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
            // ---- column headers ----
            let (hrect, _) = ui.allocate_exact_size(Vec2::new(row_w, 30.0), egui::Sense::hover());
            {
                let p = ui.painter();
                let hy = hrect.center().y;
                let hf = egui::FontId::proportional(12.5);
                let label = |x: f32, text: &str, col: Color32| {
                    p.text(
                        egui::pos2(hrect.min.x + x, hy),
                        egui::Align2::LEFT_CENTER,
                        text,
                        hf.clone(),
                        col,
                    );
                };
                label(2.0, "Application", pal().nav_text);
                label(x_status, "Status", pal().nav_text);
                for (col, x, text) in [
                    (1u8, x_down, "Download"),
                    (2u8, x_up, "Upload"),
                    (3u8, x_total, "Total"),
                ] {
                    let active_col = self.dash_sort == col;
                    label(
                        x,
                        text,
                        if active_col { pal().text } else { pal().nav_text },
                    );
                    let tw = ui.ctx().fonts(|f| {
                        f.layout_no_wrap(text.to_string(), hf.clone(), pal().nav_text)
                            .size()
                            .x
                    });
                    let ax = hrect.min.x + x + tw + 6.0;
                    if active_col {
                        // One clear arrow, the concept's
                        // size: down = highest first.
                        let pts = if self.dash_sort_desc {
                            vec![
                                egui::pos2(ax, hy - 3.5),
                                egui::pos2(ax + 9.0, hy - 3.5),
                                egui::pos2(ax + 4.5, hy + 4.0),
                            ]
                        } else {
                            vec![
                                egui::pos2(ax, hy + 3.5),
                                egui::pos2(ax + 9.0, hy + 3.5),
                                egui::pos2(ax + 4.5, hy - 4.0),
                            ]
                        };
                        p.add(egui::Shape::convex_polygon(pts, up_text(), Stroke::NONE));
                    } else {
                        // The idle hint: a small up/down
                        // pair, muted — with real air
                        // between the two triangles (the
                        // first version sat them 1pt apart
                        // and they fused into an hourglass
                        // on the user's screen, 2026-11-24).
                        p.add(egui::Shape::convex_polygon(
                            vec![
                                egui::pos2(ax + 4.5, hy - 6.5),
                                egui::pos2(ax + 1.0, hy - 2.5),
                                egui::pos2(ax + 8.0, hy - 2.5),
                            ],
                            pal().muted,
                            Stroke::NONE,
                        ));
                        p.add(egui::Shape::convex_polygon(
                            vec![
                                egui::pos2(ax + 1.0, hy + 2.5),
                                egui::pos2(ax + 8.0, hy + 2.5),
                                egui::pos2(ax + 4.5, hy + 6.5),
                            ],
                            pal().muted,
                            Stroke::NONE,
                        ));
                    }
                    let srect = egui::Rect::from_min_size(
                        egui::pos2(hrect.min.x + x - 4.0, hrect.min.y),
                        Vec2::new(tw + 22.0, 30.0),
                    );
                    let sresp = ui.interact(
                        srect,
                        egui::Id::new(format!("dash-sort-{col}")),
                        egui::Sense::click(),
                    );
                    if sresp.clicked() {
                        if self.dash_sort == col {
                            self.dash_sort_desc = !self.dash_sort_desc;
                        } else {
                            self.dash_sort = col;
                            self.dash_sort_desc = true;
                        }
                    }
                    sresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
                label(x_lim_d, "Download limit", pal().nav_text);
                label(x_lim_u, "Upload limit", pal().nav_text);
                label(x_action, "Action", pal().nav_text);
                p.line_segment(
                    [
                        egui::pos2(hrect.min.x, hrect.max.y - 0.5),
                        egui::pos2(hrect.max.x, hrect.max.y - 0.5),
                    ],
                    Stroke::new(1.0_f32, pal().row_line),
                );
                // Vertical column dividers, as in the
                // reference table (the user's word,
                // 2026-11-24): a hairline in each column
                // gap, header and rows alike.
                for bx in [x_status, x_down, x_up, x_total, x_lim_d, x_lim_u, x_action] {
                    let vx = hrect.min.x + bx - 7.0;
                    p.line_segment(
                        [
                            egui::pos2(vx, hrect.min.y + 4.0),
                            egui::pos2(vx, hrect.max.y - 4.0),
                        ],
                        Stroke::new(1.0_f32, pal().row_line),
                    );
                }
            }

            if apps.is_empty() {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("No applications match — the list fills as apps use the network.")
                        .color(pal().muted)
                        .size(12.0),
                );
            }

            egui::ScrollArea::vertical()
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for app in &apps {
                        let key = app_key(app);
                        let has_path = !app.exe_path.is_empty();
                        let is_system_row = !has_path && app.name == "System";
                        let mut rule: Rule = self.rules.get_or_default(&key, &app.name);
                        let prev_blocked = rule.blocked;
                        let mut changed = false;
                        let active = app.connections > 0 || app.down_rate > 0.0 || app.up_rate > 0.0;
                        let tex = self.app_icon(ui.ctx(), &app.exe_path);
                        ui.push_id(&key, |ui| {
                            let (rect, tile_resp) =
                                ui.allocate_exact_size(Vec2::new(row_w, 34.0), egui::Sense::click());
                            let p = ui.painter().clone();
                            let cy = rect.center().y;
                            if rule.blocked {
                                p.rect_filled(
                                    rect,
                                    0.0,
                                    Color32::from_rgba_unmultiplied(239, 91, 91, 20),
                                );
                            } else if self.dash_panel.as_deref() == Some(key.as_str()) {
                                p.rect_filled(rect, 0.0, pal().dd_hover);
                            } else if tile_resp.hovered() {
                                p.rect_filled(rect, 0.0, pal().card_inner);
                            }
                            // Vertical column dividers (the
                            // reference table's grid, the
                            // user's word, 2026-11-24): one
                            // hairline in each column gap,
                            // matching the header's.
                            for bx in [x_status, x_down, x_up, x_total, x_lim_d, x_lim_u, x_action] {
                                let vx = rect.min.x + bx - 7.0;
                                p.line_segment(
                                    [
                                        egui::pos2(vx, rect.min.y),
                                        egui::pos2(vx, rect.max.y),
                                    ],
                                    Stroke::new(1.0_f32, pal().row_line),
                                );
                            }
                            // icon + name (name clips before the BLOCKED badge)
                            if let Some(t) = &tex {
                                p.image(
                                    t.id(),
                                    egui::Rect::from_min_size(
                                        egui::pos2(rect.min.x + 4.0, cy - 9.0),
                                        Vec2::splat(18.0),
                                    ),
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    Color32::WHITE,
                                );
                            }
                            let badge_w = if rule.blocked {
                                ui.ctx().fonts(|f| {
                                    f.layout_no_wrap(
                                        "BLOCKED".to_string(),
                                        egui::FontId::proportional(9.0),
                                        danger_text(),
                                    )
                                    .size()
                                    .x
                                }) + 12.0
                            } else {
                                0.0
                            };
                            let name_clip = egui::Rect::from_min_max(
                                rect.min,
                                egui::pos2(
                                    rect.min.x + app_w - badge_w - if rule.blocked { 8.0 } else { 4.0 },
                                    rect.max.y,
                                ),
                            );
                            p.with_clip_rect(name_clip).text(
                                egui::pos2(rect.min.x + 28.0, cy),
                                egui::Align2::LEFT_CENTER,
                                &app.name,
                                egui::FontId::proportional(13.5),
                                pal().text,
                            );
                            // A name too long for its
                            // column dissolves into the
                            // row over its last 28 pt
                            // instead of ending in a hard
                            // mid-letter cut (the user's
                            // ask, 2026-11-26).
                            let name_w = ui.ctx().fonts(|f| {
                                f.layout_no_wrap(
                                    app.name.clone(),
                                    egui::FontId::proportional(13.5),
                                    pal().text,
                                )
                                .size()
                                .x
                            });
                            // The name starts 28 pt into
                            // the clip (the icon zone), so
                            // the trigger compares its END
                            // against the clip's end —
                            // comparing widths alone let
                            // names overflow by up to the
                            // icon zone with no fade at all
                            // (MicrosoftStartFeedProvider.exe
                            // on-device, 2026-11-26).
                            if rect.min.x + 28.0 + name_w > name_clip.max.x {
                                let row_bg = if rule.blocked {
                                    blend_over(
                                        Color32::from_rgba_unmultiplied(239, 91, 91, 20),
                                        pal().card,
                                    )
                                } else if self.dash_panel.as_deref() == Some(key.as_str()) {
                                    pal().dd_hover
                                } else if tile_resp.hovered() {
                                    pal().card_inner
                                } else {
                                    pal().card
                                };
                                fade_right_edge(
                                    &p,
                                    egui::Rect::from_min_max(
                                        egui::pos2(name_clip.max.x - 28.0, rect.min.y),
                                        egui::pos2(name_clip.max.x, rect.max.y),
                                    ),
                                    row_bg,
                                );
                            }
                            if rule.blocked {
                                let br = egui::Rect::from_min_size(
                                    egui::pos2(rect.min.x + app_w - badge_w - 2.0, cy - 7.5),
                                    Vec2::new(badge_w, 15.0),
                                );
                                p.rect_filled(br, 5.0, danger_bg());
                                p.rect_stroke(br, 5.0, Stroke::new(1.0_f32, danger_line()));
                                p.text(
                                    br.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "BLOCKED",
                                    egui::FontId::proportional(9.0),
                                    danger_text(),
                                );
                            }
                            // status
                            let sx = rect.min.x + x_status;
                            p.circle_filled(
                                egui::pos2(sx + 4.0, cy),
                                3.5,
                                if active { GREEN } else { tone("muted") },
                            );
                            p.text(
                                egui::pos2(sx + 14.0, cy),
                                egui::Align2::LEFT_CENTER,
                                if active { "Active" } else { "Idle" },
                                egui::FontId::proportional(12.5),
                                if active { pal().text } else { pal().muted },
                            );
                            // rates + total — while the
                            // measurement engine is off,
                            // a rate cell shows "—" rather
                            // than a flat zero that reads
                            // as measured (the totals keep
                            // showing the day's stored
                            // figures, which are real).
                            let cell = egui::FontId::proportional(13.5);
                            let dash = "\u{2014}".to_string();
                            p.text(
                                egui::pos2(rect.min.x + x_down, cy),
                                egui::Align2::LEFT_CENTER,
                                if self.snap.etw_active {
                                    format_speed(app.down_rate, self.use_bits)
                                } else {
                                    dash.clone()
                                },
                                cell.clone(),
                                if app.down_rate > 0.0 { down_col() } else { pal().muted },
                            );
                            p.text(
                                egui::pos2(rect.min.x + x_up, cy),
                                egui::Align2::LEFT_CENTER,
                                if self.snap.etw_active {
                                    format_speed(app.up_rate, self.use_bits)
                                } else {
                                    dash.clone()
                                },
                                cell.clone(),
                                if app.up_rate > 0.0 { up_text() } else { pal().muted },
                            );
                            p.text(
                                egui::pos2(rect.min.x + x_total, cy),
                                egui::Align2::LEFT_CENTER,
                                if !self.snap.etw_active && app.down_bytes + app.up_bytes == 0 {
                                    dash
                                } else {
                                    format_bytes(app.down_bytes.saturating_add(app.up_bytes))
                                },
                                cell.clone(),
                                pal().nav_text,
                            );
                            // limit dropdowns (path rows only)
                            if has_path {
                                for is_down in [true, false] {
                                    let lx = rect.min.x + if is_down { x_lim_d } else { x_lim_u };
                                    let cur = if is_down {
                                        rule.limit_down_kbps
                                    } else {
                                        rule.limit_up_kbps
                                    };
                                    let mut label = limit_label(cur);
                                    let crect = egui::Rect::from_min_size(
                                        egui::pos2(lx, cy - 12.0),
                                        Vec2::new(116.0, 24.0),
                                    );
                                    let btn_id = ui.make_persistent_id(format!(
                                        "dash-lim-{key}-{is_down}"
                                    ));
                                    let popup_id = btn_id.with("popup");
                                    let bresp = ui
                                        .interact(crect, btn_id, egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let is_open = ui.memory(|m| m.is_popup_open(popup_id));
                                    let lim_stroke = if cur.is_some() {
                                        warn_line()
                                    } else {
                                        pal().border
                                    };
                                    let bg = if bresp.hovered() || is_open {
                                        pal().dd_hover
                                    } else {
                                        pal().card_inner
                                    };
                                    p.rect_filled(crect, 6.0, bg);
                                    p.rect_stroke(crect, 6.0, Stroke::new(1.0_f32, lim_stroke));
                                    p.text(
                                        egui::pos2(crect.min.x + 10.0, crect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &label,
                                        egui::FontId::proportional(12.5),
                                        pal().text,
                                    );
                                    // Crisp thin stroked chevron (matches reference column,
                                    // never flips upside-down on lower rows).
                                    let chx = crect.max.x - 12.0;
                                    let chy = crect.center().y;
                                    let chs = Stroke::new(1.4_f32, pal().nav_text);
                                    p.line_segment(
                                        [egui::pos2(chx - 3.5, chy - 1.5), egui::pos2(chx, chy + 2.0)],
                                        chs,
                                    );
                                    p.line_segment(
                                        [egui::pos2(chx, chy + 2.0), egui::pos2(chx + 3.5, chy - 1.5)],
                                        chs,
                                    );
                                    if bresp.clicked() {
                                        ui.memory_mut(|m| m.toggle_popup(popup_id));
                                    }
                                    egui::popup_below_widget(
                                        ui,
                                        popup_id,
                                        &bresp,
                                        egui::PopupCloseBehavior::CloseOnClick,
                                        |ui| {
                                            ui.set_min_width(116.0);
                                            menu_item_style(ui);
                                            for preset in LIMIT_PRESETS_KBPS {
                                                if ui
                                                    .selectable_value(
                                                        &mut label,
                                                        preset.to_string(),
                                                        preset,
                                                    )
                                                    .changed()
                                                {
                                                    let v = parse_limit_kbps(&label);
                                                    if is_down {
                                                        rule.limit_down_kbps = v;
                                                    } else {
                                                        rule.limit_up_kbps = v;
                                                    }
                                                    changed = true;
                                                }
                                            }
                                        },
                                    );
                                }
                            } else {
                                for lx in [x_lim_d, x_lim_u] {
                                    p.text(
                                        egui::pos2(rect.min.x + lx, cy),
                                        egui::Align2::LEFT_CENTER,
                                        "\u{2014}",
                                        cell.clone(),
                                        pal().muted,
                                    );
                                }
                            }
                            // actions: shield (block toggle) + kebab menu
                            let ax = rect.min.x + x_action;
                            if has_path || is_system_row {
                                let srect = egui::Rect::from_min_size(
                                    egui::pos2(ax + 2.0, cy - 11.0),
                                    Vec2::splat(22.0),
                                );
                                let sresp = ui.interact(
                                    srect,
                                    egui::Id::new(format!("dash-shield-{key}")),
                                    egui::Sense::click(),
                                );
                                paint_shield(&p, srect, rule.blocked, sresp.hovered());
                                match fw_states_snap.get(&rule.exe_path) {
                                    Some(FwState::Pending) => {
                                        p.circle_filled(
                                            egui::pos2(srect.min.x + 3.0, srect.min.y + 3.0),
                                            2.5,
                                            warn_text(),
                                        );
                                    }
                                    Some(FwState::Failed) => {
                                        p.circle_filled(
                                            egui::pos2(srect.min.x + 3.0, srect.min.y + 3.0),
                                            2.5,
                                            danger_text(),
                                        );
                                    }
                                    Some(FwState::Applied) if rule.blocked => {
                                        p.text(
                                            egui::pos2(srect.min.x + 1.0, srect.min.y + 1.0),
                                            egui::Align2::LEFT_TOP,
                                            "\u{2713}",
                                            egui::FontId::proportional(9.0),
                                            ok_text(),
                                        );
                                    }
                                    _ => {}
                                }
                                if sresp.clicked() {
                                    rule.blocked = !rule.blocked;
                                    changed = true;
                                }
                                sresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                            }
                            if has_path {
                                let krect = egui::Rect::from_min_size(
                                    egui::pos2(ax + 32.0, cy - 11.0),
                                    Vec2::splat(22.0),
                                );
                                let mut kui = ui.child_ui(
                                    krect,
                                    egui::Layout::top_down(egui::Align::Center),
                                    None,
                                );
                                kui.style_mut().visuals.widgets.inactive.weak_bg_fill =
                                    Color32::TRANSPARENT;
                                kui.style_mut().visuals.widgets.inactive.bg_stroke =
                                    Stroke::NONE;
                                kui.style_mut().visuals.widgets.hovered.weak_bg_fill = cap_fill();
                                kui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::NONE;
                                kui.style_mut().spacing.interact_size = Vec2::new(22.0, 22.0);
                                let mut open_quick = false;
                                let mut toggle_block = false;
                                let kresp = kui.menu_button("", |ui| {
                                        menu_item_style(ui);
                                        ui.set_min_width(190.0);
                                        if ui.button("Set limit...").clicked() {
                                            open_quick = true;
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(
                                                fluxlimiter::shell_actions::AVAILABLE,
                                                egui::Button::new("Open file location"),
                                            )
                                            .clicked()
                                        {
                                            fluxlimiter::shell_actions::open_file_location(
                                                &app.exe_path,
                                            );
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add_enabled(
                                                fluxlimiter::shell_actions::AVAILABLE,
                                                egui::Button::new("Properties"),
                                            )
                                            .clicked()
                                        {
                                            fluxlimiter::shell_actions::file_properties(
                                                &app.exe_path,
                                            );
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy path").clicked() {
                                            ui.ctx().copy_text(app.exe_path.clone());
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(if rule.blocked { "Unblock" } else { "Block" })
                                            .clicked()
                                        {
                                            toggle_block = true;
                                            ui.close_menu();
                                        }
                                });
                                // The kebab is painted dots, not the
                                // U+22EE glyph — on the user's
                                // system it renders as an empty box.
                                let kr = kresp.response.rect;
                                let kc = if kresp.response.hovered() { pal().text } else { pal().muted };
                                for dy in [-6.0_f32, 0.0, 6.0] {
                                    kui.painter().circle_filled(
                                        egui::pos2(kr.center().x, kr.center().y + dy),
                                        1.9,
                                        kc,
                                    );
                                }
                                if open_quick {
                                    self.quick_limit = Some(QuickLimit::from_rule(&rule));
                                }
                                if toggle_block {
                                    rule.blocked = !rule.blocked;
                                    changed = true;
                                }
                            }
                            // row divider
                            p.line_segment(
                                [
                                    egui::pos2(rect.min.x, rect.max.y - 0.5),
                                    egui::pos2(rect.max.x, rect.max.y - 0.5),
                                ],
                                Stroke::new(1.0_f32, pal().row_line),
                            );
                            // Right-click menu as before; a
                            // plain click now opens the app's
                            // detail panel in the card's
                            // right-hand free space (the
                            // user's word, 2026-11-24) instead
                            // of jumping to the Applications
                            // page. Clicking the open row
                            // again closes the panel.
                            app_context_menu(
                                &tile_resp,
                                app,
                                &mut self.rules,
                                &self.fw_result,
                                &self.fw_states,
                                &mut self.quick_limit,
                            );
                            if tile_resp.clicked() {
                                if self.dash_panel.as_deref() == Some(key.as_str()) {
                                    self.dash_panel = None;
                                } else {
                                    self.dash_panel = Some(key.clone());
                                }
                            }
                        });
                        if changed {
                            let now_blocked = rule.blocked;
                            let fw_target = rule.exe_path.clone();
                            self.rules.set(rule);
                            if now_blocked != prev_blocked {
                                queue_firewall(
                                    &self.fw_result,
                                    &self.fw_states,
                                    &fw_target,
                                    &app.name,
                                    now_blocked,
                                );
                            }
                        }
                    }
                });
                },
            );
            // Docked side detail panel inside the card's right-hand
            // free space: aligned with the table header, clipped to
            // body_h so it never covers the Search bar or overflows
            // the card's bottom border.
            if let Some(papp) = &panel_app {
                let papp = papp.clone();
                // Gemini #7 (owner's choice, 2026-11-24): a 1 px
                // vertical rule in the seam between the table and
                // the framed panel, in the card's border colour.
                {
                    let sx = table_area.response.rect.max.x + 7.0;
                    ui.painter().line_segment(
                        [
                            egui::pos2(sx, table_area.response.rect.min.y),
                            egui::pos2(sx, table_area.response.rect.max.y),
                        ],
                        Stroke::new(1.0_f32, pal().border),
                    );
                }
                let panel_w = ui.available_width().clamp(200.0, 260.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(panel_w, body_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.dash_panel_ui(ui, &papp, &fw_states_snap, &engine_snap, panel_w, body_h);
                    },
                );
            }
            });
        });
    }

    /// The dashboard table's detail panel: the clicked
    /// app's identity, live rates and totals, its saved
    /// limits read-only, and the Block toggle — the same
    /// facts the Applications page panel shows, in the
    /// compact form the user approved (2026-11-24).
    fn dash_panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        app: &AppTraffic,
        fw_states_snap: &std::collections::HashMap<String, FwState>,
        engine_snap: &engine_client::EngineView,
        panel_w: f32,
        body_h: f32,
    ) {
        let key = app_key(app);
        let mut rule: Rule = self.rules.get_or_default(&key, &app.name);
        let active = app.connections > 0 || app.down_rate > 0.0 || app.up_rate > 0.0;
        let tex = self.app_icon(ui.ctx(), &app.exe_path);
        egui::Frame::none()
            .fill(pal().card_inner)
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .inner_margin(egui::Margin::same(10.0))
            .show(ui, |ui| {
                let inner_w = (panel_w - 22.0).max(176.0);
                ui.set_width(inner_w);
                // Fill the docked slot (v0.5.1): without a
                // definite height the inner rows ScrollArea
                // measured itself against a shrink-wrapping
                // parent and collapsed \u{2014} on-device the
                // panel showed only Total/Limits, its first
                // four rows scrolled out of sight.
                ui.set_min_height((body_h - 20.0).max(140.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("\u{00d7}").size(13.5).color(pal().muted),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.dash_panel = None;
                    }
                });
                ui.vertical_centered(|ui| {
                    if let Some(t) = &tex {
                        let (irect, _) =
                            ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                        ui.painter().image(
                            t.id(),
                            irect,
                            egui::Rect::from_min_max(
                                egui::pos2(0.0, 0.0),
                                egui::pos2(1.0, 1.0),
                            ),
                            Color32::WHITE,
                        );
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&app.name).size(15.0).strong().color(pal().text),
                        )
                        .truncate(),
                    );
                    if !app.exe_path.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&app.exe_path).size(12.0).color(pal().muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text(app.exe_path.clone());
                    }
                });
                ui.add_space(6.0);
                let dash = "\u{2014}".to_string();
                let rows: [(&str, String, Color32); 7] = [
                    (
                        "Status",
                        if active { "Active".to_string() } else { "Idle".to_string() },
                        if active { pal().text } else { pal().muted },
                    ),
                    ("Connections", app.connections.to_string(), pal().text),
                    (
                        "Download",
                        if self.snap.etw_active {
                            format_speed(app.down_rate, self.use_bits)
                        } else {
                            dash.clone()
                        },
                        if app.down_rate > 0.0 { down_col() } else { pal().muted },
                    ),
                    (
                        "Upload",
                        if self.snap.etw_active {
                            format_speed(app.up_rate, self.use_bits)
                        } else {
                            dash.clone()
                        },
                        if app.up_rate > 0.0 { up_text() } else { pal().muted },
                    ),
                    (
                        "Total",
                        format_bytes(app.down_bytes.saturating_add(app.up_bytes)),
                        pal().nav_text,
                    ),
                    (
                        "Limit Download",
                        if app.exe_path.is_empty() {
                            dash.clone()
                        } else {
                            limit_label(rule.limit_down_kbps)
                        },
                        pal().text,
                    ),
                    (
                        "Limit Upload",
                        if app.exe_path.is_empty() {
                            dash
                        } else {
                            limit_label(rule.limit_up_kbps)
                        },
                        pal().text,
                    ),
                ];
                // The detail rows scroll INSIDE the panel;
                // the header above and the actions below
                // stay fixed, so the Block button can never
                // be pushed out of the window again (the
                // spec file's panel section, 2026-11-25).
                // The viewport is what the slot leaves after
                // the actions block \u{2014} measured from the
                // live layout, not a constant (v0.5.1).
                let fw_line = match fw_states_snap.get(&rule.exe_path) {
                    Some(FwState::Pending) | Some(FwState::Failed) => true,
                    Some(FwState::Applied) => rule.blocked,
                    None => false,
                };
                let has_limits =
                    rule.limit_down_kbps.is_some() || rule.limit_up_kbps.is_some();
                let actions_h = 28.0
                    + if fw_line { 26.0 } else { 0.0 }
                    + if has_limits { 34.0 } else { 0.0 }
                    + if has_limits || rule.blocked { 56.0 } else { 0.0 };
                let rows_h = (ui.available_height() - actions_h - 4.0).max(50.0);
                egui::ScrollArea::vertical()
                    .id_salt("dash-panel-rows")
                    .max_height(rows_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        for (label, value, vcol) in rows {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(label).size(12.5).color(pal().muted));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(RichText::new(value).size(13.5).color(vcol));
                                    },
                                );
                            });
                            ui.add_space(1.0);
                        }
                        // Engine state for this app (v0.6.0):
                        // the live shaped rates the service's
                        // engine reports while it enforces this
                        // app's limits — or a plain statement
                        // that saved limits are not being
                        // enforced right now.
                        if !app.exe_path.is_empty() {
                            let live = engine_snap
                                .apps
                                .get(&app.exe_path.to_lowercase());
                            match live {
                                Some(l) => {
                                    let erows: [(&str, String, Color32); 3] = [
                                        (
                                            "Engine down",
                                            format_speed(l.down_rate_kbps * 1024.0, self.use_bits),
                                            if l.down_rate_kbps > 0.0 { down_col() } else { pal().muted },
                                        ),
                                        (
                                            "Engine up",
                                            format_speed(l.up_rate_kbps * 1024.0, self.use_bits),
                                            if l.up_rate_kbps > 0.0 { up_text() } else { pal().muted },
                                        ),
                                        (
                                            "Engine queue",
                                            format!(
                                                "{} queued \u{00b7} {} dropped",
                                                l.queued, l.dropped
                                            ),
                                            pal().nav_text,
                                        ),
                                    ];
                                    for (label, value, vcol) in erows {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(label).size(12.5).color(pal().muted));
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(RichText::new(value).size(13.5).color(vcol));
                                                },
                                            );
                                        });
                                        ui.add_space(1.0);
                                    }
                                }
                                None if has_limits => {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Engine").size(12.5).color(pal().muted));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(if engine_snap.connected {
                                                        "Not enforcing"
                                                    } else {
                                                        "Engine offline"
                                                    })
                                                    .size(13.5)
                                                    .color(warn_text()),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(1.0);
                                }
                                None => {}
                            }
                        }
                    });
                ui.add_space(4.0);
                // Block / Unblock, the panel's one action —
                // the same firewall toggle as the row's
                // shield, in the mockup's rose capsule.
                ui.scope(|ui| {
                    let v = &mut ui.style_mut().visuals;
                    v.widgets.inactive.bg_fill = danger_bg();
                    v.widgets.inactive.weak_bg_fill = danger_bg();
                    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, danger_line());
                    v.widgets.inactive.rounding = egui::Rounding::same(9.0);
                    v.widgets.hovered.bg_fill = danger_bg();
                    v.widgets.hovered.weak_bg_fill = danger_bg();
                    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, danger_line());
                    v.widgets.hovered.rounding = egui::Rounding::same(9.0);
                    ui.style_mut().spacing.button_padding = egui::vec2(8.0, 4.0);
                    if ui
                        .add_sized(
                            [inner_w, 28.0],
                            egui::Button::new(
                                RichText::new(if rule.blocked { "Unblock" } else { "Block" })
                                    .size(13.5)
                                    .color(danger_text()),
                            ),
                        )
                        .clicked()
                    {
                        let prev = rule.blocked;
                        rule.blocked = !prev;
                        let target = rule.exe_path.clone();
                        self.rules.set(rule.clone());
                        queue_firewall(
                            &self.fw_result,
                            &self.fw_states,
                            &target,
                            &app.name,
                            !prev,
                        );
                    }
                });
                match fw_states_snap.get(&rule.exe_path) {
                    Some(FwState::Pending) => {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Applying firewall rule\u{2026}")
                                .size(12.0)
                                .color(warn_text()),
                        );
                    }
                    Some(FwState::Failed) => {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Firewall rule failed")
                                .size(12.0)
                                .color(danger_text()),
                        );
                    }
                    Some(FwState::Applied) if rule.blocked => {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Block confirmed")
                                .size(12.0)
                                .color(ok_text()),
                        );
                    }
                    _ => {}
                }
                if rule.limit_down_kbps.is_some() || rule.limit_up_kbps.is_some() {
                    ui.add_space(8.0);
                    if ui
                        .add_sized(
                            [inner_w, 26.0],
                            egui::Button::new(
                                RichText::new("Remove limits").size(12.5).color(pal().text),
                            )
                            .fill(pal().card_inner)
                            .stroke(Stroke::new(1.0_f32, pal().border))
                            .rounding(6.0),
                        )
                        .clicked()
                    {
                        rule.limit_down_kbps = None;
                        rule.limit_up_kbps = None;
                        self.rules.set(rule.clone());
                    }
                }
                if rule.limit_down_kbps.is_some()
                    || rule.limit_up_kbps.is_some()
                    || rule.blocked
                {
                    ui.add_space(10.0);
                    let (note, note_warn) = self.limit_notice(rule.limit_down_kbps.is_some() || rule.limit_up_kbps.is_some());
                    egui::Frame::none()
                        .fill(if note_warn { warn_bg() } else { pal().card_inner })
                        .stroke(Stroke::new(1.0_f32, if note_warn { warn_line() } else { pal().border }))
                        .rounding(9.0)
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width((inner_w - 20.0).max(140.0));
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(note)
                                    .size(12.0)
                                    .color(if note_warn { warn_text() } else { pal().muted }),
                                );
                            });
                        });
                }
            });
    }

    /// The Active Applications card (search + table), shared by
    /// the Dashboard and the Applications page.
    fn apps_table_card(&mut self, ui: &mut egui::Ui) {
        // Snapshot of the per-app firewall states, taken
        // once per frame so the rows can paint their state
        // markers without re-locking per row.
        let fw_states_snap: std::collections::HashMap<String, FwState> = self
            .fw_states
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        // Same once-per-frame snapshot for the limiting
        // engine's live view (v0.6.0): the rows paint a
        // LIMITED tag — instead of SAVED ONLY — for the exes
        // the service's engine is actually enforcing.
        let engine_snap: engine_client::EngineView = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        // The selected row's detail panel sits beside the
        // table and exists only while a row is selected;
        // without a selection the table takes the full width.
        let selected: Option<AppTraffic> = self.selected_app.as_ref().and_then(|key| {
            self.snap.apps.iter().find(|a| &app_key(a) == key).cloned()
        });
        let total_w = ui.available_width();
        let table_w = if selected.is_some() {
            (total_w - 308.0).max(640.0)
        } else {
            total_w
        };
        let avail_h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(table_w, avail_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
        // ---- active applications table ----
        Self::card(ui, |ui| {
            // The card's header row lives in a fixed 30 pt
            // container (the user's spec, 2026-11-24): the
            // right-to-left search layout inside it can no
            // longer stretch the row vertically.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 30.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                ui.label(RichText::new("Active Applications").size(15.0).strong().color(pal().text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The search box is a framed pill with a
                    // drawn magnifier, not a bare text field.
                    egui::Frame::none()
                        .fill(pal().card_inner)
                        .stroke(Stroke::new(1.0_f32, pal().border))
                        .rounding(9.0)
                        .inner_margin(egui::Margin::symmetric(9.0, 3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(13.0),
                                    egui::Sense::hover(),
                                );
                                let c = egui::pos2(
                                    icon_rect.min.x + 5.5,
                                    icon_rect.center().y - 0.5,
                                );
                                let p = ui.painter();
                                p.circle_stroke(c, 4.2, Stroke::new(1.6_f32, pal().muted));
                                p.line_segment(
                                    [
                                        egui::pos2(c.x + 3.2, c.y + 3.2),
                                        egui::pos2(c.x + 6.2, c.y + 6.2),
                                    ],
                                    Stroke::new(1.6_f32, pal().muted),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search)
                                        .hint_text("Search applications...")
                                        .desired_width(180.0)
                                        .frame(false),
                                );
                                if !self.search.is_empty() {
                                    if ui
                                        .add(egui::Button::new(RichText::new("\u{00d7}").size(12.0).color(pal().muted)).frame(false))
                                        .clicked()
                                    {
                                        self.search.clear();
                                    }
                                }
                            });
                        });
                });
            });
            ui.add_space(8.0);
            if !self.snap.etw_active {
                match self.snap.etw_error {
                    // Access denied: the app process itself is
                    // not elevated. (Approving the firewall UAC
                    // prompt elevates netsh only, never the app.)
                    Some(5) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Per-app usage is off — the app itself must run as administrator.").color(pal().muted).size(12.0));
                            if ui.small_button("Restart as administrator").clicked()
                                && fluxlimiter::shell_actions::relaunch_elevated()
                            {
                                std::process::exit(0);
                            }
                        });
                    }
                    Some(code) => {
                        ui.label(
                            RichText::new(format!(
                                "Per-app usage is off — the measurement engine failed to start (Windows error {code})."
                            ))
                            .color(pal().muted)
                            .size(12.0),
                        );
                    }
                    None => {
                        ui.label(RichText::new("Per-app usage is starting…").color(pal().muted).size(12.0));
                    }
                }
                ui.add_space(4.0);
            }
            // column headers — APPLICATION, STATUS,
            // DOWNLOAD and UPLOAD are clickable sort headers:
            // clicking selects the column (numbers start
            // high-to-low, names low-to-high), clicking the
            // active one flips its direction.
            let mut new_sort: Option<(SortCol, bool)> = None;
            // The header is built from the SAME column
            // widths as the painted rows, zone by zone,
            // with zero item spacing — the previous header
            // was its own widget layout (with the layout's
            // default spacing between its cells) and
            // visibly drifted away from the columns under
            // it. Each label is painted at its zone's left
            // edge; sortable columns get a click sense on
            // their zone (numbers start high-to-low, names
            // low-to-high; clicking the active one flips).
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(10.0);
                for (width, label, col) in [
                    (178.0, "APPLICATION", Some(SortCol::Name)),
                    (68.0, "TYPE", None),
                    (74.0, "STATUS", Some(SortCol::Connections)),
                    (174.0, "DOWNLOAD (RATE \u{00b7} TOTAL)", Some(SortCol::Down)),
                    (174.0, "UPLOAD (RATE \u{00b7} TOTAL)", Some(SortCol::Up)),
                    (204.0, "DOWNLOAD / UPLOAD LIMIT (KB/s)", None),
                    (64.0, "ACTION", None),
                ] {
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(width, 16.0),
                        if col.is_some() {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    let active = col.is_some() && self.sort_col == col;
                    let text = if active {
                        format!("{} {}", label, if self.sort_asc { "\u{25b2}" } else { "\u{25bc}" })
                    } else {
                        label.to_string()
                    };
                    ui.painter().text(
                        rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        text,
                        egui::FontId::proportional(10.0),
                        if active { pal().text } else { pal().muted },
                    );
                    if let Some(c) = col {
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            new_sort = Some(if self.sort_col == Some(c) {
                                (c, !self.sort_asc)
                            } else {
                                (c, c == SortCol::Name)
                            });
                        }
                    }
                }
            });
            if let Some((col, asc)) = new_sort {
                self.sort_col = Some(col);
                self.sort_asc = asc;
            }
            let header_bottom = ui.cursor().min.y;
            let full = ui.available_rect_before_wrap();
            ui.painter().line_segment(
                [egui::pos2(full.min.x, header_bottom + 2.0), egui::pos2(full.max.x, header_bottom + 2.0)],
                Stroke::new(1.0_f32, pal().row_line),
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let query = self.search.to_lowercase();
                let mut apps: Vec<_> = self.snap.apps.iter()
                    .filter(|a| query.is_empty() || a.name.to_lowercase().contains(&query))
                    .filter(|a| self.app_passes_sidebar_filter(a))
                    .cloned()
                    .collect();
                // Header-click sorting: DOWN/UP sort by
                // their cumulative totals (the stable,
                // meaningful figure), names alphabetically,
                // connections by count.
                if let Some(col) = self.sort_col {
                    let asc = self.sort_asc;
                    let directed = |o: std::cmp::Ordering| if asc { o } else { o.reverse() };
                    match col {
                        SortCol::Name => apps.sort_by(|a, b| {
                            directed(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                        }),
                        SortCol::Connections => {
                            apps.sort_by(|a, b| directed(a.connections.cmp(&b.connections)))
                        }
                        SortCol::Down => {
                            apps.sort_by(|a, b| directed(a.down_bytes.cmp(&b.down_bytes)))
                        }
                        SortCol::Up => {
                            apps.sort_by(|a, b| directed(a.up_bytes.cmp(&b.up_bytes)))
                        }
                    }
                }
                if apps.is_empty() {
                    ui.label(RichText::new("No applications with active connections.").color(pal().muted));
                }
                let row_count = apps.len();
                for (row_idx, app) in apps.into_iter().enumerate() {
                    let has_path = !app.exe_path.is_empty();
                    // The pid-4 "System" row has no file path,
                    // but Windows Firewall names that process
                    // literally "System" (the documented
                    // ApplicationName for it), so its rule lives
                    // under that key and Block works for it too.
                    let is_system_row = !has_path && app.name == "System";
                    let rule_key = if is_system_row {
                        "System".to_string()
                    } else {
                        app.exe_path.clone()
                    };
                    let mut rule: Rule = self.rules.get_or_default(&rule_key, &app.name);
                    let prev_blocked = rule.blocked;
                    let mut changed = false;
                    let mut tile_resp_out: Option<egui::Response> = None;
                    let mut tile_rect_out: Option<egui::Rect> = None;
                    let is_selected =
                        self.selected_app.as_deref() == Some(app_key(&app).as_str());
                    // Stable per-row id scope: without it, egui's
                    // auto ids in a loop can collide/shift as the
                    // app list changes, and a click can land on
                    // the wrong row (or several).
                    let tex = self.app_icon(ui.ctx(), &app.exe_path);
                    let row_id = if has_path {
                        app.exe_path.clone()
                    } else {
                        format!("name:{}", app.name)
                    };
                    ui.push_id(&row_id, |ui| {
                    // The row is PAINTED, not laid out with
                    // widgets — rebuilt from scratch at the
                    // user's order after the widget-cell
                    // version scattered values around their
                    // cells (add_sized centres its widget)
                    // and the tiles read as stripes. Here
                    // every column has a fixed x computed
                    // from the tile's left edge and every
                    // text is drawn at that x, so the grid
                    // geometry is identical on every frame
                    // and in both themes. The only real
                    // widget is the Block button, placed
                    // with ui.put at its column rect.
                    let (tile, tile_resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 32.0),
                        egui::Sense::click(),
                    );
                    tile_resp_out = Some(tile_resp);
                    tile_rect_out = Some(tile);
                    let tile_hovered = ui.rect_contains_pointer(tile);
                    let tile_fill = if rule.blocked {
                        Color32::from_rgba_unmultiplied(239, 91, 91, 20)
                    } else if is_selected {
                        pal().nav_sel
                    } else if tile_hovered {
                        pal().dd_hover
                    } else {
                        pal().tile
                    };
                    let p = ui.painter().clone().with_clip_rect(tile);
                    p.rect_filled(tile, 12.0, tile_fill);
                    // No outline on any tile, selected
                    // included: rows are areas, not
                    // capsules — the fill alone (rose-
                    // tinted when blocked, the selection
                    // tint when selected) separates and
                    // marks them.
                    // Column geometry from the tile's left
                    // edge (10px inset, the user's spec,
                    // 2026-11-24): application 178 (icon
                    // zone 26 + name zone 152), type 68,
                    // connections 74, down 174, up 174,
                    // limit 204, action 64 — the same
                    // widths the header above uses, 946 in
                    // all.
                    let cy = tile.center().y;
                    let mut x = tile.min.x + 10.0;
                    if let Some(t) = &tex {
                        let icon_rect = egui::Rect::from_min_size(
                            egui::pos2(x + 2.0, cy - 9.0),
                            Vec2::splat(18.0),
                        );
                        p.image(
                            t.id(),
                            icon_rect,
                            egui::Rect::from_min_max(
                                egui::pos2(0.0, 0.0),
                                egui::pos2(1.0, 1.0),
                            ),
                            egui::Color32::WHITE,
                        );
                    }
                    x += 26.0;
                    let font = egui::FontId::proportional(13.0);
                    // The name paints through a painter
                    // clipped to its own column: the
                    // tile-wide clip let a long file name
                    // run straight over the TYPE column
                    // (visible in the user's screenshot:
                    // 'MicrosoftStartFeedProvider.exeUser').
                    // A blocked app carries a BLOCKED badge
                    // at the right of the name zone (review
                    // point 10 — a changed button label alone
                    // does not read as "blocked"); the name's
                    // clip shrinks to make room for it.
                    let name_clip_w = if rule.blocked { 86.0 } else { 146.0 };
                    let name_clip = egui::Rect::from_min_max(
                        egui::pos2(x, tile.min.y),
                        egui::pos2(x + name_clip_w, tile.max.y),
                    );
                    let np = ui.painter().clone().with_clip_rect(name_clip);
                    np.text(
                        egui::pos2(x, cy),
                        egui::Align2::LEFT_CENTER,
                        &app.name,
                        font.clone(),
                        pal().text,
                    );
                    // Same fade as the dashboard's
                    // table: an over-long name
                    // dissolves into the tile over
                    // its last 24 pt (2026-11-26).
                    let name_w = ui.ctx().fonts(|f| {
                        f.layout_no_wrap(app.name.clone(), font.clone(), pal().text).size().x
                    });
                    if name_w > name_clip_w {
                        let row_bg = if rule.blocked {
                            blend_over(
                                Color32::from_rgba_unmultiplied(239, 91, 91, 20),
                                pal().card,
                            )
                        } else {
                            tile_fill
                        };
                        fade_right_edge(
                            &p,
                            egui::Rect::from_min_max(
                                egui::pos2(name_clip.max.x - 24.0, tile.min.y),
                                egui::pos2(name_clip.max.x, tile.max.y),
                            ),
                            row_bg,
                        );
                    }
                    if rule.blocked {
                        let badge_font = egui::FontId::proportional(9.0);
                        let bw = ui.ctx().fonts(|f| {
                            f.layout_no_wrap("BLOCKED".to_string(), badge_font.clone(), danger_text())
                                .size()
                                .x
                        }) + 12.0;
                        let badge_rect = egui::Rect::from_min_size(
                            egui::pos2(x + 146.0 - bw, cy - 7.5),
                            Vec2::new(bw, 15.0),
                        );
                        p.rect_filled(badge_rect, 5.0, danger_bg());
                        p.rect_stroke(badge_rect, 5.0, Stroke::new(1.0_f32, danger_line()));
                        p.text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "BLOCKED",
                            badge_font,
                            danger_text(),
                        );
                    }
                    x += 152.0;
                    let cat = app_category(&app);
                    // Type badge in the on-tile capsule
                    // degree: a fuller tint of the category
                    // colour under a softer line of the
                    // same hue, with moderate corners —
                    // not fully round (user, 2026-11-21).
                    let light = LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed);
                    let (badge_fill, badge_line, badge_fg) = if cat == "System" {
                        (
                            Color32::from_rgba_unmultiplied(148, 163, 184, 41),
                            Color32::from_rgba_unmultiplied(148, 163, 184, 51),
                            pal().muted,
                        )
                    } else {
                        (
                            Color32::from_rgba_unmultiplied(63, 185, 107, 46),
                            Color32::from_rgba_unmultiplied(63, 185, 107, 56),
                            ok_text(),
                        )
                    };
                    let badge_font = egui::FontId::proportional(11.0);
                    let badge_w = ui.ctx().fonts(|f| {
                        f.layout_no_wrap(cat.to_string(), badge_font.clone(), badge_fg)
                            .size()
                            .x
                    }) + 20.0;
                    let badge_rect = egui::Rect::from_min_size(
                        egui::pos2(x, cy - 8.5),
                        Vec2::new(badge_w, 17.0),
                    );
                    p.rect_filled(badge_rect, 7.0, badge_fill);
                    p.rect_stroke(badge_rect, 7.0, Stroke::new(1.0_f32, badge_line));
                    p.text(
                        badge_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        cat,
                        badge_font,
                        badge_fg,
                    );
                    x += 68.0;
                    if app.connections > 0 {
                        p.circle_filled(egui::pos2(x + 3.0, cy), 2.5, GREEN);
                        p.text(
                            egui::pos2(x + 10.0, cy),
                            egui::Align2::LEFT_CENTER,
                            format!("{} conn", app.connections),
                            font.clone(),
                            pal().text,
                        );
                    } else {
                        p.text(
                            egui::pos2(x, cy),
                            egui::Align2::LEFT_CENTER,
                            "0 conn",
                            font.clone(),
                            pal().muted,
                        );
                    }
                    x += 74.0;
                    // Per-app usage from the ETW engine:
                    // live rate + cumulative total. Shown
                    // for every row (System rows included);
                    // while the engine is off, a stored
                    // total from today still shows (real,
                    // persisted data — just without a live
                    // rate); a dash only when there is
                    // nothing measured at all, never an
                    // invented number.
                    for (is_down, rate, total) in [(true, app.down_rate, app.down_bytes), (false, app.up_rate, app.up_bytes)] {
                        let active_color = if is_down { down_col() } else { up_text() };
                        // Each cell paints through its own
                        // clipped painter (the user's spec,
                        // 2026-11-24): the clip ends 6 px
                        // before the next column, so a long
                        // rate + total can never run into
                        // the neighbouring cell again. The
                        // speed is 12.5 and the total suffix
                        // 11.5, so the pair fits the 168
                        // clip comfortably.
                        let cp = p.clone().with_clip_rect(egui::Rect::from_min_max(
                            egui::pos2(x, tile.min.y),
                            egui::pos2(x + 168.0, tile.max.y),
                        ));
                        let cell_font = egui::FontId::proportional(12.5);
                        if self.snap.etw_active {
                            let speed_text = format_speed(rate, self.use_bits);
                            let is_active = rate > 0.0;
                            let rate_color = if is_active { active_color } else { pal().muted };
                            let r = cp.text(
                                egui::pos2(x, cy),
                                egui::Align2::LEFT_CENTER,
                                speed_text,
                                cell_font.clone(),
                                rate_color,
                            );
                            cp.text(
                                egui::pos2(r.max.x + 5.0, cy),
                                egui::Align2::LEFT_CENTER,
                                format!("\u{b7} {}", format_bytes(total)),
                                egui::FontId::proportional(11.5),
                                pal().muted.gamma_multiply(0.85),
                            );
                        } else if total > 0 {
                            cp.text(
                                egui::pos2(x, cy),
                                egui::Align2::LEFT_CENTER,
                                format_bytes(total),
                                cell_font.clone(),
                                pal().text,
                            );
                        } else {
                            cp.text(
                                egui::pos2(x, cy),
                                egui::Align2::LEFT_CENTER,
                                "\u{2014}",
                                cell_font.clone(),
                                pal().muted,
                            );
                        }
                        x += 174.0;
                    }
                    if has_path {
                        // The limit pill: a display of
                        // both limits. Editing lives in
                        // the detail panel and in the
                        // right-click menu's Set limit.
                        // When a limit is actually set, the
                        // pill narrows and a SAVED ONLY tag
                        // takes the freed space (review
                        // point 1: a saved limit must never
                        // read as an enforced one).
                        let has_limit =
                            rule.limit_down_kbps.is_some() || rule.limit_up_kbps.is_some();
                        let pill = egui::Rect::from_min_size(
                            egui::pos2(x, cy - 11.0),
                            Vec2::new(if has_limit { 134.0 } else { 194.0 }, 22.0),
                        );
                        // The limit pill wears the app-wide
                        // capsule spec the user settled
                        // 2026-11-26 (the dashboard Unlimited
                        // capsule: card_inner fill, dd_hover
                        // under the pointer, the palette
                        // border line, 6 pt corners) — the
                        // old translucent on-tile fill read
                        // as a grey blob next to it
                        // (his screenshot, 2026-11-26).
                        let pill_hover = ui
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|hp| pill.contains(hp));
                        p.rect_filled(
                            pill,
                            6.0,
                            if pill_hover { pal().dd_hover } else { pal().card_inner },
                        );
                        p.rect_stroke(pill, 6.0, Stroke::new(1.0_f32, pal().border));
                        let d_arrow = p.text(
                            pill.left_center() + egui::vec2(10.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            "\u{2193}",
                            egui::FontId::proportional(12.0),
                            down_col(),
                        );
                        let d_txt = p.text(
                            egui::pos2(d_arrow.max.x + 4.0, pill.center().y),
                            egui::Align2::LEFT_CENTER,
                            limit_label(rule.limit_down_kbps),
                            egui::FontId::proportional(11.5),
                            pal().text,
                        );
                        let u_arrow = p.text(
                            egui::pos2(d_txt.max.x + 12.0, pill.center().y),
                            egui::Align2::LEFT_CENTER,
                            "\u{2191}",
                            egui::FontId::proportional(12.0),
                            up_text(),
                        );
                        p.text(
                            egui::pos2(u_arrow.max.x + 4.0, pill.center().y),
                            egui::Align2::LEFT_CENTER,
                            limit_label(rule.limit_up_kbps),
                            egui::FontId::proportional(11.5),
                            pal().text,
                        );
                        if has_limit {
                            // LIMITED (green) when the
                            // service's engine is enforcing
                            // this exe right now; SAVED ONLY
                            // (amber) whenever it is not —
                            // a saved limit must never read
                            // as an enforced one.
                            let enforced = engine_snap.connected
                                && engine_snap
                                    .apps
                                    .contains_key(&rule.exe_path.to_lowercase());
                            let (tag_text, tag_fill, tag_line, tag_fg) = if enforced {
                                // LIMITED (v0.6.1): cyan
                                // outline + text, with the
                                // icon gradient washed under
                                // it at low alpha (a reserved
                                // gradient surface). SAVED
                                // ONLY stays the amber trio.
                                (
                                    "LIMITED",
                                    Color32::TRANSPARENT,
                                    down_col(),
                                    down_col(),
                                )
                            } else {
                                ("SAVED ONLY", warn_bg(), warn_line(), warn_text())
                            };
                            let tag_font = egui::FontId::proportional(8.5);
                            let tw = ui.ctx().fonts(|f| {
                                f.layout_no_wrap(tag_text.to_string(), tag_font.clone(), tag_fg)
                                    .size()
                                    .x
                            }) + 12.0;
                            let tag_rect = egui::Rect::from_min_size(
                                egui::pos2(x + 138.0, cy - 8.0),
                                Vec2::new(tw, 16.0),
                            );
                            if enforced {
                                icon_gradient(&p, tag_rect, 5.0, 41);
                            } else {
                                p.rect_filled(tag_rect, 5.0, tag_fill);
                            }
                            p.rect_stroke(tag_rect, 5.0, Stroke::new(1.0_f32, tag_line));
                            p.text(
                                tag_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                tag_text,
                                tag_font,
                                tag_fg,
                            );
                        }
                        // The pill is clickable (it opens
                        // the quick-limit popup — see the
                        // post-row handler), so it gets the
                        // pointing hand over it.
                        if pill_hover {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        x += 204.0;
                        let btn_rect = egui::Rect::from_min_size(
                            egui::pos2(x, cy - 11.0),
                            Vec2::new(64.0, 22.0),
                        );
                        let btn = if rule.blocked {
                            egui::Button::new(RichText::new("Unblock").color(danger_text()).size(12.5))
                                .fill(Color32::from_rgba_unmultiplied(239, 91, 91, 41))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 91, 91, 61)))
                        } else {
                            egui::Button::new(RichText::new("Block").color(pal().text).size(12.5))
                                .fill(pal().card_inner)
                                .stroke(Stroke::new(1.0_f32, pal().border))
                        };
                        let btn_resp = ui
                            .put(btn_rect, btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        // Firewall apply state for this app
                        // (review point 2): amber dot while
                        // the change is being applied, red
                        // dot when the last attempt failed,
                        // a green check once a block is
                        // confirmed in Windows Firewall.
                        match fw_states_snap.get(&rule.exe_path) {
                            Some(FwState::Pending) => {
                                p.circle_filled(
                                    egui::pos2(btn_rect.min.x + 7.0, cy),
                                    3.0,
                                    warn_text(),
                                );
                            }
                            Some(FwState::Failed) => {
                                p.circle_filled(
                                    egui::pos2(btn_rect.min.x + 7.0, cy),
                                    3.0,
                                    danger_text(),
                                );
                            }
                            Some(FwState::Applied) if rule.blocked => {
                                p.text(
                                    egui::pos2(btn_rect.min.x + 5.0, cy),
                                    egui::Align2::LEFT_CENTER,
                                    "\u{2713}",
                                    egui::FontId::proportional(10.0),
                                    ok_text(),
                                );
                            }
                            _ => {}
                        }
                        if btn_resp.clicked() {
                            rule.blocked = !rule.blocked;
                            changed = true;
                        }
                    } else {
                        // No executable path could be read
                        // (protected system process): no
                        // limit pill — except the System
                        // row, whose Block targets the
                        // firewall's literal "System"
                        // program name.
                        p.text(
                            egui::pos2(x, cy),
                            egui::Align2::LEFT_CENTER,
                            "\u{2014}",
                            font.clone(),
                            pal().muted,
                        );
                        x += 204.0;
                        if is_system_row {
                            let btn_rect = egui::Rect::from_min_size(
                                egui::pos2(x, cy - 11.0),
                                Vec2::new(64.0, 22.0),
                            );
                            let btn = if rule.blocked {
                                egui::Button::new(RichText::new("Unblock").color(danger_text()).size(12.5))
                                    .fill(Color32::from_rgba_unmultiplied(239, 91, 91, 41))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 91, 91, 61)))
                            } else {
                                egui::Button::new(RichText::new("Block").color(pal().text).size(12.5))
                                    .fill(pal().card_inner)
                                    .stroke(Stroke::new(1.0_f32, pal().border))
                            };
                            let btn_resp = ui
                                .put(btn_rect, btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            match fw_states_snap.get(&rule.exe_path) {
                                Some(FwState::Pending) => {
                                    p.circle_filled(
                                        egui::pos2(btn_rect.min.x + 7.0, cy),
                                        3.0,
                                        warn_text(),
                                    );
                                }
                                Some(FwState::Failed) => {
                                    p.circle_filled(
                                        egui::pos2(btn_rect.min.x + 7.0, cy),
                                        3.0,
                                        danger_text(),
                                    );
                                }
                                Some(FwState::Applied) if rule.blocked => {
                                    p.text(
                                        egui::pos2(btn_rect.min.x + 5.0, cy),
                                        egui::Align2::LEFT_CENTER,
                                        "\u{2713}",
                                        egui::FontId::proportional(10.0),
                                        ok_text(),
                                    );
                                }
                                _ => {}
                            }
                            if btn_resp.clicked() {
                                rule.blocked = !rule.blocked;
                                changed = true;
                            }
                        } else {
                            p.text(
                                egui::pos2(x, cy),
                                egui::Align2::LEFT_CENTER,
                                "\u{2014}",
                                font.clone(),
                                pal().muted,
                            );
                        }
                    }
                    });
                    if changed {
                        let now_blocked = rule.blocked;
                        // The rule's own key is the firewall
                        // target: the exe path normally, the
                        // literal "System" for the System row.
                        let fw_target = rule.exe_path.clone();
                        self.rules.set(rule);
                        if now_blocked != prev_blocked {
                            queue_firewall(&self.fw_result, &self.fw_states, &fw_target, &app.name, now_blocked);
                        }
                    }
                    if let Some(resp) = &tile_resp_out {
                        // The context menu rides on the
                        // whole tile now, not just the name:
                        // right-click anywhere on the row.
                        app_context_menu(resp, &app, &mut self.rules, &self.fw_result, &self.fw_states, &mut self.quick_limit);
                        if resp.clicked() {
                            self.selected_app = Some(app_key(&app));
                            // A click ON THE PILL also opens
                            // the quick-limit popup: the user
                            // objected that the limit had no
                            // access from the list any more
                            // short of opening the side panel.
                            // The pill's rect is fixed by the
                            // shared column geometry (x offset
                            // 678 from the tile's left edge:
                            // 10 inset + 178 + 68 + 74 + 174
                            // + 174).
                            if has_path {
                                if let (Some(trect), Some(pos)) =
                                    (tile_rect_out, resp.interact_pointer_pos())
                                {
                                    let pill_rect = egui::Rect::from_min_size(
                                        egui::pos2(
                                            trect.min.x + 678.0,
                                            trect.center().y - 11.0,
                                        ),
                                        Vec2::new(194.0, 22.0),
                                    );
                                    if pill_rect.contains(pos) {
                                        let cur = self
                                            .rules
                                            .get_or_default(&app.exe_path, &app.name);
                                        self.quick_limit =
                                            Some(QuickLimit::from_rule(&cur));
                                    }
                                }
                            }
                        }
                    }
                    if row_idx + 1 < row_count {
                        ui.add_space(2.0);
                    }
                }
            });
        });
                },
            );
            if let Some(app) = &selected {
                ui.allocate_ui_with_layout(
                    egui::vec2(292.0, avail_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.detail_panel(ui, app);
                    },
                );
            }
        });
    }

    /// The selected application's detail panel, shown beside
    /// the apps table only while a row is selected. Layout
    /// follows the reference crop the user picked: icon and
    /// name (left-aligned, starting at the top), the exe's
    /// file name under the name, then the file version and
    /// the full path in small text; Current Usage with big
    /// arrowed values; Limits as label-left / dropdown-right
    /// rows; the Firewall state; and a strip summarising the
    /// saved rule. No graph — he excluded it. Edits write the
    /// same rule the table's own controls write.
    fn detail_panel(&mut self, ui: &mut egui::Ui, app: &AppTraffic) {
        let has_path = !app.exe_path.is_empty();
        let is_system_row = !has_path && app.name == "System";
        let mut rule: Rule = self.rules.get_or_default(&app_key(app), &app.name);
        let prev_blocked = rule.blocked;
        let mut changed = false;
        let mut close = false;
        // Read before the card: both are &mut-self lookups
        // with caches, and the card closure borrows self too.
        let tex = self.app_icon(ui.ctx(), &app.exe_path);
        let version = if has_path {
            self.file_version_cached(&app.exe_path)
        } else {
            None
        };
        let exe_file = if has_path {
            app.exe_path.rsplit('\\').next().unwrap_or(&app.exe_path).to_string()
        } else {
            String::new()
        };
        // The path as displayed: a zero-width space after
        // every backslash gives the wrapping a chance to
        // break at folder boundaries instead of mid-word.
        let path_disp = if has_path {
            app.exe_path.replace('\\', "\\\u{200b}")
        } else {
            String::new()
        };
        let etw_active = self.snap.etw_active;
        let use_bits = self.use_bits;
        Self::card(ui, |ui| {
            // The identity block is centred in the panel —
            // the user's ruling for the right-hand panel:
            // icon on top, then the name, the exe file name,
            // the version and the path, all centred. The
            // close button sits on its own row above, at the
            // right edge.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    if ui.small_button("×").clicked() {
                        close = true;
                    }
                });
            });
            ui.vertical_centered(|ui| {
                match &tex {
                    Some(t) => {
                        ui.add(egui::Image::new((t.id(), Vec2::splat(44.0))));
                    }
                    None => {
                        ui.allocate_space(Vec2::splat(44.0));
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new(&app.name).size(15.0).strong().color(pal().text));
                // The exe file name is only a second
                // line when it says something the name
                // does not (for most apps they are the
                // same string, and showing it twice read
                // as a stutter in the final-look review).
                if has_path && !exe_file.eq_ignore_ascii_case(&app.name) {
                    ui.label(RichText::new(&exe_file).size(12.5).color(pal().muted));
                }
                if let Some(v) = &version {
                    ui.label(RichText::new(format!("Version {v}")).size(12.0).color(pal().text));
                }
                if has_path {
                    ui.label(RichText::new(&path_disp).size(12.0).color(pal().muted));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui.add(egui::Button::new(RichText::new("Open location").size(13.5).color(pal().nav_text))).clicked() {
                            fluxlimiter::shell_actions::open_file_location(&app.exe_path);
                        }
                        if ui.add(egui::Button::new(RichText::new("Properties").size(13.5).color(pal().nav_text))).clicked() {
                            fluxlimiter::shell_actions::file_properties(&app.exe_path);
                        }
                        if ui.add(egui::Button::new(RichText::new("Copy path").size(13.5).color(pal().nav_text))).clicked() {
                            ui.output_mut(|o| o.copied_text = app.exe_path.clone());
                        }
                    });
                }
            });
            ui.add_space(12.0);
            Self::divider(ui);
            ui.add_space(10.0);
            if etw_active {
                Self::card_label(ui, "Current Usage", pal().muted);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("↓").size(15.0).strong().color(down_col()));
                    ui.label(
                        RichText::new(format_speed(app.down_rate, use_bits))
                            .size(15.0)
                            .strong()
                            .color(down_col()),
                    );
                    ui.add_space(22.0);
                    ui.label(RichText::new("↑").size(15.0).strong().color(up_text()));
                    ui.label(
                        RichText::new(format_speed(app.up_rate, use_bits))
                            .size(15.0)
                            .strong()
                            .color(up_text()),
                    );
                });
            } else {
                Self::card_label(ui, "Usage today", pal().muted);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("↓").size(15.0).strong().color(down_col()));
                    ui.label(
                        RichText::new(format_bytes(app.down_bytes))
                            .size(15.0)
                            .strong()
                            .color(down_col()),
                    );
                    ui.add_space(22.0);
                    ui.label(RichText::new("↑").size(15.0).strong().color(up_text()));
                    ui.label(
                        RichText::new(format_bytes(app.up_bytes))
                            .size(15.0)
                            .strong()
                            .color(up_text()),
                    );
                });
            }
            if has_path {
                ui.add_space(12.0);
                Self::divider(ui);
                ui.add_space(10.0);
                Self::card_label(ui, "Limits", pal().muted);
                ui.add_space(6.0);
                for is_down in [true, false] {
                    let current = if is_down { rule.limit_down_kbps } else { rule.limit_up_kbps };
                    let mut label = limit_label(current);
                    ui.horizontal(|ui| {
                        ui.label(if is_down { "Download" } else { "Upload" });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // The dropdown wears the
                            // standard capsule from the
                            // theme visuals — this exact
                            // look is the reference the
                            // user picked for every capsule
                            // in the app.
                            egui::ComboBox::from_id_salt(format!("panel-lim-{}-{is_down}", app.exe_path))
                                .selected_text(RichText::new(label.clone()).size(12.5))
                                .width(168.0)
                                .show_ui(ui, |ui| {
                                    for preset in LIMIT_PRESETS_KBPS {
                                        if ui.selectable_value(&mut label, preset.to_string(), preset).changed() {
                                            let v = parse_limit_kbps(&label);
                                            if is_down { rule.limit_down_kbps = v; } else { rule.limit_up_kbps = v; }
                                            changed = true;
                                        }
                                    }
                                });
                        });
                    });
                    ui.add_space(5.0);
                }
            }
            if has_path || is_system_row {
                ui.add_space(8.0);
                Self::divider(ui);
                ui.add_space(10.0);
                Self::card_label(ui, "Firewall", pal().muted);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
                    ui.painter().circle_filled(
                        dot.center(),
                        4.5,
                        if rule.blocked { RED } else { GREEN },
                    );
                    ui.label(
                        RichText::new(if rule.blocked { "Blocked" } else { "Allowed" })
                            .strong()
                            .color(if rule.blocked { RED } else { GREEN }),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [84.0, 24.0],
                                if rule.blocked {
                                    egui::Button::new(
                                        RichText::new("Unblock")
                                            .size(12.5)
                                            .color(danger_text()),
                                    )
                                    .fill(Color32::from_rgba_unmultiplied(239, 91, 91, 31))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 91, 91, 84)))
                                } else {
                                    egui::Button::new(
                                        RichText::new("Block").size(13.5).color(pal().text),
                                    )
                                },
                            )
                            .clicked()
                        {
                            rule.blocked = !rule.blocked;
                            changed = true;
                        }
                    });
                });
            }
            if !has_path && !is_system_row {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Windows does not expose this process's executable path, so no version, limits or blocking are available for it.")
                        .color(pal().muted)
                        .size(12.0),
                );
            }
            ui.add_space(12.0);
            egui::Frame::none()
                .fill(pal().card_inner)
                .rounding(8.0)
                .inner_margin(egui::Margin::same(10.0))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("SAVED RULE")
                            .size(11.0)
                            .strong()
                            .color(pal().muted),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(format!(
                            "↓ {}  ·  ↑ {}  ·  Firewall: {}",
                            limit_label(rule.limit_down_kbps),
                            limit_label(rule.limit_up_kbps),
                            if rule.blocked { "Blocked" } else { "Allowed" }
                        ))
                        .size(12.5)
                        .color(pal().text),
                    );
                });
        });
        if close {
            self.selected_app = None;
        }
        if changed {
            let now_blocked = rule.blocked;
            let fw_target = rule.exe_path.clone();
            self.rules.set(rule);
            if now_blocked != prev_blocked {
                queue_firewall(&self.fw_result, &self.fw_states, &fw_target, &app.name, now_blocked);
            }
        }
    }

    /// The quick-limit popup, anchored to the window's bottom
    /// right: edit one application's limits in place and apply
    /// them instantly (saved to the rules store; a block change
    /// also queues the firewall apply) without leaving the page.
    /// Today's (year, month, day) from the stats store's
    /// own calendar (its newest recorded day is today).
    fn today_ymd(&self) -> Option<(u32, u32, u32)> {
        let days = self.stats.last_days(1);
        let today = &days.last()?.0;
        let mut it = today.split('-');
        let y: u32 = it.next()?.parse().ok()?;
        let m: u32 = it.next()?.parse().ok()?;
        let d: u32 = it.next()?.parse().ok()?;
        Some((y, m, d))
    }

    /// The current cycle's start date ("YYYY-MM-DD"): the
    /// most recent cycle day, clamped to the month length.
    fn cycle_start(&self) -> Option<String> {
        let (y, m, d) = self.today_ymd()?;
        let cd = (self.cycle_day as u32).clamp(1, 31);
        let this = cd.min(days_in_month(y, m));
        let (sy, sm, sd) = if d >= this {
            (y, m, this)
        } else if m == 1 {
            (y - 1, 12, cd.min(days_in_month(y - 1, 12)))
        } else {
            (y, m - 1, cd.min(days_in_month(y, m - 1)))
        };
        Some(format!("{sy:04}-{sm:02}-{sd:02}"))
    }

    /// The next reset date ("YYYY-MM-DD"): the cycle day
    /// of the month after the current cycle started.
    fn next_reset(&self) -> String {
        let Some(start) = self.cycle_start() else {
            return String::new();
        };
        let mut it = start.split('-');
        let (Ok(sy), Ok(sm)) = (it.next().unwrap_or("0").parse::<u32>(), it.next().unwrap_or("0").parse::<u32>()) else {
            return String::new();
        };
        let (ny, nm) = if sm == 12 { (sy + 1, 1) } else { (sy, sm + 1) };
        let cd = (self.cycle_day as u32).clamp(1, 31);
        format!("{ny:04}-{nm:02}-{:02}", cd.min(days_in_month(ny, nm)))
    }

    /// Usage inside the current cycle window (the Monthly
    /// card's total): daily records on/after the cycle
    /// start. cycle_day = 1 equals the calendar month.
    /// History is never rewritten \u{2014} only the window
    /// moves (the spec file's reset rule).
    fn cycle_month_total(&self) -> u64 {
        let Some(start) = self.cycle_start() else {
            let (a, b) = self.stats.current_month();
            return a + b;
        };
        self.stats
            .last_days(62)
            .iter()
            .filter(|(date, _, _)| date.as_str() >= start.as_str())
            .map(|(_, r, s)| r + s)
            .sum()
    }

    /// The Monthly-limit editor (opened from the Monthly
    /// KPI card): limit value + GB/TB unit + cycle start
    /// day, with the live cycle dates shown. Saving writes
    /// the settings file; the card and the Monthly page
    /// read the same values.
    fn monthly_edit_window(&mut self, ctx: &egui::Context) {
        if self.monthly_edit.is_none() {
            return;
        }
        let mut close = false;
        let mut save = false;
        let cycle_start = self.cycle_start().unwrap_or_default();
        let next_reset = self.next_reset();
        let edit = self.monthly_edit.as_mut().unwrap();
        egui::Window::new("Monthly limit")
            .id(egui::Id::new("monthly-edit-win"))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .collapsible(false)
            .resizable(false)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal().card)
                    .stroke(Stroke::new(1.0_f32, pal().border))
                    .rounding(8.0)
                    .inner_margin(egui::Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Monthly limit").size(15.0).strong().color(pal().text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new(RichText::new("\u{00d7}").size(13.5).color(pal().muted)).frame(false))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(100.0, 26.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Limit").size(13.0).color(pal().muted));
                        },
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut edit.limit_text)
                            .desired_width(96.0)
                            .horizontal_align(egui::Align::Center),
                    );
                    ui.selectable_value(&mut edit.unit_tb, false, "GB");
                    ui.selectable_value(&mut edit.unit_tb, true, "TB");
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(100.0, 26.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Cycle day").size(13.0).color(pal().muted));
                        },
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut edit.cycle_text)
                            .desired_width(52.0)
                            .horizontal_align(egui::Align::Center),
                    );
                    ui.label(RichText::new("of the month").size(12.0).color(pal().muted));
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "This cycle started {cycle_start} \u{00b7} next reset {next_reset}"
                    ))
                    .size(12.0)
                    .color(pal().muted),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    // Primary button: the icon gradient
                    // (v0.6.1 — a reserved gradient surface)
                    // painted under a transparent button.
                    let (save_rect, _) =
                        ui.allocate_exact_size(Vec2::new(78.0, 28.0), egui::Sense::hover());
                    icon_gradient(ui.painter(), save_rect, 7.0, 255);
                    if ui
                        .put(
                            save_rect,
                            egui::Button::new(RichText::new("Save").size(13.5).color(GRAD_INK))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        save = true;
                    }
                    if ui
                        .add_sized(
                            [78.0, 28.0],
                            egui::Button::new(RichText::new("Cancel").size(13.5).color(pal().text))
                                .fill(pal().card_inner)
                                .stroke(Stroke::new(1.0_f32, pal().border))
                                .rounding(6.0),
                        )
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        if save {
            let edit = self.monthly_edit.take().unwrap();
            if let Ok(v) = edit.limit_text.trim().parse::<f64>() {
                if v.is_finite() && v > 0.0 {
                    self.monthly_limit_gb = if edit.unit_tb { v * 1024.0 } else { v };
                }
            }
            if let Ok(d) = edit.cycle_text.trim().parse::<u8>() {
                self.cycle_day = d.clamp(1, 31);
            }
            self.persist_settings();
        } else if close {
            self.monthly_edit = None;
        }
    }

    fn quick_limit_window(&mut self, ctx: &egui::Context) {
            let Some(mut q) = self.quick_limit.take() else { return };
            let mut open = true;
            let mut apply = false;
            let mut cancel = false;
            egui::Window::new("quick-limit-win")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .frame(
                    egui::Frame::none()
                        .fill(pal().card)
                        .stroke(Stroke::new(1.0_f32, pal().border))
                        .rounding(8.0)
                        .shadow(card_shadow())
                        .inner_margin(egui::Margin::same(16.0)),
                )
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
                .show(ctx, |ui| {
                    ui.set_width(308.0);
                    // Header
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Quick limit").size(15.0).strong().color(pal().text));
                        ui.label(RichText::new(&q.name).size(12.5).color(pal().muted));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("\u{00d7}").size(15.0).color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                open = false;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    Self::divider(ui);
                    ui.add_space(10.0);
                    if let Some(t) = q.target {
                        ui.label(
                            RichText::new(format!("Saving to profile: {}", t.label()))
                                .size(12.0)
                                .color(up_text()),
                        );
                        ui.add_space(8.0);
                    }

                    // Limit rows (flush-left labels, 6px inputs, Reset only when set)
                    for (label, text) in [
                        ("Download limit", &mut q.down_text),
                        ("Upload limit", &mut q.up_text),
                    ] {
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(100.0, 26.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new(label).size(13.0).color(pal().muted));
                                },
                            );
                            ui.scope(|ui| {
                                let v = ui.visuals_mut();
                                v.extreme_bg_color = pal().bg;
                                v.widgets.inactive.rounding = egui::Rounding::same(6.0);
                                v.widgets.hovered.rounding = egui::Rounding::same(6.0);
                                v.widgets.active.rounding = egui::Rounding::same(6.0);
                                v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal().dd_stroke);
                                ui.add_sized([128.0, 26.0], egui::TextEdit::singleline(text));
                            });
                            let is_unlim = text.trim().is_empty()
                                || text.trim().eq_ignore_ascii_case("unlimited");
                            if !is_unlim
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Reset").size(12.0).color(pal().muted),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                *text = "Unlimited".to_string();
                            }
                        });
                        ui.add_space(4.0);
                    }

                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("e.g. 750 KB/s, 2 MB/s, or Unlimited")
                            .color(pal().muted)
                            .size(11.5),
                    );
                    ui.add_space(8.0);

                    // Saved-only notice banner
                    let (note, note_warn) = self.limit_notice(true);
                    egui::Frame::none()
                        .fill(if note_warn { warn_bg() } else { pal().card_inner })
                        .stroke(Stroke::new(1.0_f32, if note_warn { warn_line() } else { pal().border }))
                        .rounding(6.0)
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(note)
                                    .color(if note_warn { warn_text() } else { pal().muted })
                                    .size(12.0),
                            );
                        });

                    ui.add_space(10.0);
                    Self::toggle_row(ui, "Block internet", &mut q.blocked);
                    ui.add_space(12.0);

                    // Footer buttons (right-aligned, 7px rounding)
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (save_rect, _) =
                            ui.allocate_exact_size(Vec2::new(78.0, 28.0), egui::Sense::hover());
                        icon_gradient(ui.painter(), save_rect, 7.0, 255);
                        if ui
                            .put(
                                save_rect,
                                egui::Button::new(RichText::new("Save").size(13.0).color(GRAD_INK))
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_sized(
                                [78.0, 28.0],
                                egui::Button::new(RichText::new("Cancel").size(13.0).color(pal().nav_text))
                                    .fill(pal().card_inner)
                                    .stroke(Stroke::new(1.0_f32, pal().border))
                                    .rounding(6.0),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
            if apply {
                if let Some(t) = q.target.filter(|t| *t != self.rules.active_profile()) {
                    // "Add to profile" save: lands in that
                    // profile's set only. Its block is NOT
                    // queued — activating the profile applies
                    // it (activation reconciles the firewall).
                    let mut rule = self.rules.get_in_profile(t, &q.exe_path, &q.name);
                    rule.limit_down_kbps = parse_limit_kbps(&q.down_text);
                    rule.limit_up_kbps = parse_limit_kbps(&q.up_text);
                    rule.blocked = q.blocked;
                    self.rules.set_in_profile(t, rule);
                } else {
                    let mut rule = self.rules.get_or_default(&q.exe_path, &q.name);
                    let prev_blocked = rule.blocked;
                    rule.limit_down_kbps = parse_limit_kbps(&q.down_text);
                    rule.limit_up_kbps = parse_limit_kbps(&q.up_text);
                    rule.blocked = q.blocked;
                    self.rules.set(rule);
                    if q.blocked != prev_blocked {
                        queue_firewall(&self.fw_result, &self.fw_states, &q.exe_path, &q.name, q.blocked);
                    }
                }
            } else if open && !cancel {
                self.quick_limit = Some(q);
            }
        }

    fn applications_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Every application with active connections. Click a row to open its details beside the table; right-click a row for Open file location, Properties, Copy path and Block.")
                .color(pal().muted)
                .size(12.0),
        );
        if self.app_cat > 0 || self.app_status > 0 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let what = match (self.app_status, self.app_cat) {
                    (1, _) => "Showing apps with a saved limit.",
                    (2, _) => "Showing blocked apps.",
                    (3, _) => "Showing apps with no connections and no traffic this second.",
                    (_, 1) => "Showing user applications.",
                    _ => "Showing system processes (Windows folder or protected).",
                };
                ui.label(RichText::new(what).color(pal().text).size(12.0));
                if ui.small_button("Show all").clicked() {
                    self.app_cat = 0;
                    self.app_status = 0;
                }
            });
        }
        ui.add_space(10.0);
        self.apps_table_card(ui);
    }

    /// Connections page (concept redesign): every open socket
    /// from the IP Helper owner tables -- the same source the
    /// per-app connection counts use -- with its process,
    /// protocol, endpoints and TCP state. The tables carry no
    /// per-socket byte counts, so none are shown.
    fn connections_page(&mut self, ui: &mut egui::Ui) {
        let stale = self
            .conn_cache
            .as_ref()
            .map(|(t, _)| t.elapsed() >= Duration::from_millis(1500))
            .unwrap_or(true);
        use std::sync::atomic::Ordering;
        // Collect a finished background read.
        if let Some(fresh) = self.conn_job.lock().ok().and_then(|mut j| j.take()) {
            self.conn_cache = Some((Instant::now(), fresh));
        }
        if stale && !self.conn_busy.swap(true, Ordering::AcqRel) {
            let job = self.conn_job.clone();
            let busy = self.conn_busy.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let rows = read_connections();
                if let Ok(mut j) = job.lock() {
                    *j = Some(rows);
                }
                busy.store(false, Ordering::Release);
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint_after(Duration::from_millis(1500));
        if self.conn_cache.is_none() {
            ui.label(RichText::new("Reading the connection table...").color(pal().muted));
            return;
        }
        // Borrow the table out of the cache for this frame (the
        // row loop needs `&mut self` for icons) and put it back
        // at the end instead of cloning it every frame.
        let (stamp, all) = self.conn_cache.take().unwrap_or_else(|| (Instant::now(), Vec::new()));
        self.connections_view(ui, &all);
        self.conn_cache = Some((stamp, all));
    }

    fn connections_view(&mut self, ui: &mut egui::Ui, all: &[ConnView]) {
        let tcp_n = all.iter().filter(|c| c.row.tcp).count();
        let udp_n = all.len() - tcp_n;
        let est_n = all.iter().filter(|c| c.row.state == "Established").count();
        let listen_n = all.iter().filter(|c| c.row.state == "Listen").count();

        ui.horizontal(|ui| {
            for (label, n, col) in [
                ("TCP", tcp_n, tone("blue")),
                ("UDP", udp_n, tone("teal")),
                ("Established", est_n, tone("green")),
                ("Listening", listen_n, tone("muted")),
            ] {
                egui::Frame::none()
                    .fill(pal().card)
                    .stroke(Stroke::new(1.0_f32, pal().border))
                    .rounding(6.0)
                    .inner_margin(egui::Margin::symmetric(10.0, 5.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, col);
                            ui.label(RichText::new(label).color(pal().muted).size(12.0));
                            ui.label(RichText::new(n.to_string()).color(pal().text).strong().size(12.5));
                        });
                    });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.conn_search)
                        .hint_text("Filter by app, address, port or state")
                        .desired_width(260.0),
                );
            });
        });
        ui.add_space(10.0);

        let q = self.conn_search.to_lowercase();
        let rows: Vec<&ConnView> = all
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.name.to_lowercase().contains(&q)
                    || endpoint(&c.row.local).contains(&q)
                    || c.row.remote.as_ref().map(|r| endpoint(r).contains(&q)).unwrap_or(false)
                    || conn_state_label(c.row.state).to_lowercase().contains(&q)
                    || (if c.row.tcp { "tcp" } else { "udp" }).contains(&q)
                    || c.row.pid.to_string() == q
            })
            .collect();

        if all.is_empty() {
            Self::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("No open connections were reported by Windows.").color(pal().muted));
            });
            return;
        }

        // Column x offsets (from the card's inner left edge).
        const COLS: [(&str, f32); 6] = [
            ("APPLICATION", 0.0),
            ("PROTOCOL", 0.27),
            ("LOCAL", 0.36),
            ("REMOTE", 0.57),
            ("STATE", 0.82),
            ("PID", 0.94),
        ];
        Self::card(ui, |ui| {
            ui.set_width(ui.available_width());
            let w = ui.available_width();
            let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, 20.0), egui::Sense::hover());
            for (name, x) in COLS {
                ui.painter().text(
                    egui::pos2(hdr.min.x + x * w, hdr.center().y),
                    egui::Align2::LEFT_CENTER,
                    name,
                    egui::FontId::proportional(11.0),
                    pal().muted,
                );
            }
            ui.painter().hline(hdr.x_range(), hdr.max.y + 3.0, Stroke::new(1.0_f32, pal().row_line));
            ui.add_space(6.0);
            if rows.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("No connection matches the filter.").color(pal().muted));
                return;
            }
            const ROW_H: f32 = 28.0;
            egui::ScrollArea::vertical()
                .id_salt("conn-table")
                .auto_shrink([false, false])
                .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                    // The scroll bar may take width: size rows to
                    // what is left inside the scroll area.
                    let w = ui.available_width();
                    for c in &rows[range] {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), egui::Sense::hover());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 4.0, pal().nav_hov);
                        }
                        let tex = self.app_icon(ui.ctx(), &c.exe);
                        let p = ui.painter();
                        let cy = rect.center().y;
                        let x = |f: f32| rect.min.x + f * w;
                        let font = egui::FontId::proportional(12.5);
                        let mono = egui::FontId::monospace(12.0);
                        if let Some(t) = &tex {
                            p.image(
                                t.id(),
                                egui::Rect::from_center_size(egui::pos2(x(0.0) + 9.0, cy), Vec2::splat(16.0)),
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            icons::paint(
                                p,
                                "sys",
                                egui::Rect::from_center_size(egui::pos2(x(0.0) + 9.0, cy), Vec2::splat(15.0)),
                                pal().muted,
                                2.0,
                            );
                        }
                        let clip = |p: &egui::Painter, text: String, at: f32, until: f32, font: egui::FontId, col: Color32| {
                            let mut job = egui::text::LayoutJob::simple_singleline(text, font, col);
                            job.wrap = egui::text::TextWrapping::truncate_at_width((until - at - 8.0).max(10.0));
                            let g = p.ctx().fonts(|f| f.layout_job(job));
                            p.galley(egui::pos2(at, cy - g.size().y / 2.0), g, col);
                        };
                        clip(p, c.name.clone(), x(0.0) + 24.0, x(0.27), font.clone(), pal().text);
                        clip(
                            p,
                            (if c.row.tcp { "TCP" } else { "UDP" }).to_string(),
                            x(0.27),
                            x(0.36),
                            font.clone(),
                            if c.row.tcp { tone("blue") } else { tone("teal") },
                        );
                        clip(p, endpoint(&c.row.local), x(0.36), x(0.57), mono.clone(), pal().text);
                        clip(
                            p,
                            // A listening socket's peer is the
                            // unspecified 0.0.0.0:0 / [::]:0 -- shown
                            // as "-" like UDP's absent peer.
                            c.row
                                .remote
                                .as_ref()
                                .filter(|r| !(r.0.is_unspecified() && r.1 == 0))
                                .map(endpoint)
                                .unwrap_or_else(|| "-".to_string()),
                            x(0.57),
                            x(0.82),
                            mono.clone(),
                            pal().text,
                        );
                        let st = conn_state_label(c.row.state);
                        let st_col = match c.row.state {
                            "Established" => ok_text(),
                            "" | "Listen" => pal().muted,
                            _ => warn_text(),
                        };
                        clip(p, st.to_string(), x(0.82), x(0.94), font.clone(), st_col);
                        clip(p, c.row.pid.to_string(), x(0.94), rect.max.x + 8.0, mono, pal().muted);
                        p.hline(rect.x_range(), rect.max.y, Stroke::new(1.0_f32, pal().row_line));
                    }
                });
        });
    }

    /// Firewall page (concept redesign): every application
    /// FluxLimiter has blocked through Windows Firewall, the
    /// state of its firewall rule as last applied, and an
    /// Unblock action that lifts both the rule and the block.
    fn firewall_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Blocking adds a Windows Firewall rule for the executable; connections that were already open are not cut. Unblock removes the rule. Block an app from the Applications table or the Rules page.")
                .color(pal().muted)
                .size(12.0),
        );
        ui.add_space(10.0);
        let mut blocked: Vec<Rule> = self.rules.all().into_iter().filter(|r| r.blocked).collect();
        blocked.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        if blocked.is_empty() {
            Self::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(18.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::hover());
                    icons::paint(ui.painter(), "fw", r, tone("green"), 1.8);
                    ui.add_space(8.0);
                    ui.label(RichText::new("No applications are blocked").color(pal().text).strong().size(14.0));
                    ui.label(RichText::new("Apps you block appear here with the state of their firewall rule.").color(pal().muted).size(12.5));
                    ui.add_space(18.0);
                });
            });
            return;
        }
        let states = self.fw_states.lock().map(|m| m.clone()).unwrap_or_default();
        let mut unblock: Option<Rule> = None;
        let count = blocked.len();
        Self::card(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, rule) in blocked.iter().enumerate() {
                let tex = self.app_icon(ui.ctx(), &rule.exe_path);
                ui.push_id(&rule.exe_path, |ui| {
                    ui.horizontal(|ui| {
                        Self::icon_slot(ui, &tex);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&rule.name).strong().color(pal().text));
                            ui.label(RichText::new(&rule.exe_path).color(pal().muted).size(11.5));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_sized([78.0, 26.0], egui::Button::new("Unblock")).clicked() {
                                unblock = Some(rule.clone());
                            }
                            ui.add_space(8.0);
                            let (text, fg, bg) = match states.get(&rule.exe_path) {
                                Some(FwState::Applied) => ("Rule active", ok_text(), pal().tile_green.0),
                                Some(FwState::Pending) => ("Applying...", warn_text(), warn_bg()),
                                Some(FwState::Failed) => ("Rule failed", danger_text(), danger_bg()),
                                None => ("Blocked", danger_text(), danger_bg()),
                            };
                            egui::Frame::none()
                                .fill(bg)
                                .rounding(10.0)
                                .inner_margin(egui::Margin::symmetric(9.0, 2.0))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(text).color(fg).strong().size(11.5));
                                });
                        });
                    });
                });
                if i + 1 < count {
                    ui.add_space(4.0);
                    Self::divider(ui);
                    ui.add_space(4.0);
                }
            }
        });
        if let Some(mut rule) = unblock {
            let (exe, name) = (rule.exe_path.clone(), rule.name.clone());
            rule.blocked = false;
            self.rules.set(rule);
            queue_firewall(&self.fw_result, &self.fw_states, &exe, &name, false);
        }
    }

    /// Rules page: every saved rule, with block toggles and delete.
    fn rules_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Saved rules - one per executable, shared by all its processes. Limits are enforced by the engine while FluxLimiter runs as administrator (otherwise saved only); blocking applies a Windows Firewall rule.")
                .color(pal().muted)
                .size(12.0),
        );
        ui.add_space(10.0);
        let mut rules = self.rules.all();
        rules.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        if rules.is_empty() {
            Self::card(ui, |ui| {
                ui.label(RichText::new("No saved rules yet. Set a limit or a block from the Applications table and it will appear here.").color(pal().muted));
            });
            return;
        }
        let mut toggle: Option<(String, String, bool)> = None;
        let mut delete: Option<Rule> = None;
        let count = rules.len();
        Self::card(ui, |ui| {
            for (i, rule) in rules.iter().enumerate() {
                let tex = self.app_icon(ui.ctx(), &rule.exe_path);
                ui.push_id(&rule.exe_path, |ui| {
                ui.horizontal(|ui| {
                    Self::icon_slot(ui, &tex);
                    ui.add_sized([174.0, 20.0], egui::Label::new(RichText::new(&rule.name).strong().color(pal().text)));
                    ui.add_sized([150.0, 20.0], egui::Label::new(format!("Down {} / Up {}", limit_label(rule.limit_down_kbps.clone()), limit_label(rule.limit_up_kbps.clone()))));
                    if rule.blocked {
                        ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new("Blocked").color(RED)));
                    } else if rule.has_limit() {
                        ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new("Saved only").color(AMBER)));
                    } else {
                        ui.add_sized([70.0, 20.0], egui::Label::new("-"));
                    }
                    if ui.add_sized([64.0, 22.0], egui::Button::new(if rule.blocked { "Unblock" } else { "Block" })).clicked() {
                        toggle = Some((rule.exe_path.clone(), rule.name.clone(), !rule.blocked));
                    }
                    if ui.add_sized([58.0, 22.0], egui::Button::new("Delete")).clicked() {
                        delete = Some(rule.clone());
                    }
                });
                });
                ui.label(RichText::new(&rule.exe_path).color(pal().muted).size(12.0));
                if i + 1 < count {
                    ui.add_space(3.0);
                    Self::divider(ui);
                    ui.add_space(3.0);
                }
            }
        });
        if let Some((exe, name, blocked)) = toggle {
            let mut rule = self.rules.get_or_default(&exe, &name);
            rule.blocked = blocked;
            self.rules.set(rule);
            queue_firewall(&self.fw_result, &self.fw_states, &exe, &name, blocked);
        }
        if let Some(mut rule) = delete {
            // Deleting a BLOCKED rule must also lift the
            // block: clearing the flag in the store alone
            // left the Windows Firewall rules in place,
            // blocking the app forever with nothing in the
            // UI able to undo it.
            let was_blocked = rule.blocked;
            let (exe, name) = (rule.exe_path.clone(), rule.name.clone());
            rule.limit_down_kbps = None;
            rule.limit_up_kbps = None;
            rule.blocked = false;
            self.rules.set(rule);
            if was_blocked {
                queue_firewall(&self.fw_result, &self.fw_states, &exe, &name, false);
            }
        }
    }

    /// Profiles page (v0.4.0, the user's design — a single
    /// sidebar item opening this full page, approved from the
    /// mockup 2026-11-25): the four ready-made profiles as
    /// premium rows in one card, each with its gradient tile,
    /// its stored counts, and a one-click Activate. Switching
    /// reconciles Windows Firewall with the new set's blocks.
    fn profiles_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Each profile keeps its own limits and blocks. Activating one applies its set everywhere - limits are enforced by the built-in engine (WinDivert) while FluxLimiter runs as administrator; blocking applies a Windows Firewall rule.")
                .color(pal().muted)
                .size(12.0),
        );
        ui.add_space(10.0);
        let active = self.rules.active_profile();
        let mut activate: Option<ProfileId> = None;
        Self::card(ui, |ui| {
            for (i, id) in ProfileId::ALL.iter().enumerate() {
                let is_active = *id == active;
                let (limits, blocked) = self.rules.counts(*id);
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 78.0),
                    egui::Sense::hover(),
                );
                if is_active {
                    let (bright, _) = profile_accent(*id);
                    ui.painter().rect_filled(rect, 10.0, bright.gamma_multiply(0.07));
                }
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(12.0))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                child.spacing_mut().item_spacing.x = 16.0;
                let (tile_rect, _) = child.allocate_exact_size(Vec2::splat(54.0), egui::Sense::hover());
                paint_profile_icon(child.painter(), tile_rect, *id);
                child.vertical(|ui| {
                    ui.label(RichText::new(id.label()).size(15.0).strong().color(pal().text));
                    ui.label(RichText::new(id.tagline()).size(12.5).color(pal().muted));
                });
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_active {
                        egui::Frame::none()
                            .fill(GREEN.gamma_multiply(0.12))
                            .stroke(Stroke::new(1.0, GREEN.gamma_multiply(0.4)))
                            .rounding(egui::Rounding::same(9.0))
                            .inner_margin(egui::Margin::symmetric(14.0, 6.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new("\u{2713} Active").size(13.0).strong().color(ok_text()));
                            });
                    } else if ui
                        .add_sized([96.0, 30.0], egui::Button::new(RichText::new("Activate").size(13.0)))
                        .clicked()
                    {
                        activate = Some(*id);
                    }
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                            if *id == ProfileId::Unrestricted && limits == 0 && blocked == 0 {
                                ui.label(RichText::new("No limits").size(12.5).color(pal().nav_text));
                            } else {
                                ui.label(RichText::new(format!("{limits} limits")).size(12.5).color(pal().nav_text));
                                ui.label(RichText::new(format!("{blocked} blocked")).size(12.5).color(pal().nav_text));
                            }
                        });
                    });
                });
                if i + 1 < ProfileId::ALL.len() {
                    ui.painter().line_segment(
                        [
                            egui::pos2(rect.min.x + 12.0, rect.max.y),
                            egui::pos2(rect.max.x - 12.0, rect.max.y),
                        ],
                        Stroke::new(1.0, pal().row_line),
                    );
                }
            }
        });
        ui.add_space(12.0);
        egui::Frame::none()
            .fill(warn_bg())
            .stroke(Stroke::new(1.0, warn_line()))
            .rounding(egui::Rounding::same(8.0))
            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Activating a profile applies its saved limits and blocks everywhere. Limits are enforced by the engine while FluxLimiter runs as administrator; otherwise they stay saved only.")
                        .size(12.5)
                        .color(warn_text()),
                );
            });
        ui.add_space(8.0);
        ui.label(
            RichText::new("Tip: limits you set in Applications are saved into the profile that's active at the time.")
                .size(12.5)
                .color(pal().muted),
        );
        if let Some(id) = activate {
            self.activate_profile(id);
        }
    }

    /// Switch to a ready-made profile and reconcile Windows
    /// Firewall with the new set's blocks (shared by the
    /// Profiles page and the sidebar's profile rows).
    fn activate_profile(&mut self, id: ProfileId) {
        let (to_block, to_unblock) = self.rules.activate(id);
        for r in to_block {
            queue_firewall(&self.fw_result, &self.fw_states, &r.exe_path, &r.name, true);
        }
        for r in to_unblock {
            queue_firewall(&self.fw_result, &self.fw_states, &r.exe_path, &r.name, false);
        }
    }

    /// Act on a sidebar row.
    fn navigate(&mut self, target: NavTarget, now: f64) {
        match target {
            NavTarget::Page(p) => {
                self.page = p;
                if p == Page::Applications {
                    self.app_cat = 0;
                    self.app_status = 0;
                }
            }
            NavTarget::Cat(c) => {
                self.page = Page::Applications;
                self.app_cat = c;
                self.app_status = 0;
            }
            NavTarget::Status(st) => {
                self.page = Page::Applications;
                self.app_status = st;
                self.app_cat = 0;
            }
            // Profile rows open the Profiles page, where the
            // switch is an explicit Activate button: a stray click
            // in the sidebar must not rewrite every rule and the
            // firewall.
            NavTarget::Profile(_) => {
                self.page = Page::Profiles;
            }
        }
        if self.nav_pop_target != target {
            self.nav_pop_target = target;
            self.nav_pop_start = now;
        }
    }

    /// Sidebar state filters: 1 Limited (a saved limit, not
    /// blocked), 2 Blocked, 3 Idle (no connections, no traffic
    /// this second) -- the same "active" test as the dashboard.
    fn app_state_matches(&self, a: &AppTraffic, state: u8) -> bool {
        match state {
            1 | 2 => {
                let r = self.rules.get_or_default(&app_key(a), &a.name);
                if state == 1 {
                    r.has_limit() && !r.blocked
                } else {
                    r.blocked
                }
            }
            3 => !(a.connections > 0 || a.down_rate > 0.0 || a.up_rate > 0.0),
            _ => true,
        }
    }

    /// Category + state filters chosen in the sidebar.
    fn app_passes_sidebar_filter(&self, a: &AppTraffic) -> bool {
        let cat_ok = match self.app_cat {
            1 => app_category(a) == "User",
            2 => app_category(a) == "System",
            _ => true,
        };
        cat_ok && self.app_state_matches(a, self.app_status)
    }

    /// Settings page: the display toggles that used to live in
    /// the sidebar's View section, plus where the app's data is
    /// stored and an About block.
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        Self::card(ui, |ui| {
            // Every Settings card spans the full page
            // width: the frame shrink-wraps to its
            // content, so cards holding only text and a
            // button (Data, About) came out narrower
            // than the toggle cards and the page read
            // untidy (the user's screenshot, 2026-11-26).
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Appearance").size(15.0).strong().color(pal().text));
            ui.add_space(8.0);
            let was_light = self.light_mode;
            Self::toggle_row_desc(
                ui,
                "Light mode",
                "A bright palette — white cards on a pale blue-grey background. The deep navy stays the default.",
                &mut self.light_mode,
            );
            if self.light_mode != was_light {
                self.theme_dirty = true;
            }
        });
        ui.add_space(12.0);
        Self::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("General").size(15.0).strong().color(pal().text));
            ui.add_space(8.0);
            Self::toggle_row_desc(
                ui,
                "Taskbar speed strip",
                "Live download and upload speeds docked next to the system tray clock.",
                &mut self.show_strip,
            );
            ui.add_space(6.0);
            Self::divider(ui);
            ui.add_space(6.0);
            Self::toggle_row_desc(
                ui,
                "Show speeds in bits",
                "Speeds are shown in bits (Kb/s) by default; turn this off for binary KB/s (1 KB = 1024 bytes).",
                &mut self.use_bits,
            );
        });
        ui.add_space(12.0);
        Self::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Data").size(15.0).strong().color(pal().text));
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "Rules and usage statistics are stored in {}",
                    self.data_dir.display()
                ))
                .color(pal().muted)
                .size(12.0),
            );
            ui.add_space(8.0);
            if ui
                .add_sized([110.0, 26.0], egui::Button::new("Open folder"))
                .clicked()
            {
                fluxlimiter::shell_actions::open_folder(&self.data_dir);
            }
        });
        ui.add_space(12.0);
        Self::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("About").size(15.0).strong().color(pal().text));
            ui.add_space(8.0);
                        // The version IS the tracking number now
            // (the user's ask): semantic, bumped on
            // every push — patch for each shipped build,
            // minor at milestones — instead of the git
            // hash nobody could remember or compare.
            ui.label(
                RichText::new(format!("FluxLimiter v{}", env!("CARGO_PKG_VERSION")))
                    .color(pal().text),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new("A modern NetLimiter-like traffic monitor and limiter for Windows, written entirely in Rust. Limits are enforced by the built-in engine (WinDivert) while FluxLimiter runs as administrator; blocking applies a Windows Firewall rule.")
                    .color(pal().muted)
                    .size(12.0),
            );
            ui.add_space(8.0);
            if ui
                .add_sized([150.0, 26.0], egui::Button::new("GitHub repository"))
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(
                    "https://github.com/mo3gza39/FluxLimiter",
                ));
            }
        });
    }

    /// Monthly Usage page: per-day totals for the current month.
    fn monthly_page(&mut self, ui: &mut egui::Ui) {
        let days = self.stats.last_days(62);
        let prefix = days
            .last()
            .map(|d| d.0.get(..7).unwrap_or(d.0.as_str()).to_string())
            .unwrap_or_default();
        let month_days: Vec<_> = days.into_iter().filter(|d| d.0.starts_with(&prefix)).collect();
        let (md, mu) = self.stats.current_month();
        let total = md + mu;
        let quota = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Month {prefix}")).color(pal().muted));
            ui.label(RichText::new(format!("Total {}", format_bytes(total))).strong().color(pal().text));
            ui.label(RichText::new(format!("Down {} / Up {}", format_bytes(md), format_bytes(mu))).color(pal().muted));
        });
        ui.add_space(6.0);
        ui.add(egui::ProgressBar::new((total as f32 / quota as f32).min(1.0)).desired_width(360.0));
        ui.label(RichText::new(format!("of the {} monthly limit", quota_label(self.monthly_limit_gb))).color(pal().muted).size(12.0));
        ui.add_space(12.0);
        let max_day = month_days.iter().map(|d| d.1 + d.2).max().unwrap_or(1).max(1);
        Self::card(ui, |ui| {
            Self::card_label(ui, "Days", pal().muted);
            ui.add_space(6.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (date, down, up) in month_days.iter().rev() {
                    let day_total = down + up;
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 18.0], egui::Label::new(date.as_str()));
                        let w = (ui.available_width() - 300.0).max(60.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 10.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, pal().card_inner);
                        let mut fill = rect;
                        fill.max.x = fill.min.x + fill.width() * (day_total as f32 / max_day as f32);
                        ui.painter().rect_filled(fill, 3.0, MID_BLUE);
                        ui.add_sized([96.0, 18.0], egui::Label::new(format_bytes(day_total)));
                        ui.label(RichText::new(format!("D {} / U {}", format_bytes(*down), format_bytes(*up))).color(pal().muted).size(12.0));
                    });
                    ui.add_space(4.0);
                }
            });
        });
        ui.add_space(12.0);
        // The month's per-app breakdown, from the same
        // persistent store (step 4) summed over the calendar
        // month — the Monthly page's answer to Top
        // Applications.
        let month_apps = self.stats.apps_current_month();
        Self::card(ui, |ui| {
            Self::card_label(ui, "Applications — this month", pal().muted);
            ui.add_space(6.0);
            if month_apps.is_empty() {
                ui.label(RichText::new("No per-app usage recorded this month yet — it builds up while the measurement engine runs.").color(pal().muted));
            }
            self.app_usage_rows(ui, &month_apps, 10);
        });
    }

    /// Statistics page: totals over recorded history.
    fn statistics_page(&mut self, ui: &mut egui::Ui) {
        self.usage_overview_cards(ui);
        let (ad, au) = self.stats.total_all();
        let total_all: u64 = ad.saturating_add(au);
        let (td, tu) = self.stats.today();
        let last7: u64 = self
            .stats
            .last_days(7)
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.1).saturating_add(d.2));
        let (md, mu) = self.stats.current_month();
        ui.columns(4, |cols| {
            for (i, (label, value)) in [
                ("Today", td.saturating_add(tu)),
                ("Last 7 days", last7),
                ("This month", md.saturating_add(mu)),
                ("All recorded", total_all),
            ]
            .iter()
            .enumerate()
            {
                Self::card(&mut cols[i], |ui| {
                    ui.set_min_height(64.0);
                    Self::card_label(ui, label, pal().muted);
                    ui.add_space(4.0);
                    ui.label(RichText::new(format_bytes(*value)).size(23.0).strong().color(pal().text));
                });
            }
        });
        ui.add_space(12.0);
        let days14 = self.stats.last_days(14);
        let max_day = days14
            .iter()
            .map(|d| d.1.saturating_add(d.2))
            .max()
            .unwrap_or(1)
            .max(1);
        Self::card(ui, |ui| {
            Self::card_label(ui, "Last 14 days", pal().muted);
            ui.add_space(6.0);
            for (date, down, up) in days14.iter().rev() {
                let day_total = down.saturating_add(*up);
                ui.horizontal(|ui| {
                    ui.add_sized([86.0, 18.0], egui::Label::new(date.as_str()));
                    let w = (ui.available_width() - 210.0).max(60.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 3.0, pal().card_inner);
                    let mut fill = rect;
                    fill.max.x = fill.min.x + fill.width() * (day_total as f32 / max_day as f32);
                    ui.painter().rect_filled(fill, 3.0, MID_BLUE);
                    ui.add_sized([96.0, 18.0], egui::Label::new(format_bytes(day_total)));
                });
                ui.add_space(4.0);
            }
        });
    }

}

/// Queue a firewall apply for a block toggle on a worker thread
/// (the UAC prompt must not freeze the UI thread). The outcome
/// lands in `slot` as (message, is_error) for the banner area.
fn queue_firewall(
    slot: &Arc<Mutex<Option<(String, bool)>>>,
    states: &Arc<Mutex<std::collections::HashMap<String, FwState>>>,
    exe_path: &str,
    name: &str,
    blocked: bool,
) {
    let slot = slot.clone();
    let states = states.clone();
    let exe = exe_path.to_string();
    let name = name.to_string();
    // The pending mark lands on the caller's thread, so the
    // row's state dot flips the moment the user clicks.
    if let Ok(mut m) = states.lock() {
        m.insert(exe.clone(), FwState::Pending);
    }
    std::thread::spawn(move || {
        let result = fluxlimiter::firewall::set_blocked(&exe, blocked);
        let note = match &result {
            Ok(path) => (
                if blocked {
                    format!("{name} blocked in Windows Firewall ({path}). Connections already open are not cut - test with a new site.")
                } else {
                    format!("{name} unblocked in Windows Firewall.")
                },
                false,
            ),
            Err(e) => (
                format!("Firewall rule NOT applied for {name}: {e}. The rule itself is saved."),
                true,
            ),
        };
        if let Ok(mut m) = states.lock() {
            m.insert(
                exe.clone(),
                if result.is_ok() {
                    FwState::Applied
                } else {
                    FwState::Failed
                },
            );
        }
        if let Ok(mut s) = slot.lock() {
            *s = Some(note);
        }
    });
}

/// Right-click menu for an application row (table and Top
/// Applications alike), NetLimiter-style: jump to the file in
/// Explorer, open its Properties sheet, copy its path, block it.
/// Inside a popup menu the items read as plain rows,
/// not capsules: the theme's per-widget capsule fill
/// and line are stripped and only a hover highlight
/// remains (the user's call, 2026-11-23 — the menu
/// "was not styled right").
fn menu_item_style(ui: &mut egui::Ui) {
    ui.style_mut().spacing.item_spacing = egui::vec2(0.0, 2.0);
    ui.style_mut().spacing.button_padding = egui::vec2(10.0, 5.0);
    let v = &mut ui.style_mut().visuals;
    for w in [&mut v.widgets.inactive, &mut v.widgets.active] {
        w.bg_fill = Color32::TRANSPARENT;
        w.weak_bg_fill = Color32::TRANSPARENT;
        w.bg_stroke = Stroke::NONE;
        w.rounding = egui::Rounding::same(6.0);
    }
    v.widgets.hovered.bg_fill = cap_hover();
    v.widgets.hovered.weak_bg_fill = cap_hover();
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.hovered.rounding = egui::Rounding::same(6.0);
}

fn menu_row(ui: &mut egui::Ui, text: &str, color: Color32, danger: bool, enabled: bool) -> bool {
    let w = ui.available_width().max(180.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 28.0),
        if enabled { egui::Sense::click() } else { egui::Sense::hover() },
    );
    if enabled && resp.hovered() {
        ui.painter().rect_filled(
            rect,
            6.0,
            if danger { danger_bg() } else { cap_hover() },
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fg = if enabled { color } else { pal().muted.gamma_multiply(0.5) };
    ui.painter().text(
        egui::pos2(rect.min.x + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(13.0),
        fg,
    );
    enabled && resp.clicked()
}

fn menu_divider(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    let r = ui.available_rect_before_wrap();
    let y = ui.cursor().min.y;
    ui.painter().line_segment(
        [egui::pos2(r.min.x + 6.0, y), egui::pos2(r.max.x - 6.0, y)],
        Stroke::new(1.0_f32, pal().row_line),
    );
    ui.add_space(4.0);
}

fn app_context_menu(
    resp: &egui::Response,
    app: &AppTraffic,
    rules: &mut RulesStore,
    fw_result: &Arc<Mutex<Option<(String, bool)>>>,
    fw_states: &Arc<Mutex<std::collections::HashMap<String, FwState>>>,
    quick: &mut Option<QuickLimit>,
) {
    if app.exe_path.is_empty() {
        return;
    }
    let mut rule = rules.get_or_default(&app.exe_path, &app.name);
    let blocked = rule.blocked;
    let exe = app.exe_path.clone();
    resp.context_menu(|ui| {
        menu_item_style(ui);
        ui.set_min_width(184.0);
        // Two-page menu (the user's "Add to profile", v0.4.1):
        // the main rows, or the profile picker. The page flag
        // lives in temp memory keyed by the app path and goes
        // stale a few frames after the menu closes, so a fresh
        // right-click always starts on the main page.
        let page_id = egui::Id::new("ctx-profile-page");
        let frame = ui.input(|i| i.time);
        let on_profiles = ui.data_mut(|d| {
            let v = d.get_temp_mut_or_default::<(String, bool, f64)>(page_id);
            if v.0 != exe || frame > v.2 + 0.75 {
                v.1 = false;
            }
            v.0 = exe.clone();
            v.2 = frame;
            v.1
        });
        ui.add_space(2.0);
        if on_profiles {
            if menu_row(ui, "\u{2039} Back", pal().nav_text, false, true) {
                ui.data_mut(|d| {
                    d.get_temp_mut_or_default::<(String, bool, f64)>(page_id).1 = false;
                });
            }
            menu_divider(ui);
            let active = rules.active_profile();
            // Unrestricted is not a target: it is the no-limits
            // mode, and activating it wipes its set by design.
            for id in [ProfileId::Gaming, ProfileId::Work, ProfileId::Balanced] {
                let is_active = id == active;
                let has_rule = !rules.get_in_profile(id, &exe, &app.name).is_empty();
                let mut label = id.label().to_string();
                if is_active {
                    label.push_str(" (current)");
                } else if has_rule {
                    label.push_str(" \u{2713}");
                }
                if menu_row(ui, &label, pal().text, false, !is_active) {
                    if rule.is_empty() {
                        // Nothing to copy yet: open Quick Limit
                        // aimed at that profile, seeded with
                        // whatever it already holds for this app.
                        let seed = rules.get_in_profile(id, &exe, &app.name);
                        let mut q = QuickLimit::from_rule(&seed);
                        q.target = Some(id);
                        *quick = Some(q);
                    } else {
                        rules.set_in_profile(id, rule.clone());
                    }
                    ui.close_menu();
                }
            }
            ui.add_space(2.0);
            return;
        }
        if menu_row(ui, "Set limit...", pal().text, false, true) {
            *quick = Some(QuickLimit::from_rule(&rule));
            ui.close_menu();
        }
        if menu_row(ui, "Add to profile \u{203a}", pal().text, false, true) {
            ui.data_mut(|d| {
                let v = d.get_temp_mut_or_default::<(String, bool, f64)>(page_id);
                v.0 = exe.clone();
                v.1 = true;
                v.2 = frame;
            });
        }
        menu_divider(ui);
        if menu_row(ui, "Open file location", pal().nav_text, false, fluxlimiter::shell_actions::AVAILABLE) {
            fluxlimiter::shell_actions::open_file_location(&exe);
            ui.close_menu();
        }
        if menu_row(ui, "Properties", pal().nav_text, false, fluxlimiter::shell_actions::AVAILABLE) {
            fluxlimiter::shell_actions::file_properties(&exe);
            ui.close_menu();
        }
        if menu_row(ui, "Copy path", pal().nav_text, false, true) {
            ui.ctx().copy_text(exe.clone());
            ui.close_menu();
        }
        menu_divider(ui);
        if menu_row(ui, if blocked { "Unblock" } else { "Block" }, danger_text(), true, true) {
            rule.blocked = !blocked;
            rules.set(rule.clone());
            queue_firewall(fw_result, fw_states, &app.exe_path, &app.name, !blocked);
            ui.close_menu();
        }
        ui.add_space(2.0);
    });
}


impl eframe::App for FluxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Apply a theme change (or the saved theme at
        // startup): flip the palette static and hand egui
        // its matching widget colours. Applying is not
        // persisting — the watchers below save only real
        // changes, so a plain launch no longer rewrites
        // settings.json.
        if self.theme_dirty {
            LIGHT_MODE.store(
                self.light_mode,
                std::sync::atomic::Ordering::Relaxed,
            );
            ctx.set_visuals(theme_visuals(self.light_mode));
            self.theme_dirty = false;
        }
        // Engine sync (v0.6.0): once a second, rebuild the
        // desired limit map from the ACTIVE profile's rules
        // and hand it to the engine-link worker when it
        // changed. Diffing here — instead of hooking every
        // edit site — means quick-limit saves, panel edits,
        // dashboard dropdowns and profile activations all
        // reach the service's engine with no per-site code.
        if self.engine_sync_at.elapsed() >= std::time::Duration::from_secs(1) {
            self.engine_sync_at = Instant::now();
            let desired: engine_client::DesiredLimits = self
                .rules
                .all()
                .into_iter()
                .filter(|r| r.has_limit() && !r.exe_path.is_empty())
                .map(|r| {
                    (
                        r.exe_path.to_lowercase(),
                        (r.limit_down_kbps, r.limit_up_kbps),
                    )
                })
                .collect();
            if desired != self.engine_sent {
                if self.engine_tx.send(desired.clone()).is_ok() {
                    self.engine_sent = desired;
                }
            }
        }
        // Keep the native title bar in the app's theme
        // (retried until the window exists and after every
        // theme flip).
        #[cfg(windows)]
        if self.titlebar_theme != Some(!self.light_mode)
            && set_titlebar_theme(!self.light_mode)
        {
            self.titlebar_theme = Some(!self.light_mode);
        }
        // Persist a preference whenever it actually flips
        // (Settings toggles or the strip menus) — bits are
        // the default since v0.2.7, bytes the opt-out; the
        // strip's visibility is a preference since v0.3.7.
        if self.use_bits != self.bits_saved {
            self.bits_saved = self.use_bits;
            self.persist_settings();
        }
        if self.light_mode != self.light_saved {
            self.light_saved = self.light_mode;
            self.persist_settings();
        }
        if self.show_strip != self.strip_saved {
            self.strip_saved = self.show_strip;
            self.persist_settings();
        }
        let polled = self.poll_if_due();
        ctx.request_repaint_after(Duration::from_millis(250));
        // Sync the taskbar dock on a poll (its speed
        // strings change then) or when a preference it
        // mirrors flips — not on every frame.
        #[cfg(windows)]
        {
            let dock_now = (self.use_bits, self.light_mode, self.show_strip);
            if polled || dock_now != self.dock_state {
                self.dock_state = dock_now;
                self.sync_dock();
            }
        }
        // Pick up any finished firewall apply for the note line.
        if let Some(note) = self.fw_result.lock().ok().and_then(|mut s| s.take()) {
            self.fw_note = Some(note);
        }
        // Drain any request from the strip's right-click menu.
        if let Some(action) = self.strip_action.lock().ok().and_then(|mut s| s.take()) {
            match action {
                StripAction::FocusMain => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                StripAction::ToggleBits => self.use_bits = !self.use_bits,
                StripAction::HideStrip => self.show_strip = false,
                StripAction::Exit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.taskbar_strip(ctx);
        self.quick_limit_window(ctx);
        self.monthly_edit_window(ctx);

        // The honest enforcement note, as a floating window the
        // user can dismiss with its X (the dismissal persists)
        // instead of a permanent banner eating page space.
        if !self.notice_dismissed {
            let mut open = true;
            egui::Window::new("Please note")
                .open(&mut open)
                .anchor(egui::Align2::RIGHT_TOP, [-16.0, 64.0])
                .collapsible(false)
                .resizable(false)
                .frame(
                    egui::Frame::window(&ctx.style())
                        .fill(pal().amber_bg)
                        .stroke(Stroke::new(1.0_f32, AMBER)),
                )
                .show(ctx, |ui| {
                    ui.set_max_width(320.0);
                    ui.label(
                        RichText::new("Limits are enforced by the built-in engine while FluxLimiter runs as administrator (or by the FluxLimiter service when it is the one running). Blocking applies a Windows Firewall rule; you will be asked for admin approval.")
                            .color(AMBER)
                            .size(12.0),
                    );
                });
            if !open {
                self.notice_dismissed = true;
                self.persist_settings();
            }
        }

        // Load the real app icon as a texture once (same RGBA bytes
        // as the window icon); the sidebar shows it instead of a
        // hand-drawn copy of the mark.
        if self.logo.is_none() {
            let rgba = b85_decode(include_str!("../assets/icon_rgba.b85"));
            if rgba.len() == 64 * 64 * 4 {
                let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], &rgba);
                self.logo = Some(ctx.load_texture(
                    "fluxlimiter-logo",
                    image,
                    egui::TextureOptions::default(),
                ));
            }
        }
        let logo = self.logo.clone();

        // ---------- sidebar ----------
        egui::SidePanel::left("sidebar")
            .exact_width(236.0)
            .frame(
                egui::Frame::none()
                    .fill(pal().sidebar)
                    .inner_margin(egui::Margin { left: 8.0, right: 8.0, top: 14.0, bottom: 0.0 }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Logo mark: the project's real icon (blue tile,
                    // three ascending white bars, from the reference
                    // design in the repo). The drawn tile below is
                    // only a fallback if the texture failed to load.
                    match &logo {
                        Some(tex) => {
                            ui.add(egui::Image::new((tex.id(), Vec2::new(34.0, 34.0))));
                        }
                        None => {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(34.0, 34.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 8.0, Color32::from_rgb(19, 35, 63));
                            let base = rect.max.y - 7.0;
                            for (i, h) in [8.0_f32, 13.0, 18.0].iter().enumerate() {
                                let bx = rect.min.x + 7.0 + i as f32 * 8.0;
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(bx, base - h),
                                        egui::pos2(bx + 5.0, base),
                                    ),
                                    1.5,
                                    Color32::WHITE,
                                );
                            }
                        }
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("FluxLimiter").size(15.0).strong().color(pal().text));
                        ui.label(RichText::new("Network control").color(pal().muted).size(12.0));
                    });
                });
                ui.add_space(10.0);
                // Unified sidebar (concept redesign): one sectioned
                // list -- Monitor, Status, Control, Profiles, System --
                // each row a coloured concept icon, a label and a
                // muted count. Category and status rows open the
                // Applications page with that filter applied.
                let now = ctx.input(|i| i.time);
                let apps_n = self.snap.apps.len();
                let mut user_n = 0usize;
                let mut sys_n = 0usize;
                let mut status_n = [0usize; 4];
                for a in &self.snap.apps {
                    if app_category(a) == "System" {
                        sys_n += 1;
                    } else {
                        user_n += 1;
                    }
                    for st in 1..=3u8 {
                        if self.app_state_matches(a, st) {
                            status_n[st as usize] += 1;
                        }
                    }
                }
                let rules_n = self.rules.len();
                let blocked_rules = self.rules.all().iter().filter(|r| r.blocked).count();
                let active_profile = self.rules.active_profile();
                let cnt = |n: usize| if n > 0 { n.to_string() } else { String::new() };

                struct Row {
                    target: NavTarget,
                    icon: &'static str,
                    tone: &'static str,
                    label: String,
                    count: String,
                    indent: f32,
                    ok_count: bool,
                }
                let row = |target, icon, tone, label: &str, count: String, indent: f32| Row {
                    target,
                    icon,
                    tone,
                    label: label.to_string(),
                    count,
                    indent,
                    ok_count: false,
                };
                let mut sections: Vec<(&str, Vec<Row>)> = vec![
                    (
                        "MONITOR",
                        vec![
                            row(NavTarget::Page(Page::Dashboard), "dash", "blue", "Dashboard", String::new(), 0.0),
                            row(NavTarget::Page(Page::Applications), "all", "blue", "All Applications", cnt(apps_n), 0.0),
                            row(NavTarget::Cat(1), "user", "blue", "User", cnt(user_n), 18.0),
                            row(NavTarget::Cat(2), "sys", "muted", "System", cnt(sys_n), 18.0),
                            // No count here: the per-app counts are
                            // IPv4 only while the Connections page
                            // lists IPv4 and IPv6, so a number here
                            // would disagree with the page.
                            row(NavTarget::Page(Page::Connections), "conn", "teal", "Connections", String::new(), 0.0),
                            row(NavTarget::Page(Page::Flow), "flow", "teal", "Flow", String::new(), 0.0),
                            row(NavTarget::Page(Page::Statistics), "stats", "yellow", "Statistics", String::new(), 0.0),
                            row(NavTarget::Page(Page::Monthly), "cal", "yellow", "Monthly Usage", String::new(), 0.0),
                        ],
                    ),
                    (
                        "STATUS",
                        vec![
                            row(NavTarget::Status(1), "limit", "orange", "Limited", cnt(status_n[1]), 0.0),
                            row(NavTarget::Status(2), "block", "red", "Blocked", cnt(status_n[2]), 0.0),
                            row(NavTarget::Status(3), "idle", "muted", "Idle", cnt(status_n[3]), 0.0),
                        ],
                    ),
                    (
                        "CONTROL",
                        vec![
                            row(NavTarget::Page(Page::Rules), "rules", "purple", "Rules", cnt(rules_n), 0.0),
                            row(NavTarget::Page(Page::Firewall), "fw", "green", "Firewall", cnt(blocked_rules), 0.0),
                        ],
                    ),
                    ("PROFILES", Vec::new()),
                    (
                        "SYSTEM",
                        vec![row(NavTarget::Page(Page::Settings), "opts", "muted", "Settings", String::new(), 0.0)],
                    ),
                ];
                for id in ProfileId::ALL {
                    let active = id == active_profile;
                    sections[3].1.push(Row {
                        ok_count: active,
                        ..row(
                            NavTarget::Profile(id),
                            "prof",
                            "purple",
                            id.label(),
                            if active { "Active".to_string() } else { String::new() },
                            0.0,
                        )
                    });
                }
                sections[3].1.push(row(NavTarget::Page(Page::Profiles), "edit", "muted", "Manage profiles", String::new(), 0.0));

                // Which row shows as selected.
                let current = match self.page {
                    Page::Applications if self.app_status > 0 => NavTarget::Status(self.app_status),
                    Page::Applications if self.app_cat > 0 => NavTarget::Cat(self.app_cat),
                    p => NavTarget::Page(p),
                };

                const ROW_H: f32 = 30.0;
                let status_h = 150.0;
                let mut clicked: Option<NavTarget> = None;
                egui::ScrollArea::vertical()
                    .id_salt("sidebar-nav")
                    .max_height((ui.available_height() - status_h).max(120.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let mut rects: Vec<(egui::Rect, usize, usize)> = Vec::new();
                        let mut sel_rect: Option<egui::Rect> = None;
                        // The pill animates in content coordinates
                        // (relative to the list's top), so scrolling
                        // the sidebar moves it with its row instead
                        // of making it ease after the row.
                        let origin_y = ui.cursor().min.y;
                        for (si, (title, rows)) in sections.iter().enumerate() {
                            ui.add_space(if si == 0 { 2.0 } else { 12.0 });
                            ui.label(RichText::new(*title).size(11.0).strong().color(pal().muted));
                            ui.add_space(4.0);
                            for (ri, r) in rows.iter().enumerate() {
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), ROW_H),
                                    egui::Sense::click(),
                                );
                                if resp.clicked() {
                                    clicked = Some(r.target);
                                }
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let resp = if let NavTarget::Profile(id) = r.target {
                                    if id == active_profile {
                                        resp.on_hover_text("The active profile")
                                    } else {
                                        resp.on_hover_text("Open Profiles to activate this profile")
                                    }
                                } else if r.target == NavTarget::Status(2) {
                                    resp.on_hover_text("Running apps that are blocked. Every block, running or not, is on the Firewall page.")
                                } else {
                                    resp
                                };
                                if r.target == current {
                                    sel_rect = Some(rect);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, 5.0, pal().nav_hov);
                                }
                                rects.push((rect, si, ri));
                                ui.add_space(2.0);
                            }
                        }
                        // Sliding selection: the selected-row box
                        // eases to its new row (~0.16 s, ease-out),
                        // retargeting from where it is mid-flight.
                        #[derive(Clone, Copy, Default)]
                        struct PillAnim {
                            from: f32,
                            to: f32,
                            start: f64,
                            init: bool,
                        }
                        if let Some(target) = sel_rect {
                            let ty = target.min.y - origin_y;
                            let (pill_rel, animating) = ctx.data_mut(|d| {
                                let anim = d.get_temp_mut_or_default::<PillAnim>(egui::Id::new("nav-pill-anim"));
                                if !anim.init {
                                    anim.from = ty;
                                    anim.to = ty;
                                    anim.init = true;
                                }
                                if (anim.to - ty).abs() > 0.5 {
                                    let t = ((now - anim.start) / 0.16).clamp(0.0, 1.0) as f32;
                                    let e = 1.0 - (1.0 - t).powi(3);
                                    anim.from += (anim.to - anim.from) * e;
                                    anim.to = ty;
                                    anim.start = now;
                                }
                                let t = ((now - anim.start) / 0.16).clamp(0.0, 1.0) as f32;
                                let e = 1.0 - (1.0 - t).powi(3);
                                (anim.from + (anim.to - anim.from) * e, t < 1.0)
                            });
                            // Repaint outside data_mut: requesting it
                            // inside re-locks the context (deadlock).
                            if animating {
                                ctx.request_repaint();
                            }
                            let pill = egui::Rect::from_min_size(egui::pos2(target.min.x, origin_y + pill_rel), target.size());
                            let painter = ui.painter();
                            painter.rect_filled(pill, 5.0, pal().nav_sel);
                            painter.rect_stroke(pill, 5.0, Stroke::new(1.0_f32, sel_border()));
                            // The concept's 3 px accent bar at the
                            // sidebar's left edge.
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(pill.min.x - 8.0, pill.min.y + 7.0),
                                egui::pos2(pill.min.x - 5.0, pill.max.y - 7.0),
                            );
                            painter.rect_filled(
                                bar,
                                egui::Rounding { nw: 0.0, sw: 0.0, ne: 3.0, se: 3.0 },
                                tone("blue"),
                            );
                        }
                        let painter = ui.painter();
                        for (rect, si, ri) in rects {
                            let r = &sections[si].1[ri];
                            let selected = r.target == current;
                            let x0 = rect.min.x + 8.0 + r.indent;
                            // Icon "pop" right after navigation:
                            // scales up from 0.72 with a slight
                            // ease-out-back overshoot (0.30 s).
                            let mut scale = 1.0;
                            if selected && self.nav_pop_target == r.target {
                                let t = ((now - self.nav_pop_start) / 0.30).clamp(0.0, 1.0) as f32;
                                if t < 1.0 {
                                    let u = t - 1.0;
                                    let f = 1.0 + 2.70158 * u * u * u + 1.70158 * u * u;
                                    scale = 0.72 + 0.28 * f;
                                    ctx.request_repaint();
                                }
                            }
                            let icon_rect = egui::Rect::from_center_size(
                                egui::pos2(x0 + 8.0, rect.center().y),
                                Vec2::splat(16.0 * scale),
                            );
                            icons::paint(painter, r.icon, icon_rect, tone(r.tone), 2.0);
                            let fg = if selected { pal().text } else { pal().nav_text };
                            let font = egui::FontId::proportional(13.0);
                            let right = if r.count.is_empty() {
                                rect.max.x - 8.0
                            } else {
                                let cfont = egui::FontId::proportional(12.0);
                                let ccol = if r.ok_count { ok_text() } else { pal().muted };
                                let g = painter.text(
                                    egui::pos2(rect.max.x - 10.0, rect.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    &r.count,
                                    cfont,
                                    ccol,
                                );
                                g.min.x - 8.0
                            };
                            // Label, elided to the space left of
                            // the count.
                            let max_w = (right - (x0 + 26.0)).max(10.0);
                            let mut job = egui::text::LayoutJob::simple_singleline(r.label.clone(), font, fg);
                            job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
                            let galley = ctx.fonts(|f| f.layout_job(job));
                            let pos = egui::pos2(x0 + 26.0, rect.center().y - galley.size().y / 2.0);
                            if selected {
                                // Faux-bold for the selected label (the
                                // concept's weight 700): a second pass a
                                // fraction of a pixel to the right.
                                painter.galley(pos + Vec2::new(0.45, 0.0), galley.clone(), fg);
                            }
                            painter.galley(pos, galley, fg);
                        }
                    });
                if let Some(t) = clicked {
                    self.navigate(t, now);
                }

                // Status block pinned toward the bottom of the sidebar.
                ui.allocate_space(Vec2::new(1.0, (ui.available_height() - 138.0).max(8.0)));
                egui::Frame::none()
                    .fill(pal().card)
                    .stroke(Stroke::new(1.0_f32, pal().border))
                    .rounding(8.0)
                    .shadow(card_shadow())
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        Self::card_label(ui, "Status", pal().muted);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mode").color(pal().muted));
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, GREEN);
                            ui.label(RichText::new("Standalone").color(pal().text).strong());
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Enforcement").color(pal().muted));
                            // Live from the engine link
                            // (v0.6.0): ON only while the
                            // service's engine is connected
                            // and actually enforcing.
                            let (eng_on, _) = self
                                .engine_view
                                .lock()
                                .map(|v| (v.connected && v.running, v.error.clone()))
                                .unwrap_or((false, None));
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, if eng_on { CYAN } else { AMBER });
                            ui.label(
                                RichText::new(if eng_on { "ON" } else { "OFF" })
                                    .color(if eng_on { down_col() } else { amber_text() })
                                    .strong(),
                            );
                        });
                        let (eng_connected, eng_local, eng_has_err) = self
                            .engine_view
                            .lock()
                            .map(|v| (v.connected, v.local, v.error.is_some()))
                            .unwrap_or((false, false, false));
                        ui.label(
                            RichText::new(if eng_connected && eng_local {
                                "Limits are enforced by the built-in engine (WinDivert)."
                            } else if eng_connected {
                                "Limits are enforced by the service engine (WinDivert)."
                            } else if eng_has_err {
                                "Limits are saved, not enforced."
                            } else {
                                "Service offline — limits are saved, not enforced."
                            })
                                .color(pal().muted)
                                .size(12.0),
                        );
                        if let Some(e) = self
                            .engine_view
                            .lock()
                            .ok()
                            .and_then(|v| v.error.clone())
                        {
                            ui.label(
                                RichText::new(e).color(warn_text()).size(11.5),
                            );
                        }
                    });
                ui.add_space(10.0);
            });

        // ---------- main column ----------
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal().bg).inner_margin(18.0))
            .show(ctx, |ui| {
            // Premium Blue background gradient (the user's
            // token set, 2026-11-25): a real gradient mesh
            // behind the page content. The frame's flat fill
            // stays underneath as the base tone; light mode
            // keeps its flat pale background.
            if !self.light_mode {
                let r = ui.max_rect().expand(18.0);
                paint_bg_gradient(ui.painter(), r);
            }
            ui.horizontal(|ui| {
                // Title and subtitle share one line (the
                // user's word, 2026-11-24): the small
                // subtitle used to sit on its own line
                // under the title, leaving a tall empty
                // band at the top of every page. One
                // LayoutJob label (his notes, the same
                // day): the subtitle span is bottom-
                // aligned onto the title's baseline —
                // centre-aligned it floated mid-height,
                // and a bottom-aligned layout row is
                // the height-stealing trap.
                let (icon, icon_tone) = match (self.page, self.app_status, self.app_cat) {
                    (Page::Applications, 1, _) => ("limit", "orange"),
                    (Page::Applications, 2, _) => ("block", "red"),
                    (Page::Applications, 3, _) => ("idle", "muted"),
                    (Page::Applications, _, 1) => ("user", "blue"),
                    (Page::Applications, _, 2) => ("sys", "muted"),
                    (p, _, _) => page_icon(p),
                };
                let (ir, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                icons::paint(ui.painter(), icon, ir, tone(icon_tone), 2.0);
                ui.add_space(2.0);
                let title = match (self.page, self.app_status, self.app_cat) {
                    (Page::Applications, 1, _) => "Limited Applications",
                    (Page::Applications, 2, _) => "Blocked Applications",
                    (Page::Applications, 3, _) => "Idle Applications",
                    (Page::Applications, _, 1) => "User Applications",
                    (Page::Applications, _, 2) => "System Applications",
                    (p, _, _) => p.title(),
                };
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    title,
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(23.0),
                        color: pal().text,
                        ..Default::default()
                    },
                );
                job.append(
                    self.page.subtitle(),
                    10.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(13.5),
                        color: pal().muted,
                        valign: egui::Align::Max,
                        ..Default::default()
                    },
                );
                ui.add(egui::Label::new(job).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                  if self.page != Page::Dashboard {
                    // The other pages keep the LIVE capsule.
                    // (The Dashboard's Network card moved
                    // into the KPI row, approved 2026-11-23,
                    // so its header keeps just the title.)
                    // Live indicator in the standard
                    // capsule (the soft-glass degree the
                    // user set as the app-wide reference).
                    egui::Frame::none()
                        .fill(cap_fill())
                        .stroke(Stroke::new(1.0_f32, cap_stroke()))
                        .rounding(egui::Rounding::same(10.0))
                        .inner_margin(egui::Margin::symmetric(11.0, 4.0))
                        .show(ui, |ui| {
                    ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
                                let pulse = (ui.input(|i| i.time * 2.5).sin().abs() as f32).clamp(0.0, 1.0);
                                ui.painter().circle_filled(rect.center(), 3.5 + 2.0 * pulse, CYAN.gamma_multiply(0.25 * (1.0 - pulse * 0.4)));
                                ui.painter().circle_filled(rect.center(), 3.5, CYAN);
                                ui.label(RichText::new("LIVE").color(down_col()).size(11.0).strong());
                                ui.label(
                                    RichText::new(format!(
                                        "{} apps active",
                                        // The list now keeps every
                                        // app seen this session; the
                                        // pill counts the ones with
                                        // live connections.
                                        self.snap.apps.iter().filter(|a| a.connections > 0).count()
                                    ))
                                        .color(pal().muted)
                                        .size(12.0),
                                );
                    });
                    });
                  }
                });
            });
            ui.add_space(10.0);

            if let Some((note, is_error)) = &self.fw_note {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(note)
                        .color(if *is_error { RED } else { GREEN })
                        .size(12.5),
                );
            }
            ui.add_space(12.0);

            match self.page {
                Page::Dashboard => self.dashboard_body(ui),
                Page::Applications => self.applications_page(ui),
                Page::Flow => self.flow_page(ui),
                Page::Rules => self.rules_page(ui),
                Page::Profiles => self.profiles_page(ui),
                Page::Monthly => self.monthly_page(ui),
                Page::Statistics => self.statistics_page(ui),
                Page::Settings => self.settings_page(ui),
                Page::Connections => self.connections_page(ui),
                Page::Firewall => self.firewall_page(ui),
            }
        });
    }
}
