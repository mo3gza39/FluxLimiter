#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! FluxLimiter - entirely-Rust edition.
//!
//! Layout follows the concept design: a menu bar, a sectioned
//! sidebar (Monitor, Status, Control, Options), the page in the
//! middle (Applications is home) and a status bar. Plus the
//! taskbar speed dock. Speeds and limits are KB/s by the user's
//! decision (settings can switch the speed display to bits).
//!
//! Design language: one card style (fill + 1px border + rounding),
//! small muted labels over large values, real sparklines from the
//! measured 1-second samples, the engine's real state in the
//! status bar, and vector icons (egui's default font has no
//! arrow/emoji glyphs).

use eframe::egui;
use egui::{Color32, RichText, Stroke, Vec2};
use fluxlimiter::format::{format_bytes, format_speed, limit_label, parse_limit, parse_limit_kbps, LimitText, LIMIT_PRESETS_KBPS};
use fluxlimiter::monitor::{AppTraffic, NetworkMonitor, Snapshot};
use fluxlimiter::connections::{endpoint, ConnRow};
use fluxlimiter::rules::{ProfileId, Rule, RulesStore};
use fluxlimiter::stats::StatsStore;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod engine_client;
#[cfg(windows)]
mod engine_service;
mod apps_page;
mod gate;
mod icons;
mod pages;
mod taskbar_dock;
mod updater;
mod net_usage;
#[cfg(windows)]
mod winsvc;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod about_page;
mod decor;

/// The application icon (64x64 RGBA).
fn app_icon() -> egui::IconData {
    let rgba = include_bytes!("../assets/icon.rgba");
    if rgba.len() == 64 * 64 * 4 {
        egui::IconData { rgba: rgba.to_vec(), width: 64, height: 64 }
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
    Today,
}

/// The sidebar's main pages.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Applications,
    Rules,
    Profiles,
    Statistics,
    Settings,
    Connections,
    Firewall,
    Issues,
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
    /// Open a ready-made profile on the Profiles page.
    Profile(ProfileId),
    /// The sidebar's Profiles entry: opens / closes the list
    /// of modes under it.
    ProfilesMenu,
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
    ToggleQuickPanel,
    HideStrip,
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
    row_line: Color32,
    muted: Color32,
    text: Color32,
    dd_hover: Color32,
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
    sidebar: Color32::from_rgb(17, 19, 22),
    card: Color32::from_rgb(21, 23, 26),
    card_inner: Color32::from_rgb(26, 29, 33),
    tile: Color32::from_rgb(29, 32, 37),
    border: Color32::from_rgb(34, 37, 42),
    bar_track: Color32::from_rgb(35, 38, 43),
    tile_green: (Color32::from_rgb(23, 51, 35), Color32::from_rgb(29, 61, 40)),
    tile_blue: (Color32::from_rgb(27, 42, 64), Color32::from_rgb(34, 53, 83)),
    row_line: Color32::from_rgb(27, 30, 34),
    muted: Color32::from_rgb(141, 147, 155),
    text: Color32::from_rgb(230, 232, 235),
    dd_hover: Color32::from_rgb(29, 33, 38),
    nav_sel: Color32::from_rgb(27, 42, 64),
    nav_hov: Color32::from_rgb(29, 33, 38),
    nav_text: Color32::from_rgb(201, 205, 211),
};

const LIGHT_PALETTE: Palette = Palette {
    bg: Color32::from_rgb(243, 244, 246),
    sidebar: Color32::from_rgb(248, 249, 250),
    card: Color32::from_rgb(255, 255, 255),
    card_inner: Color32::from_rgb(243, 244, 246),
    tile: Color32::from_rgb(238, 240, 243),
    border: Color32::from_rgb(225, 228, 232),
    bar_track: Color32::from_rgb(232, 234, 237),
    tile_green: (Color32::from_rgb(223, 243, 230), Color32::from_rgb(203, 234, 214)),
    tile_blue: (Color32::from_rgb(224, 236, 251), Color32::from_rgb(207, 226, 250)),
    row_line: Color32::from_rgb(238, 240, 242),
    muted: Color32::from_rgb(95, 102, 112),
    text: Color32::from_rgb(29, 32, 37),
    dd_hover: Color32::from_rgb(236, 238, 241),
    nav_sel: Color32::from_rgb(224, 236, 251),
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


/// Theme-dependent concept token: (light, dark).
fn tok(light: (u8, u8, u8), dark: (u8, u8, u8)) -> Color32 {
    let (r, g, b) = if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) { light } else { dark };
    Color32::from_rgb(r, g, b)
}

/// Download accent in tables and KPIs: the concept's --green
/// (`.dl`); charts use `chart_down`.
fn down_col() -> Color32 {
    tok((31, 138, 76), (63, 185, 107))
}
/// Chart series (CVD-checked pair): --cdown / --cup.
fn chart_down() -> Color32 {
    tok((31, 111, 209), (76, 157, 255))
}
fn chart_up() -> Color32 {
    tok((192, 106, 20), (217, 130, 43))
}
/// --text2: secondary text (table headers, values).
fn text2() -> Color32 {
    tok((61, 67, 75), (201, 205, 211))
}
/// --muted2: tertiary text (paths, axis labels, shortcuts).
fn muted2() -> Color32 {
    tok((107, 114, 124), (141, 147, 155))
}
/// --ctrlb: control borders.
fn ctrlb() -> Color32 {
    tok((208, 212, 218), (42, 46, 52))
}
/// --bar: page head / toolbar tone.
fn bar_col() -> Color32 {
    tok((250, 251, 252), (17, 19, 22))
}
/// --table: table body tone.
fn table_col() -> Color32 {
    tok((255, 255, 255), (15, 17, 19))
}
/// --rowsel: the selected table row.
fn rowsel_col() -> Color32 {
    tok((227, 238, 252), (24, 38, 58))
}
/// --link.
fn link_col() -> Color32 {
    tok((31, 111, 209), (127, 182, 255))
}
/// Table header row tone (the concept's th on the panel).
fn th_col() -> Color32 {
    tok((243, 245, 248), (22, 24, 27))
}
/// --menu: dropdowns, popups and dialogs.
fn menu_col() -> Color32 {
    tok((255, 255, 255), (23, 25, 28))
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
    // Menus, popups and dialogs: the concept's --menu tone
    // with a --ctrlb line.
    v.window_fill = if light { Color32::WHITE } else { Color32::from_rgb(23, 25, 28) };
    v.window_stroke = Stroke::new(
        1.0_f32,
        if light { Color32::from_rgb(208, 212, 218) } else { Color32::from_rgb(42, 46, 52) },
    );
    v.selection.bg_fill = if light { Color32::from_rgb(227, 238, 252) } else { Color32::from_rgb(27, 42, 64) };
    v.hyperlink_color = if light { Color32::from_rgb(31, 111, 209) } else { Color32::from_rgb(127, 182, 255) };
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
    // Every widget wears the old limit capsule's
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

const MID_BLUE: Color32 = Color32::from_rgb(47, 111, 208); // concept --prim #2f6fd0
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
            if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) {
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
    fluxlimiter::error_log::install_panic_hook();
    // The service parts of this same exe (see winsvc.rs).
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--service") {
            winsvc::run_dispatcher();
            return Ok(());
        }
        if args.iter().any(|a| a == "--install-service") {
            std::process::exit(winsvc::install());
        }
        if args.iter().any(|a| a == "--uninstall-service") {
            std::process::exit(winsvc::uninstall());
        }
        if let Some(pos) = args.iter().position(|a| a == "--set-blocked") {
            let blocked = args.get(pos + 1).is_some_and(|v| v == "1");
            let exe = args.get(pos + 2).map(String::as_str).unwrap_or("");
            let roots = fluxlimiter::guard::ProtectedRoots::from_env(&winsvc::install_dir().to_string_lossy());
            if blocked && roots.contains(exe) {
                std::process::exit(2);
            }
            let code = match fluxlimiter::firewall::set_blocked(exe, blocked) {
                Ok(_) => 0,
                Err(_) => 1,
            };
            std::process::exit(code);
        }
        if let Some(pos) = args.iter().position(|a| a == "--set-endpoint-blocked") {
            let blocked = args.get(pos + 1).is_some_and(|v| v == "1");
            let ip = args.get(pos + 2).map(String::as_str).unwrap_or("");
            let tcp = match args.get(pos + 3).map(String::as_str) {
                Some("tcp") => Some(true),
                Some("udp") => Some(false),
                _ => None,
            };
            let port = args
                .get(pos + 4)
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|&p| p > 0);
            let code = match fluxlimiter::firewall::set_endpoint_blocked(ip, port, tcp, blocked) {
                Ok(()) => 0,
                Err(_) => 1,
            };
            std::process::exit(code);
        }
        // One window at a time: a second start (the Run entry,
        // a double-click) brings the running one forward.
        // A relaunch (after an update, or as administrator)
        // waits for the old window to close first.
        let after_update = args.iter().any(|a| a == "--after-update" || a == "--takeover");
        if !tray::claim_single_instance(after_update) {
            tray::show_existing_window();
            return Ok(());
        }
    }
    // An update staged for "on next start" installs here and
    // relaunches the new version.
    if updater::on_startup() {
        return Ok(());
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
/// the Monthly Usage page or Options).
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
    dock_font: DockFont,
    dock_font_saved: DockFont,
    /// The app pane under the Applications table: open or not,
    /// each app's last 60 s of (down, up) rates, and the
    /// selected app's usage (key, when, [today, 7 days, month]).
    detail_open: bool,
    app_hist: std::collections::HashMap<String, std::collections::VecDeque<(f32, f32)>>,
    detail_usage: Option<(String, Instant, [u64; 3])>,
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
    quota_alerts: fluxlimiter::quota_alerts::QuotaAlertConfig,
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
    /// The developer's GitHub picture, for the signature.
    dev_avatar: Option<egui::TextureHandle>,
    /// Per-executable icon textures (Explorer's icon for each
    /// app), loaded lazily and cached; `None` = no icon found.
    icon_cache: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    /// The apps-table row the user selected (its rule key:
    /// the exe path, "System", or "name:{name}"), whose
    /// detail pane shows under the table. None = no pane.
    selected_app: Option<String>,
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
    /// The connected Wi-Fi network (SSID, connected), read
    /// by a short-lived background thread for the status
    /// bar; refreshed at most every 20 s.
    net_info: Arc<Mutex<Option<(String, bool)>>>,
    /// Whether Windows reports the active connection as metered.
    net_metered: Arc<std::sync::atomic::AtomicBool>,
    /// In-flight guard so slow network queries never pile up threads.
    net_info_busy: Arc<std::sync::atomic::AtomicBool>,
    net_info_at: Option<Instant>,
    /// Non-blocking service status/version probe (never blocks UI thread).
    svc_probe_busy: Arc<std::sync::atomic::AtomicBool>,
    svc_probe_res: Arc<Mutex<Option<(winsvc::SvcState, Option<String>)>>>,
    /// Last settings.json save error (cleared on next successful save).
    settings_error: Option<String>,
    /// Last autostart Registry write error (cleared on next successful toggle).
    autostart_error: Option<String>,
    /// Last `(network_name_lower, connected, metered)` evaluated by
    /// auto-profile switching, so manual profile overrides aren't
    /// fought until the network actually changes.
    last_auto_net: Option<(String, bool, bool)>,
    /// Profiles page inputs for adding a network auto-switch rule.
    auto_net_input: String,
    auto_net_prof: ProfileId,
    /// The limiting-engine link (v0.6.0): the channel the
    /// periodic sync pushes the desired limit map into, the
    /// worker's live view of the service's engine, the map
    /// last pushed, and when the sync last ran.
    engine_tx: std::sync::mpsc::Sender<engine_client::DesiredLimits>,
    engine_view: Arc<Mutex<engine_client::EngineView>>,
    engine_sent: engine_client::DesiredLimits,
    engine_sync_at: Instant,
    /// The dock's drop tracker (see `gate.rs`).
    gate_drops: Mutex<gate::DropTracker>,
    /// Statistics period: 0 = this calendar month, else the
    /// last 7 or 30 days.
    stats_days: u8,
    /// The Rules page's selected rule (exe path).
    rules_sel: Option<String>,
    /// The Profiles page's selected profile.
    prof_sel: Option<ProfileId>,
    /// The Options page's tab.
    opt_tab: u8,
    /// Last seen error_log sequence (drives the unread dot on "Have an issue?").
    issues_seen_seq: u64,
    /// When the diagnostic report was last copied to clipboard.
    issues_copied_at: Option<Instant>,
    /// Results of the latest "Run diagnostics" check.
    diag_checks: Vec<pages::issues::DiagCheck>,
    /// Transient status message after exporting CSV / JSON or blocking an endpoint.
    export_note: Option<(Instant, String)>,
    /// Whether the right-click Tray Quick Panel flyout is currently open.
    quick_panel_open: bool,
    /// Tracks whether the Quick Panel received focus once (so click-outside closes it).
    quick_panel_seen_focus: bool,
    /// Inline speed limit editor state in the Applications Details panel:
    /// tracks `(app_key, limit_down_kbps, limit_up_kbps)` so external changes
    /// (table pill, toolbar, profile switch, Rules page) resync the text inputs.
    panel_lim_synced: (String, Option<u32>, Option<u32>),
    panel_lim_down: String,
    panel_lim_up: String,
    /// Connections page view mode (`true` = By app grouped, `false` = Flat list) and filters.
    conn_grouped: bool,
    conn_proto: u8,
    conn_state: u8,
    conn_collapsed: std::collections::HashSet<String>,
    /// Statistics page: optional selected day index in the clickable daily bar chart.
    stats_selected_day: Option<usize>,
    /// Whether the sidebar's Profiles entry is expanded.
    profiles_open: bool,
    /// Applications-table columns the user hid (gear menu).
    hidden_cols: Vec<String>,
    /// Updater: its state, whether its window is open, the
    /// version the user chose to skip, when the last daily
    /// check ran (unix seconds) and whether the running
    /// check was asked for (then "up to date" is shown too).
    upd: updater::Shared,
    upd_popup: bool,
    skip_version: String,
    last_update_check: u64,
    upd_manual: bool,
    /// The update window was shown and closed this run (so the
    /// daily check doesn't reopen it), and a repaint handle
    /// for the background workers.
    upd_seen: bool,
    /// When the last automatic check started (this run only):
    /// a failed check is retried after an hour, not a day.
    upd_try: Option<Instant>,
    /// An automatic check is running; record the day only once
    /// it succeeds.
    upd_auto_pending: bool,
    /// The "update the service" banner was put off this run.
    svc_banner_hidden: bool,
    ctx_handle: egui::Context,
    /// Usage per network, Windows' own per-network record
    /// being read in the background, when it was last read
    /// (the first read covers 31 days, later ones two), and
    /// the network the quota card shows ("" = the connected
    /// one, "*" = all networks).
    net_usage: net_usage::NetUsage,
    net_import: Arc<Mutex<Option<Vec<net_usage::WinRow>>>>,
    net_import_at: Option<Instant>,
    quota_net: String,
    /// Options > General: updates, tray and start-up.
    auto_update: bool,
    notify_update: bool,
    close_to_tray: bool,
    start_minimized: bool,
    /// Options > Appearance: the idle background decor.
    decor_on: bool,
    decor_grid: decor::GridStyle,
    decor: decor::Decor,
    /// The per-user Run entry exists (read from the registry).
    autostart: bool,
    /// When this run started (the first automatic update
    /// check waits about a minute).
    app_started: Instant,
    /// Tray icon: its click requests, whether it was started,
    /// and the version a notification was already shown for.
    tray_action: Arc<Mutex<Option<tray::TrayAction>>>,
    tray_started: bool,
    upd_notified: String,
    /// Quit for real (tray Exit, About's Exit) instead of
    /// closing to the tray.
    really_quit: bool,
    /// Opened with --minimized (the Run entry): hide to the
    /// tray once the window exists.
    hide_pending: bool,
    /// The FluxLimiter service: last known state, its version
    /// (when it answers), when it was last asked, and the
    /// install / remove job running behind a UAC prompt.
    svc_state: winsvc::SvcState,
    svc_version: Option<String>,
    svc_checked: Option<Instant>,
    svc_job: Arc<Mutex<Option<Result<i32, String>>>>,
    svc_busy: bool,
    svc_note: Option<(String, bool)>,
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
            dock_font: settings.dock_font.clone(),
            dock_font_saved: settings.dock_font.clone(),
            detail_open: settings.detail_open,
            hidden_cols: settings.hidden_cols.clone(),
            upd: Arc::new(Mutex::new(updater::Phase::Idle)),
            upd_popup: false,
            skip_version: settings.skip_version.clone(),
            last_update_check: settings.last_update_check,
            upd_manual: false,
            upd_seen: false,
            upd_try: None,
            upd_auto_pending: false,
            svc_banner_hidden: false,
            net_usage: net_usage::NetUsage::load_default(),
            net_import: Arc::new(Mutex::new(None)),
            net_import_at: None,
            quota_net: String::new(),
            ctx_handle: egui::Context::default(),
            app_hist: std::collections::HashMap::new(),
            detail_usage: None,
            light_mode: settings.light_mode,
            light_saved: settings.light_mode,
            theme_dirty: true,
            dock_state: (settings.use_bits, settings.light_mode, settings.show_strip),
            data_dir: fluxlimiter::rules::user_data_dir(),
            search: String::new(),
            sort_col: None,
            sort_asc: false,
            nav_pop_target: NavTarget::Page(Page::Applications),
            nav_pop_start: 0.0,
            quick_limit: None,
            monthly_limit_gb: if settings.monthly_limit_gb.is_finite() && settings.monthly_limit_gb > 0.0 { settings.monthly_limit_gb } else { 200.0 },
            cycle_day: settings.cycle_day.clamp(1, 31),
            quota_alerts: settings.quota_alerts,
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
            page: Page::Applications,
            logo: None,
            dev_avatar: None,
            icon_cache: std::collections::HashMap::new(),
            selected_app: None,
            app_cat: 0,
            app_status: 0,
            conn_search: String::new(),
            conn_cache: None,
            conn_job: Arc::new(Mutex::new(None)),
            conn_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            net_info: Arc::new(Mutex::new(None)),
            net_metered: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            net_info_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            net_info_at: None,
            svc_probe_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            svc_probe_res: Arc::new(Mutex::new(None)),
            settings_error: None,
            autostart_error: None,
            last_auto_net: None,
            auto_net_input: String::new(),
            auto_net_prof: ProfileId::Balanced,
            engine_tx,
            engine_view,
            engine_sent: engine_client::DesiredLimits::new(),
            engine_sync_at: Instant::now() - std::time::Duration::from_secs(2),
            gate_drops: Mutex::new(gate::DropTracker::default()),
            stats_days: 0,
            rules_sel: None,
            prof_sel: None,
            opt_tab: 0,
            issues_seen_seq: 0,
            issues_copied_at: None,
            diag_checks: Vec::new(),
            export_note: None,
            quick_panel_open: false,
            quick_panel_seen_focus: false,
            panel_lim_synced: (String::new(), None, None),
            panel_lim_down: String::new(),
            panel_lim_up: String::new(),
            conn_grouped: true,
            conn_proto: 0,
            conn_state: 0,
            conn_collapsed: std::collections::HashSet::new(),
            stats_selected_day: None,
            profiles_open: false,
            auto_update: settings.auto_update,
            notify_update: settings.notify_update,
            close_to_tray: settings.close_to_tray,
            start_minimized: settings.start_minimized,
            decor_on: settings.decor_on,
            decor_grid: settings.decor_grid,
            decor: decor::Decor::default(),
            autostart: tray::autostart_enabled(),
            app_started: Instant::now(),
            tray_action: Arc::new(Mutex::new(None)),
            tray_started: false,
            upd_notified: String::new(),
            really_quit: false,
            hide_pending: std::env::args().any(|a| a == "--minimized"),
            svc_state: winsvc::query(),
            svc_version: None,
            svc_checked: None,
            svc_job: Arc::new(Mutex::new(None)),
            svc_busy: false,
            svc_note: None,
        }
    }
}

/// The connected network for the status bar, read on a worker thread (COM / a console call —
/// never on the UI thread). The Network List Manager is
/// asked first: it is the source Windows itself uses for
/// the taskbar's network name, so it reports the real
/// SSID on Wi-Fi and the network name on a cable. The
/// `netsh wlan` parse below stays as a fallback for when
/// the COM call fails outright.
fn spawn_net_info_refresh(
    slot: &Arc<Mutex<Option<(String, bool)>>>,
    metered_slot: &Arc<std::sync::atomic::AtomicBool>,
    busy: &Arc<std::sync::atomic::AtomicBool>,
) {
    if busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let slot = slot.clone();
    let metered_slot = metered_slot.clone();
    let busy = busy.clone();
    std::thread::spawn(move || {
        // `None` in the slot means "not asked yet", so an answer
        // is always stored: offline used to look like a query that
        // never ended.
        let info = query_net_info();
        let metered = if info.1 { is_metered_connection() } else { false };
        metered_slot.store(metered, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut g) = slot.lock() {
            *g = Some(info);
        }
        busy.store(false, std::sync::atomic::Ordering::Release);
    });
}

#[cfg(windows)]
fn is_metered_connection() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let metered = (|| -> windows::core::Result<bool> {
            let profile = NetworkInformation::GetInternetConnectionProfile()?;
            let cost = profile.GetConnectionCost()?;
            let ct = cost.NetworkCostType()?;
            Ok(matches!(ct, NetworkCostType::Fixed | NetworkCostType::Variable))
        })()
        .unwrap_or(false);
        if init {
            CoUninitialize();
        }
        metered
    }
}

#[cfg(not(windows))]
fn is_metered_connection() -> bool {
    false
}

#[cfg(windows)]
fn query_net_info() -> (String, bool) {
    match network_name_nlm() {
        Some(Some(name)) => (name, true),
        Some(None) => ("No network".to_string(), false),
        None => query_net_info_netsh().unwrap_or_else(|| ("Unknown network".to_string(), false)),
    }
}

/// The Network List Manager lookup (COM, worker thread
/// only): the first connected network's name — for Wi-Fi
/// that name IS the SSID — or `Some(None)` when Windows says
/// that none is connected. Any failure along the way returns
/// None so the caller falls back to the netsh parse.
#[cfg(windows)]
fn network_name_nlm() -> Option<Option<String>> {
    use windows::Win32::Networking::NetworkListManager::{
        INetwork, INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Option<Option<String>> {
            let mgr: INetworkListManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
            let en = mgr.GetNetworks(NLM_ENUM_NETWORK_CONNECTED).ok()?;
            let mut arr: [Option<INetwork>; 1] = [None];
            let mut fetched: u32 = 0;
            en.Next(&mut arr, Some(&mut fetched)).ok()?;
            let Some(net) = arr[0].take() else {
                return Some(None);
            };
            let name = net.GetName().ok()?.to_string();
            if name.is_empty() {
                return None;
            }
            Some(Some(name))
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
fn query_net_info() -> (String, bool) {
    ("Unknown network".to_string(), false)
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

/// Each profile's icon and tone, used wherever a profile is
/// shown (sidebar, menus, Profiles page, status bar).
/// This PC's name for the menu bar.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "This PC".to_string())
}

fn profile_icon(id: ProfileId) -> (&'static str, &'static str) {
    match id {
        ProfileId::Gaming => ("game", "purple"),
        ProfileId::Work => ("work", "blue"),
        ProfileId::Balanced => ("bal", "orange"),
        ProfileId::Unrestricted => ("free", "green"),
    }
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
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attr: u32,
            pv: *const std::ffi::c_void,
            sz: u32,
        ) -> i32;
    }
    // This process's own window, not the first one with our
    // title: an Explorer window on a "FluxLimiter" folder has the
    // same title and was tinted instead.
    let Some(hwnd) = tray::own_main() else {
        return false;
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

/// A path for display, with this user's own folders written
/// as %APPDATA% / %USERPROFILE%, so the Windows user name does
/// not show (e.g. in screenshots).
fn private_path(text: &str) -> String {
    for var in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        if let Some(base) = std::env::var_os(var) {
            let base = base.to_string_lossy().to_string();
            let base = base.trim_end_matches('\\');
            if fluxlimiter::guard::is_inside(text, base) {
                return format!("%{var}%{}", &text[base.len()..]);
            }
        }
    }
    text.to_string()
}

/// The taskbar speed text's font (Options > General).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct DockFont {
    face: String,
    /// Size as a percentage of half the taskbar's height
    /// (40..=80; 56 is the original look).
    size_pct: u8,
    bold: bool,
    italic: bool,
}

impl Default for DockFont {
    fn default() -> Self {
        Self { face: "Segoe UI".to_string(), size_pct: 56, bold: true, italic: false }
    }
}

/// Fonts offered for the taskbar text: ones that ship with
/// Windows 10 and 11.
const DOCK_FACES: [&str; 8] = [
    "Segoe UI",
    "Segoe UI Variable Display",
    "Bahnschrift",
    "Calibri",
    "Arial",
    "Tahoma",
    "Consolas",
    "Cascadia Mono",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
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
    dock_font: DockFont,
    /// Whether the Applications page's app pane is open.
    detail_open: bool,
    hidden_cols: Vec<String>,
    skip_version: String,
    last_update_check: u64,
    /// Options > General (since 1.2.0).
    auto_update: bool,
    notify_update: bool,
    close_to_tray: bool,
    start_minimized: bool,
    /// Options > Appearance (since 1.3.0).
    decor_on: bool,
    decor_grid: decor::GridStyle,
    /// Monthly quota alert thresholds & auto-actions.
    quota_alerts: fluxlimiter::quota_alerts::QuotaAlertConfig,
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

fn save_settings(settings: &Settings) -> Result<(), String> {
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
    if fluxlimiter::guard::is_inside(&app.exe_path, root) {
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
    fn persist_settings(&mut self) {
        let res = save_settings(&Settings {
            light_mode: self.light_mode,
            use_bits: self.use_bits,
            show_strip: self.show_strip,
            monthly_limit_gb: self.monthly_limit_gb,
            cycle_day: self.cycle_day,
            dock_font: self.dock_font.clone(),
            detail_open: self.detail_open,
            hidden_cols: self.hidden_cols.clone(),
            skip_version: self.skip_version.clone(),
            last_update_check: self.last_update_check,
            auto_update: self.auto_update,
            notify_update: self.notify_update,
            close_to_tray: self.close_to_tray,
            start_minimized: self.start_minimized,
            decor_on: self.decor_on,
            decor_grid: self.decor_grid,
            quota_alerts: self.quota_alerts.clone(),
        });
        match res {
            Ok(()) => self.settings_error = None,
            Err(e) => {
                fluxlimiter::error_log::record("save", &format!("settings.json: {e}"));
                self.settings_error = Some(e);
            }
        }
    }

    /// Evaluate monthly quota thresholds (warning % and 100% cap)
    /// once per cycle: show Windows tray alert and optionally
    /// auto-switch to a configured profile when 100% is reached.
    fn check_quota_alerts(&mut self) {
        let cap = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        if cap == 0 {
            return;
        }
        let used = self.cycle_month_total();
        let cycle = self.cycle_start().unwrap_or_default();
        let eval = self.quota_alerts.evaluate(&cycle, used, cap);
        if let Some(target) = eval.switch_profile {
            if target != self.rules.active_profile() {
                self.activate_profile(target);
            }
        }
        if let Some(notice) = eval.notice {
            use fluxlimiter::quota_alerts::QuotaNotice;
            match notice {
                QuotaNotice::Warning { pct } => {
                    tray::notify_quota(
                        &format!("Monthly quota {pct}% used"),
                        &format!(
                            "{} of {} used in this billing cycle.",
                            format_bytes(used),
                            quota_label(self.monthly_limit_gb)
                        ),
                    );
                }
                QuotaNotice::LimitReached { pct } => {
                    let extra = eval
                        .switch_profile
                        .map(|p| format!(" Switched to {}.", p.label()))
                        .unwrap_or_default();
                    tray::notify_quota(
                        &format!("Monthly quota reached ({pct}%)"),
                        &format!(
                            "{} of {} used in this billing cycle.{extra}",
                            format_bytes(used),
                            quota_label(self.monthly_limit_gb)
                        ),
                    );
                }
            }
        }
        if eval.state_changed {
            self.persist_settings();
        }
    }

    /// Poll the monitor if a second has passed; returns
    /// whether a poll happened (the dock sync keys off it).
    fn poll_if_due(&mut self) -> bool {
        if self.last_poll.elapsed() < Duration::from_secs(1) {
            return false;
        }
        let list_every = if tray::main_minimized() {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(5)
        };
        self.snap = self.monitor.poll_with_interval(list_every);
        self.stats.add(self.snap.down_delta, self.snap.up_delta);
        // Keep network name + metered state fresh even when minimized.
        if self.net_info_at.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
            self.net_info_at = Some(Instant::now());
            spawn_net_info_refresh(&self.net_info, &self.net_metered, &self.net_info_busy);
        }
        // The same bytes, on the connected network's account.
        if let Some((name, true)) = self.net_info.lock().ok().and_then(|g| g.clone()) {
            self.net_usage.add(&name, self.snap.down_delta, self.snap.up_delta);
        }
        self.net_usage.flush(false);
        self.maybe_auto_switch_profile(false);
        self.check_quota_alerts();
        // Step 4: fold this poll's measured per-app
        // deltas into the persistent daily store, so
        // per-app totals survive restarts.
        for (key, dd, du) in &self.snap.app_deltas {
            let name = app_name_for_key(&self.snap.apps, key);
            self.stats.add_app(key, &name, *dd, *du);
        }
        self.stats.flush_soon();
        self.history.push((self.snap.down_bps as f32, self.snap.up_bps as f32));
        // Per-app live history for the app pane's chart (last
        // 60 polls); apps that left the list drop theirs.
        let live: std::collections::HashSet<String> = self.snap.apps.iter().map(app_key).collect();
        self.app_hist.retain(|k, _| live.contains(k));
        for a in &self.snap.apps {
            let h = self.app_hist.entry(app_key(a)).or_default();
            h.push_back((a.down_rate as f32, a.up_rate as f32));
            while h.len() > 60 {
                h.pop_front();
            }
        }
        if self.history.len() > HISTORY_LEN {
            self.history.remove(0);
        }
        self.last_poll = Instant::now();
        true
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
    /// (no engine is running, so nothing is enforced).
    fn limit_notice(&self, has_limit: bool) -> (&'static str, bool) {
        let running = self.engine_view.lock().map(|v| v.connected && v.running).unwrap_or(false);
        if has_limit && !running {
            ("Limit saved, but not enforced: install the FluxLimiter service (Options) or run as administrator.", true)
        } else if has_limit {
            ("Limits are enforced by the engine (the FluxLimiter service, or this window run as administrator).", false)
        } else {
            ("Blocked by a Windows Firewall rule.", false)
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
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let t = ui.ctx().animate_bool(response.id, *on);
        let light = LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed);
        let off_col = if light {
            Color32::from_rgb(184, 190, 198)
        } else {
            Color32::from_rgb(58, 62, 69)
        };
        let lerp = |a: u8, b: u8| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
        let mut track = Color32::from_rgb(
            lerp(off_col.r(), MID_BLUE.r()),
            lerp(off_col.g(), MID_BLUE.g()),
            lerp(off_col.b(), MID_BLUE.b()),
        );
        if response.hovered() {
            track = if light {
                track.gamma_multiply(0.92)
            } else {
                Color32::from_rgb(
                    track.r().saturating_add(16),
                    track.g().saturating_add(16),
                    track.b().saturating_add(16),
                )
            };
        }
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
        let month_used = self.cycle_month_total();
        format!(
            "\u{2193} {}   \u{2191} {}\nToday: {} (Down {} / Up {})\nThis month: {} of {}\nClick: open  \u{00b7}  Right-click: quick panel",
            format_speed(self.snap.down_bps, self.use_bits),
            format_speed(self.snap.up_bps, self.use_bits),
            format_bytes(t_down + t_up),
            format_bytes(t_down),
            format_bytes(t_up),
            format_bytes(month_used),
            quota_label(self.monthly_limit_gb),
        )
    }

    /// Shared engine status summary `(label, tone)` used by both the taskbar
    /// Hover Card and the Tray Quick Panel (`0 = muted`, `1 = ok`, `2 = warn`).
    pub(crate) fn engine_status_badge(&self) -> (String, u8) {
        self.engine_view
            .lock()
            .map(|v| {
                if v.connected && v.running && !v.apps.is_empty() {
                    let n = v.apps.len();
                    (
                        format!("{n} {} running", if n == 1 { "limit" } else { "limits" }),
                        1u8,
                    )
                } else if v.connected {
                    ("Engine ready".to_string(), 0u8)
                } else {
                    ("Limits not running".to_string(), 2u8)
                }
            })
            .unwrap_or_else(|_| ("Limits not running".to_string(), 2u8))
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
        let gate = self.gate_pressure();
        if let Ok(mut c) = dock.card.lock() {
            let split_sp = |s: String| -> (String, String) {
                match s.split_once(' ') {
                    Some((v, u)) => (v.to_string(), u.to_string()),
                    None => (s, String::new()),
                }
            };
            let (dv, du) = split_sp(format_speed(self.snap.down_bps, self.use_bits));
            let (uv, uu) = split_sp(format_speed(self.snap.up_bps, self.use_bits));
            let (t_down, t_up) = self.stats.today();
            let month_used = self.cycle_month_total();
            let quota_bytes = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
            let quota_frac = if quota_bytes > 0 {
                (month_used as f32 / quota_bytes as f32).clamp(0.0, 2.0)
            } else {
                0.0
            };
            let (status_text, status_tone) = self.engine_status_badge();
            let month_used_full = format_bytes(month_used);
            let month_cap_str = quota_label(self.monthly_limit_gb);
            let month_used_str = match (month_used_full.rsplit_once(' '), month_cap_str.rsplit_once(' ')) {
                (Some((val, u1)), Some((_, u2))) if u1.eq_ignore_ascii_case(u2) => val.to_string(),
                _ => month_used_full,
            };
            *c = taskbar_dock::HoverCard {
                status_text,
                status_tone,
                down_val: dv,
                down_unit: du,
                up_val: uv,
                up_unit: uu,
                today_str: format_bytes(t_down + t_up),
                month_used_str,
                month_cap_str,
                quota_frac,
            };
        }
        dock.pressure.store(
            fluxlimiter::pressure::dock_pressure_level(gate.active, gate.max_queued, gate.recent_drop),
            Ordering::Relaxed,
        );
        dock.visible.store(self.show_strip, Ordering::Relaxed);
        dock.use_bits.store(self.use_bits, Ordering::Relaxed);
        dock.light.store(self.light_mode, Ordering::Relaxed);
        if let Ok(mut f) = dock.font_face.lock() {
            if *f != self.dock_font.face {
                *f = self.dock_font.face.clone();
            }
        }
        dock.font_pct.store(self.dock_font.size_pct, Ordering::Relaxed);
        dock.font_bold.store(self.dock_font.bold, Ordering::Relaxed);
        dock.font_italic.store(self.dock_font.italic, Ordering::Relaxed);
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
                if vctx.input(|i| i.viewport().close_requested()) {
                    if let Ok(mut slot) = action_slot.lock() {
                        *slot = Some(StripAction::HideStrip);
                    }
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(pal().card)
                            .stroke(Stroke::new(1.0_f32, pal().border))
                            .inner_margin(egui::Margin::symmetric(8.0, 4.0)),
                    )
                    .show(vctx, |ui| {
                        let rect = ui.max_rect();
                        let resp = ui.interact(rect, egui::Id::new("strip_area"), egui::Sense::click());
                        ui.label(RichText::new(format!("Up {up}")).color(up_text()).size(13.5));
                        ui.label(RichText::new(format!("Down {down}")).color(down_col()).size(13.5));
                        resp.clone().on_hover_text(&hover_text);
                        if resp.clicked() {
                            if let Ok(mut slot) = action_slot.lock() {
                                *slot = Some(StripAction::FocusMain);
                            }
                        } else if resp.secondary_clicked() {
                            if let Ok(mut slot) = action_slot.lock() {
                                *slot = Some(StripAction::ToggleQuickPanel);
                            }
                        }
                    });
                if vctx.input(|i| i.viewport().close_requested()) {
                    // strip is controlled from the main window checkbox
                }
            },
        );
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
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save = false;
        let cycle_start = self.cycle_start().unwrap_or_default();
        let next_reset = self.next_reset();
        let edit = self.monthly_edit.as_mut().unwrap();
        let parsed_limit = edit
            .limit_text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
        let parsed_cycle = edit
            .cycle_text
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|&d| (1..=31).contains(&d));
        let valid = parsed_limit.is_some() && parsed_cycle.is_some();
        egui::Window::new("Monthly limit")
            .id(egui::Id::new("monthly-edit-win"))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .collapsible(false)
            .resizable(false)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(menu_col())
                    .stroke(Stroke::new(1.0_f32, ctrlb()))
                    .rounding(10.0)
                    .inner_margin(egui::Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                    icons::paint(ui.painter(), "cal", ir, tone("yellow"), 2.0);
                    ui.label(RichText::new("Monthly quota").size(15.0).strong().color(pal().text));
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
                            ui.label(RichText::new("Limit").size(13.0).color(text2()));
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
                if parsed_limit.is_none() {
                    ui.label(RichText::new("Enter a positive number (e.g. 200).").size(11.5).color(danger_text()));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(100.0, 26.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Cycle day").size(13.0).color(text2()));
                        },
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut edit.cycle_text)
                            .desired_width(52.0)
                            .horizontal_align(egui::Align::Center),
                    );
                    ui.label(RichText::new("of the month").size(12.0).color(pal().muted));
                });
                if parsed_cycle.is_none() {
                    ui.label(RichText::new("Enter a whole day from 1 to 31.").size(11.5).color(danger_text()));
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "This cycle started {cycle_start} \u{00b7} next reset {next_reset}"
                    ))
                    .size(12.0)
                    .color(pal().muted),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.add_enabled_ui(valid, |ui| pages::cbutton(ui, "Save", true, false)).inner.clicked() {
                            save = true;
                        }
                        if pages::cbutton(ui, "Cancel", false, false).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if save && valid {
            let edit = self.monthly_edit.take().unwrap();
            if let Some(v) = parsed_limit {
                self.monthly_limit_gb = if edit.unit_tb { v * 1024.0 } else { v };
            }
            if let Some(d) = parsed_cycle {
                self.cycle_day = d;
            }
            let used = self.cycle_month_total();
            let cap = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
            self.quota_alerts.rearm_if_below(used, cap);
            self.persist_settings();
        } else if close {
            self.monthly_edit = None;
        }
    }

    fn quick_limit_window(&mut self, ctx: &egui::Context) {
            let Some(mut q) = self.quick_limit.take() else { return };
            let mut open = true;
            let mut apply = false;
            let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            egui::Window::new("quick-limit-win")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .frame(
                    egui::Frame::none()
                        .fill(menu_col())
                        .stroke(Stroke::new(1.0_f32, ctrlb()))
                        .rounding(10.0)
                        .shadow(card_shadow())
                        .inner_margin(egui::Margin::same(18.0)),
                )
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_width(308.0);
                    // Header
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                        icons::paint(ui.painter(), "limit", ir, tone("orange"), 2.0);
                        ui.label(RichText::new("Set limit").size(15.0).strong().color(pal().text));
                        ui.label(RichText::new(&q.name).size(12.5).color(muted2()));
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
                                    ui.label(RichText::new(label).size(13.0).color(text2()));
                                },
                            );
                            ui.scope(|ui| {
                                let v = ui.visuals_mut();
                                v.extreme_bg_color = table_col();
                                v.widgets.inactive.rounding = egui::Rounding::same(6.0);
                                v.widgets.hovered.rounding = egui::Rounding::same(6.0);
                                v.widgets.active.rounding = egui::Rounding::same(6.0);
                                v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, ctrlb());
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
                        if parse_limit(text) == LimitText::Invalid {
                            ui.label(
                                RichText::new("Not a valid limit. Enter a number above 0, or Unlimited.")
                                    .color(danger_text())
                                    .size(11.5),
                            );
                        }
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

                    // Footer: the concept's Cancel / primary pair.
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let valid = [&q.down_text, &q.up_text].into_iter().all(|t| parse_limit(t) != LimitText::Invalid);
                            ui.add_enabled_ui(valid, |ui| {
                                if pages::cbutton(ui, "Apply", true, false).clicked() {
                                    apply = true;
                                }
                            });
                            if pages::cbutton(ui, "Cancel", false, false).clicked() {
                                cancel = true;
                            }
                        });
                    });
                });
            if apply {
                let (down, up) = (parse_limit_kbps(&q.down_text), parse_limit_kbps(&q.up_text));
                if let Some(t) = q.target.filter(|t| *t != self.rules.active_profile()) {
                    // "Add to profile" save: lands in that
                    // profile's set only. Its block is NOT
                    // queued — activating the profile applies
                    // it (activation reconciles the firewall).
                    let mut rule = self.rules.get_in_profile(t, &q.exe_path, &q.name);
                    rule.limit_down_kbps = down;
                    rule.limit_up_kbps = up;
                    rule.blocked = q.blocked;
                    self.rules.set_in_profile(t, rule);
                } else {
                    let mut rule = self.rules.get_or_default(&q.exe_path, &q.name);
                    let prev_blocked = rule.blocked;
                    rule.limit_down_kbps = down;
                    rule.limit_up_kbps = up;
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

    /// Evaluate network-aware auto-profile rules when the active
    /// network or metered state changes (or immediately when `force`
    /// is true after editing a rule). Never fights a manual profile
    /// switch on the same unchanged network.
    pub(crate) fn maybe_auto_switch_profile(&mut self, force: bool) {
        let Some((name, connected)) = self.net_info.lock().ok().and_then(|g| g.clone()) else {
            return;
        };
        let metered = connected && self.net_metered.load(std::sync::atomic::Ordering::Relaxed);
        let key = (name.trim().to_ascii_lowercase(), connected, metered);
        if !force && self.last_auto_net.as_ref() == Some(&key) {
            return;
        }
        self.last_auto_net = Some(key);
        if let Some(target) = self.rules.resolve_auto_profile(&name, connected, metered) {
            if target != self.rules.active_profile() {
                self.activate_profile(target);
            }
        }
    }

    /// Apply or remove a remote IP / port block in Windows Firewall on a
    /// background thread so the UI never stalls waiting for COM or UAC.
    pub(crate) fn queue_endpoint_firewall(
        &self,
        ip: String,
        port: Option<u16>,
        tcp: Option<bool>,
        blocked: bool,
    ) {
        let slot = self.fw_result.clone();
        std::thread::spawn(move || {
            let label = match port {
                Some(p) => format!("{ip}:{p}"),
                None => ip.clone(),
            };
            let (msg, ok) = match fluxlimiter::firewall::set_endpoint_blocked(&ip, port, tcp, blocked) {
                Ok(()) => (
                    if blocked {
                        format!("Blocked endpoint {label} in Windows Firewall.")
                    } else {
                        format!("Unblocked endpoint {label} in Windows Firewall.")
                    },
                    true,
                ),
                Err(e) => (format!("Endpoint firewall error ({label}): {e}"), false),
            };
            if let Ok(mut g) = slot.lock() {
                *g = Some((msg, ok));
            }
        });
    }

    /// Open the monthly-quota editor, seeded with the
    /// current values.
    fn open_monthly_edit(&mut self) {
        if self.monthly_edit.is_some() {
            return;
        }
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
            NavTarget::Profile(id) => {
                self.page = Page::Profiles;
                self.prof_sel = Some(id);
            }
            NavTarget::ProfilesMenu => {
                self.profiles_open = !self.profiles_open;
                return;
            }
        }
        if self.nav_pop_target != target {
            self.nav_pop_target = target;
            self.nav_pop_start = now;
        }
    }

    /// Sidebar state filters: 1 Limited (a saved limit, not
    /// blocked), 2 Blocked, 3 Idle (no connections, no traffic
    /// this second) -- the same "active" test as the Status column.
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

}

static FW_TICKETS: std::sync::LazyLock<Mutex<fluxlimiter::latest::Tickets>> =
    std::sync::LazyLock::new(Default::default);

/// Run firewall jobs one after the other, in the order they were
/// queued. A thread per job left the order to chance: Block then
/// Allow could end with the app still blocked.
fn run_in_order(job: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static JOBS: std::sync::LazyLock<Mutex<std::sync::mpsc::Sender<Job>>> = std::sync::LazyLock::new(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in rx {
                job();
            }
        });
        Mutex::new(tx)
    });
    let _ = JOBS.lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(job));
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
    let ticket = FW_TICKETS.lock().unwrap_or_else(|e| e.into_inner()).issue(&exe);
    let is_latest = move |exe: &str| FW_TICKETS.lock().unwrap_or_else(|e| e.into_inner()).is_latest(exe, ticket);
    run_in_order(move || {
        // Clicked again before this one's turn came: the newer
        // change decides, so do not touch the firewall (or show
        // another prompt) for this one.
        if !is_latest(&exe) {
            return;
        }
        // The service (SYSTEM) applies it without a prompt
        // when it runs; otherwise netsh with a UAC prompt.
        #[cfg(windows)]
        let via_service = fluxlimiter::svc_link::call("SetBlocked", serde_json::json!({ "exe": exe, "blocked": blocked }))
            .map(|r| if r.ok {
                Ok(r.body.get("exe").and_then(|v| v.as_str()).unwrap_or(&exe).to_string())
            } else {
                Err(r.error.unwrap_or_else(|| "the service refused".to_string()))
            });
        #[cfg(not(windows))]
        let via_service: Option<Result<String, String>> = None;
        let result = via_service.unwrap_or_else(|| fluxlimiter::firewall::set_blocked(&exe, blocked));
        // A newer click is waiting: the row stays pending and
        // that one reports the outcome.
        if !is_latest(&exe) {
            return;
        }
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

/// A concept menu item (see `pages::menu_row_k`).
fn menu_row(ui: &mut egui::Ui, text: &str, _color: Color32, danger: bool, enabled: bool) -> bool {
    pages::menu_row_k(ui, "", text, "", danger, enabled)
}

fn menu_divider(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    let r = ui.available_rect_before_wrap();
    let y = ui.cursor().min.y;
    ui.painter().line_segment(
        [egui::pos2(r.min.x + 6.0, y), egui::pos2(r.max.x - 6.0, y)],
        Stroke::new(1.0_f32, ctrlb()),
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
        // The concept dropdown's header: which app this acts on.
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new(&app.name).size(12.0).strong().color(muted2()));
        });
        ui.add_space(2.0);
        menu_divider(ui);
        if on_profiles {
            if pages::menu_row_k(ui, "\u{2039}", "Back", "", false, true) {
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
                let (pic, ptone) = profile_icon(id);
                if pages::menu_row_i(ui, pic, ptone, &label, "", false, !is_active) {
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
        if pages::menu_row_i(ui, "limit", "orange", "Set limit\u{2026}", "", false, true) {
            *quick = Some(QuickLimit::from_rule(&rule));
            ui.close_menu();
        }
        if pages::menu_row_i(ui, "prof", "purple", "Add to profile", "\u{203a}", false, true) {
            ui.data_mut(|d| {
                let v = d.get_temp_mut_or_default::<(String, bool, f64)>(page_id);
                v.0 = exe.clone();
                v.1 = true;
                v.2 = frame;
            });
        }
        menu_divider(ui);
        if pages::menu_row_i(ui, "all", "blue", "Open file location", "", false, fluxlimiter::shell_actions::AVAILABLE) {
            fluxlimiter::shell_actions::open_file_location(&exe);
            ui.close_menu();
        }
        if pages::menu_row_i(ui, "info", "muted", "Properties", "", false, fluxlimiter::shell_actions::AVAILABLE) {
            fluxlimiter::shell_actions::file_properties(&exe);
            ui.close_menu();
        }
        if pages::menu_row_i(ui, "edit", "muted", "Copy path", "", false, true) {
            ui.ctx().copy_text(exe.clone());
            ui.close_menu();
        }
        menu_divider(ui);
        let (bicon, btone, btext) = if blocked { ("allow", "green", "Unblock") } else { ("block", "red", "Block") };
        if pages::menu_row_i(ui, bicon, btone, btext, "", !blocked, true) {
            rule.blocked = !blocked;
            rules.set(rule.clone());
            queue_firewall(fw_result, fw_states, &app.exe_path, &app.name, !blocked);
            ui.close_menu();
        }
        ui.add_space(2.0);
    });
}


impl eframe::App for FluxApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_usage();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ctx_handle = ctx.clone();
        self.tray_tick(ctx);
        self.service_tick();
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
            ctx.style_mut(|st| {
                st.spacing.menu_margin = egui::Margin::same(6.0);
                st.spacing.button_padding = egui::vec2(12.0, 6.0);
            });
            self.theme_dirty = false;
        }
        // Engine sync (v0.6.0): once a second, rebuild the
        // desired limit map from the ACTIVE profile's rules
        // and hand it to the engine-link worker when it
        // changed. Diffing here — instead of hooking every
        // edit site — means quick-limit saves, panel edits,
        // right-click menus and profile activations all
        // reach the service's engine with no per-site code.
        if self.engine_sync_at.elapsed() >= std::time::Duration::from_secs(1) {
            self.engine_sync_at = Instant::now();
            let (wd, min) = fluxlimiter::rules::current_local_weekday_and_minute();
            let mut desired: engine_client::DesiredLimits = self
                .rules
                .all()
                .into_iter()
                .filter(|r| {
                    !r.exempt
                        && r.has_limit()
                        && !r.exe_path.is_empty()
                        && r.is_active_at(wd, min)
                })
                .map(|r| {
                    (
                        r.exe_path.to_lowercase(),
                        (r.limit_down_kbps, r.limit_up_kbps),
                    )
                })
                .collect();
            let def_cap = self.rules.active_default_cap();
            if def_cap.is_active() {
                let own_dir = winsvc::install_dir().to_string_lossy().into_owned();
                let protected = fluxlimiter::guard::ProtectedRoots::from_env(&own_dir);
                for a in &self.snap.apps {
                    if a.exe_path.is_empty()
                        || a.exe_path.eq_ignore_ascii_case("System")
                        || self.rules.is_exempt(&a.exe_path)
                        || self.rules.has_scheduled_limit(&a.exe_path)
                        || protected.contains(&a.exe_path)
                    {
                        continue;
                    }
                    desired
                        .entry(a.exe_path.to_lowercase())
                        .or_insert((def_cap.down_kbps, def_cap.up_kbps));
                }
            }
            if desired != self.engine_sent && self.engine_tx.send(desired.clone()).is_ok() {
                self.engine_sent = desired;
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
        let font_changed = self.dock_font != self.dock_font_saved;
        if font_changed {
            self.dock_font_saved = self.dock_font.clone();
            self.persist_settings();
        }
        let polled = self.poll_if_due();
        if polled {
            self.tray_tip();
        }
        let repaint_ms = if tray::main_minimized() && !self.quick_panel_open { 1000 } else { 250 };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));
        // Sync the taskbar dock on a poll (its speed
        // strings change then) or when a preference it
        // mirrors flips — not on every frame.
        #[cfg(windows)]
        {
            let dock_now = (self.use_bits, self.light_mode, self.show_strip);
            if polled || font_changed || dock_now != self.dock_state {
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
                    self.quick_panel_open = false;
                    tray::show_main();
                }
                StripAction::ToggleQuickPanel => {
                    self.quick_panel_open = !self.quick_panel_open;
                    self.quick_panel_seen_focus = false;
                    ctx.request_repaint();
                }
                StripAction::HideStrip => self.show_strip = false,
            }
        }
        self.taskbar_strip(ctx);
        self.tray_quick_panel(ctx);
        self.quick_limit_window(ctx);
        self.monthly_edit_window(ctx);

        self.update_tick();
        self.net_import_tick();
        self.update_window(ctx);

        // ---------- concept chrome: menu bar + status bar ----------
        self.menubar(ctx);
        self.statusbar(ctx);

        // ---------- sidebar ----------
        egui::SidePanel::left("sidebar")
            .exact_width(236.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(pal().sidebar)
                    .stroke(Stroke::new(1.0_f32, pal().row_line))
                    .inner_margin(egui::Margin { left: 8.0, right: 8.0, top: 10.0, bottom: 8.0 }),
            )
            .show(ctx, |ui| {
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
                            row(NavTarget::Page(Page::Applications), "all", "blue", "All Applications", cnt(apps_n), 0.0),
                            row(NavTarget::Cat(1), "user", "blue", "User", cnt(user_n), 18.0),
                            row(NavTarget::Cat(2), "sys", "muted", "System", cnt(sys_n), 18.0),
                            // No count here: the per-app counts are
                            // IPv4 only while the Connections page
                            // lists IPv4 and IPv6, so a number here
                            // would disagree with the page.
                            row(NavTarget::Page(Page::Connections), "conn", "teal", "Connections", String::new(), 0.0),
                        ],
                    ),
                    (
                        "STATUS",
                        vec![
                            row(NavTarget::Status(1), "limit", "orange", "Limited", cnt(status_n[1]), 0.0),
                            // Blocked opens the Firewall page: every
                            // block, running or not, with its rule's
                            // state (the old filter showed only the
                            // running ones, a second list of the same).
                            row(NavTarget::Page(Page::Firewall), "block", "red", "Blocked", cnt(blocked_rules), 0.0),
                            row(NavTarget::Status(3), "idle", "muted", "Idle", cnt(status_n[3]), 0.0),
                        ],
                    ),
                    (
                        "CONTROL",
                        vec![
                            Row {
                                ok_count: true,
                                ..row(NavTarget::ProfilesMenu, profile_icon(active_profile).0, profile_icon(active_profile).1, "Profiles", active_profile.label().to_string(), 0.0)
                            },
                        ],
                    ),
                    (
                        "",
                        vec![
                            row(NavTarget::Page(Page::Settings), "opts", "muted", "Options", String::new(), 0.0),
                        ],
                    ),
                ];
                // The Profiles entry opens in place: the modes,
                // then Manage profiles, indented under it.
                if self.profiles_open {
                    for id in ProfileId::ALL {
                        let active = id == active_profile;
                        sections[2].1.push(Row {
                            ok_count: active,
                            ..row(
                                NavTarget::Profile(id),
                                profile_icon(id).0,
                                profile_icon(id).1,
                                id.label(),
                                if active { "Active".to_string() } else { String::new() },
                                18.0,
                            )
                        });
                    }
                    sections[2].1.push(row(NavTarget::Page(Page::Profiles), "manage", "muted", "Manage profiles", String::new(), 18.0));
                }

                // Which row shows as selected.
                let current = match self.page {
                    Page::Profiles if !self.profiles_open => NavTarget::ProfilesMenu,
                    Page::Applications if self.app_status > 0 => NavTarget::Status(self.app_status),
                    Page::Applications if self.app_cat > 0 => NavTarget::Cat(self.app_cat),
                    p => NavTarget::Page(p),
                };

                const ROW_H: f32 = 30.0;
                let mut clicked: Option<NavTarget> = None;
                let mut decor_zone: Option<egui::Rect> = None;
                let footer_h = 44.0_f32;
                let scroll_h = (ui.available_height() - footer_h).max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("sidebar-nav")
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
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
                            if title.is_empty() {
                                // The concept's bottom group: a rule,
                                // then Options.
                                let r = ui.available_rect_before_wrap();
                                let y = ui.cursor().min.y;
                                ui.painter().hline(r.x_range(), y, Stroke::new(1.0_f32, pal().row_line));
                                ui.add_space(8.0);
                            } else {
                                ui.label(RichText::new(*title).size(11.0).strong().color(muted2()));
                                ui.add_space(4.0);
                            }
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
                                } else if r.target == NavTarget::Page(Page::Firewall) {
                                    resp.on_hover_text("Every blocked app, running or not, and whether Windows Firewall applied its rule")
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
                            // The Profiles entry's chevron (open / closed).
                            let mut count_x = rect.max.x - 10.0;
                            if r.target == NavTarget::ProfilesMenu {
                                let c = egui::pos2(rect.max.x - 14.0, rect.center().y);
                                let pts = if self.profiles_open {
                                    vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 4.0, c.y - 2.0)]
                                } else {
                                    vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x + 2.0, c.y), egui::pos2(c.x - 2.0, c.y + 4.0)]
                                };
                                painter.add(egui::Shape::line(pts, Stroke::new(1.6_f32, pal().muted)));
                                count_x = rect.max.x - 26.0;
                            }
                            let right = if r.count.is_empty() {
                                count_x + 2.0
                            } else {
                                let cfont = egui::FontId::proportional(12.0);
                                let ccol = if r.ok_count { ok_text() } else { pal().muted };
                                let g = painter.text(
                                    egui::pos2(count_x, rect.center().y),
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
                        // The empty space under Options, for the
                        // idle decor (painted below, outside the
                        // list so it never takes a click).
                        let top = ui.cursor().min.y + 14.0;
                        let clip = ui.clip_rect();
                        if clip.max.y - top > 64.0 {
                            decor_zone = Some(egui::Rect::from_min_max(egui::pos2(clip.min.x, top), clip.max));
                        }
                    });
                if let Some(zone) = decor_zone {
                    let spec = decor::Spec {
                        id: "side",
                        rect: zone,
                        cell: 36.0,
                        rows: None,
                        skip_top: 0,
                        max: 6,
                        base: 11.0,
                        word_fs: 9.0,
                        fade: decor::Fade { top: 48.0, bottom: 64.0, left: 0.0, right: 0.0 },
                    };
                    self.paint_decor(ui.painter(), &spec, now);
                }
                // Pinned bottom sidebar item: "Have an issue?" right above the status bar.
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), ROW_H),
                        egui::Sense::click(),
                    );
                    if resp.clicked() {
                        clicked = Some(NavTarget::Page(Page::Issues));
                    }
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let selected = current == NavTarget::Page(Page::Issues);
                    let painter = ui.painter();
                    if selected {
                        painter.rect_filled(rect, 5.0, pal().nav_sel);
                        painter.rect_stroke(rect, 5.0, Stroke::new(1.0_f32, sel_border()));
                        let bar = egui::Rect::from_min_max(
                            egui::pos2(rect.min.x - 8.0, rect.min.y + 7.0),
                            egui::pos2(rect.min.x - 5.0, rect.max.y - 7.0),
                        );
                        painter.rect_filled(
                            bar,
                            egui::Rounding { nw: 0.0, sw: 0.0, ne: 3.0, se: 3.0 },
                            tone("blue"),
                        );
                    } else if resp.hovered() {
                        painter.rect_filled(rect, 5.0, pal().nav_hov);
                    }
                    let x0 = rect.min.x + 8.0;
                    let icon_rect = egui::Rect::from_center_size(
                        egui::pos2(x0 + 8.0, rect.center().y),
                        Vec2::splat(16.0),
                    );
                    icons::paint(painter, "issue", icon_rect, tone("orange"), 2.0);
                    let fg = if selected { pal().text } else { pal().nav_text };
                    let galley = ctx.fonts(|f| {
                        f.layout_no_wrap("Have an issue?".to_string(), egui::FontId::proportional(13.0), fg)
                    });
                    let pos = egui::pos2(x0 + 26.0, rect.center().y - galley.size().y / 2.0);
                    if selected {
                        painter.galley(pos + Vec2::new(0.45, 0.0), galley.clone(), fg);
                    }
                    painter.galley(pos, galley, fg);
                    if fluxlimiter::error_log::sequence() > self.issues_seen_seq {
                        painter.circle_filled(
                            egui::pos2(rect.max.x - 14.0, rect.center().y),
                            3.5,
                            tone("orange"),
                        );
                    }
                    ui.add_space(6.0);
                    let sep_r = ui.available_rect_before_wrap();
                    let sep_y = rect.min.y - 6.0;
                    ui.painter().hline(sep_r.x_range(), sep_y, Stroke::new(1.0_f32, pal().row_line));
                });
                if let Some(t) = clicked {
                    self.navigate(t, now);
                }
            });

        // ---------- main column ----------
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal().bg))
            .show(ctx, |ui| match self.page {
                Page::Applications => self.applications_page(ui),
                Page::Rules => self.rules_page(ui),
                Page::Profiles => self.profiles_page(ui),
                Page::Statistics => self.statistics_page(ui),
                Page::Settings => self.settings_page(ui),
                Page::Connections => self.connections_page(ui),
                Page::Firewall => self.firewall_page(ui),
                Page::Issues => self.issues_page(ui),
            });
    }
}
