//! Theme palette, color tokens, egui visuals, fonts, profile accents, and native Windows titlebar tinting.

use eframe::egui;
use egui::{Color32, Stroke, Vec2};
use fluxlimiter::rules::ProfileId;

/// The concept's named accent tones, per theme. Sidebar icons
/// carry these hues (identity only; labels stay in text inks).
pub(crate) fn tone(name: &str) -> Color32 {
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
pub(crate) fn sel_border() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(156, 194, 245)
    } else {
        Color32::from_rgb(47, 90, 150)
    }
}

/// The app's colours as a switchable palette: the original
/// dark navy, and a light mode taken from the user's
/// reference page (near-white blue-grey surfaces, deep navy
/// lettering, one bright blue accent). The accent hues below
/// (green / blue / amber / red) are shared by both palettes;
/// every structural colour goes through `pal()`.
pub(crate) struct Palette {
    pub(crate) bg: Color32,
    pub(crate) sidebar: Color32,
    pub(crate) card: Color32,
    pub(crate) card_inner: Color32,
    pub(crate) tile: Color32,
    pub(crate) border: Color32,
    pub(crate) bar_track: Color32,
    pub(crate) tile_green: (Color32, Color32),
    pub(crate) tile_blue: (Color32, Color32),
    pub(crate) row_line: Color32,
    pub(crate) muted: Color32,
    pub(crate) text: Color32,
    pub(crate) dd_hover: Color32,
    pub(crate) nav_sel: Color32,
    pub(crate) nav_hov: Color32,
    pub(crate) nav_text: Color32,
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

pub(crate) static LIGHT_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn pal() -> &'static Palette {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        &LIGHT_PALETTE
    } else {
        &DARK_PALETTE
    }
}

pub(crate) fn cap_hover() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgba_unmultiplied(13, 27, 42, 18)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 26)
    }
}

pub(crate) fn cap_stroke() -> Color32 {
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
pub(crate) fn ok_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(26, 122, 66)
    } else {
        Color32::from_rgb(95, 209, 138)
    }
}

/// Theme-dependent concept token: (light, dark).
pub(crate) fn tok(light: (u8, u8, u8), dark: (u8, u8, u8)) -> Color32 {
    let (r, g, b) = if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) { light } else { dark };
    Color32::from_rgb(r, g, b)
}

/// Download accent in tables and KPIs: the concept's --green
/// (`.dl`); charts use `chart_down`.
pub(crate) fn down_col() -> Color32 {
    tok((31, 138, 76), (63, 185, 107))
}

/// Chart series (CVD-checked pair): --cdown / --cup.
pub(crate) fn chart_down() -> Color32 {
    tok((31, 111, 209), (76, 157, 255))
}

pub(crate) fn chart_up() -> Color32 {
    tok((192, 106, 20), (217, 130, 43))
}

/// --text2: secondary text (table headers, values).
pub(crate) fn text2() -> Color32 {
    tok((61, 67, 75), (201, 205, 211))
}

/// --muted2: tertiary text (paths, axis labels, shortcuts).
pub(crate) fn muted2() -> Color32 {
    tok((107, 114, 124), (141, 147, 155))
}

/// --ctrlb: control borders.
pub(crate) fn ctrlb() -> Color32 {
    tok((208, 212, 218), (42, 46, 52))
}

/// --bar: page head / toolbar tone.
pub(crate) fn bar_col() -> Color32 {
    tok((250, 251, 252), (17, 19, 22))
}

/// --table: table body tone.
pub(crate) fn table_col() -> Color32 {
    tok((255, 255, 255), (15, 17, 19))
}

/// --rowsel: the selected table row.
pub(crate) fn rowsel_col() -> Color32 {
    tok((227, 238, 252), (24, 38, 58))
}

/// --link.
pub(crate) fn link_col() -> Color32 {
    tok((31, 111, 209), (127, 182, 255))
}

/// Table header row tone (the concept's th on the panel).
pub(crate) fn th_col() -> Color32 {
    tok((243, 245, 248), (22, 24, 27))
}

/// --menu: dropdowns, popups and dialogs.
pub(crate) fn menu_col() -> Color32 {
    tok((255, 255, 255), (23, 25, 28))
}

/// Upload accent: the concept's orange (#f0a14a dark,
/// #b8650f light), a CVD-safe pair with the download blue.
pub(crate) fn up_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(184, 101, 15)
    } else {
        Color32::from_rgb(240, 161, 74)
    }
}

pub(crate) fn warn_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(154, 90, 11)
    } else {
        Color32::from_rgb(245, 185, 113)
    }
}

pub(crate) fn warn_bg() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(251, 236, 214)
    } else {
        Color32::from_rgb(58, 42, 20)
    }
}

pub(crate) fn warn_line() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(224, 168, 104)
    } else {
        Color32::from_rgb(90, 66, 32)
    }
}

pub(crate) fn danger_text() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(180, 35, 35)
    } else {
        Color32::from_rgb(255, 138, 138)
    }
}

pub(crate) fn danger_bg() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(251, 225, 225)
    } else {
        Color32::from_rgb(58, 26, 26)
    }
}

pub(crate) fn danger_line() -> Color32 {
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
pub(crate) fn theme_shadow(light: bool) -> egui::epaint::Shadow {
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

pub(crate) fn card_shadow() -> egui::epaint::Shadow {
    theme_shadow(LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed))
}

/// egui's own widget colours for the active palette, so the
/// widgets the app does not paint by hand (popups, scroll
/// bars, text fields) follow the chosen mode too. Corner
/// radii follow the design's scale: windows 16, menus 12,
/// controls 10 (the final-look scale the user approved:
/// cards 16, tiles 12, controls 10, pills fully round).
pub(crate) fn theme_visuals(light: bool) -> egui::Visuals {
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

pub(crate) const MID_BLUE: Color32 = Color32::from_rgb(47, 111, 208); // concept --prim #2f6fd0

/// Load the system UI font (Segoe UI on Windows) so the app
/// looks native instead of using egui's bundled default face;
/// Consolas becomes the monospace font. Missing files simply
/// keep the defaults. Also sets a calmer base style: slightly
/// larger body text and softer spacing, easier on the eyes.
pub(crate) fn setup_fonts(ctx: &egui::Context) {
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

/// (bright, deep) gradient pair per profile — the Profiles
/// page's premium tiles (the user's mockup, approved
/// 2026-11-25): a saturated bright stop over a deep stop of
/// the same hue, with a coloured glow under the tile.
pub(crate) fn profile_accent(id: ProfileId) -> (Color32, Color32) {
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
pub(crate) fn profile_icon(id: ProfileId) -> (&'static str, &'static str) {
    match id {
        ProfileId::Gaming => ("game", "purple"),
        ProfileId::Work => ("work", "blue"),
        ProfileId::Balanced => ("bal", "orange"),
        ProfileId::Unrestricted => ("free", "green"),
    }
}

/// Tint the native Windows title bar to match the app
/// theme (the spec file's title-bar section, 2026-11-25):
/// immersive dark mode + an explicit caption colour
/// (#040C1C in dark mode, the app's own background). Only
/// the frame's colours change — Windows keeps drawing
/// and handling the native buttons, dragging and resizing.
/// Returns false until the window exists so the caller
/// can retry on later frames.
#[cfg(windows)]
pub(crate) fn set_titlebar_theme(dark: bool) -> bool {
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
    let Some(hwnd) = crate::tray::own_main() else {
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
