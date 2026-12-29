//! Paints the idle background decor (layout and timing in
//! `fluxlimiter::idle_decor`): a faint grid with demo numbers,
//! arrows, words and toolbar icons in the sidebar under Options
//! and in the toolbar gap. Paint only: nothing here takes clicks.

use super::*;
use fluxlimiter::idle_decor::{envelope, Kind, Rng, Tone, Zone, ARROW_EM, ICONS, NUMS, PAIR_GAP, R, WORDS};
use serde::{Deserialize, Serialize};

/// How the grid is drawn (Options > Appearance).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum GridStyle {
    /// Grid lines show only around the elements.
    #[default]
    Halo,
    Dots,
    /// Very faint lines everywhere.
    Lines,
}

impl GridStyle {
    pub(super) const ALL: [GridStyle; 3] = [GridStyle::Halo, GridStyle::Dots, GridStyle::Lines];
    pub(super) fn label(self) -> &'static str {
        match self {
            GridStyle::Halo => "Halo",
            GridStyle::Dots => "Dots",
            GridStyle::Lines => "Faint lines",
        }
    }
    /// Base opacity of the grid ink, (dark, light).
    fn alpha(self) -> f32 {
        let light = LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed);
        match (self, light) {
            (GridStyle::Halo, false) => 0.08,
            (GridStyle::Halo, true) => 0.10,
            (GridStyle::Dots, false) => 0.12,
            (GridStyle::Dots, true) => 0.16,
            (GridStyle::Lines, false) => 0.02,
            (GridStyle::Lines, true) => 0.035,
        }
    }
}

/// Edge fades, px: the decor melts into its surroundings.
#[derive(Clone, Copy, Default)]
pub(super) struct Fade {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// One area to decorate this frame.
pub(super) struct Spec {
    pub id: &'static str,
    pub rect: egui::Rect,
    pub cell: f32,
    /// Fixed row count (the toolbar: 2); None fills the height.
    pub rows: Option<usize>,
    pub skip_top: usize,
    pub max: usize,
    pub base: f32,
    pub word_fs: f32,
    pub fade: Fade,
}

pub(super) struct Decor {
    rng: Rng,
    zones: Vec<(&'static str, (usize, usize), Zone)>,
    motion_checked: Option<Instant>,
    motion_on: bool,
}

impl Default for Decor {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        Self { rng: Rng::new(seed), zones: Vec::new(), motion_checked: None, motion_on: true }
    }
}

/// Windows' "Show animations in Windows" setting.
#[cfg(windows)]
fn system_animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut on = windows::Win32::Foundation::BOOL(1);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_err() || on.as_bool()
}
#[cfg(not(windows))]
fn system_animations_on() -> bool {
    true
}

fn tone_col(t: Tone) -> Color32 {
    match t {
        Tone::Down => down_col(),
        Tone::Up => up_text(),
        Tone::Red => tone("red"),
        Tone::Text2 => text2(),
        Tone::Violet => tone("purple"),
    }
}

fn ink() -> Color32 {
    if LIGHT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        Color32::from_rgb(29, 32, 37)
    } else {
        Color32::WHITE
    }
}

/// 0..1 multiplier from the zone's edge fades at `p`.
fn fade_at(rect: egui::Rect, f: Fade, p: egui::Pos2) -> f32 {
    let edge = |d: f32, len: f32| if len > 0.0 { (d / len).clamp(0.0, 1.0) } else { 1.0 };
    edge(p.y - rect.min.y, f.top) * edge(rect.max.y - p.y, f.bottom) * edge(p.x - rect.min.x, f.left) * edge(rect.max.x - p.x, f.right)
}

/// A drawn arrow (the UI font is not trusted to have one),
/// `h` tall, centred on `c`.
fn arrow(p: &egui::Painter, c: egui::Pos2, h: f32, down: bool, col: Color32) {
    let w = (h * 0.11).max(1.0);
    let s = if down { 1.0 } else { -1.0 };
    let tip = egui::pos2(c.x, c.y + s * h / 2.0);
    let tail = egui::pos2(c.x, c.y - s * h / 2.0);
    let stroke = Stroke::new(w, col);
    p.line_segment([tail, tip], stroke);
    let k = h * 0.3;
    p.add(egui::Shape::line(vec![egui::pos2(c.x - k, tip.y - s * k), tip, egui::pos2(c.x + k, tip.y - s * k)], stroke));
}

impl Decor {
    /// Whether elements may move: off when Windows animations
    /// are turned off (re-read every 10 s).
    pub(super) fn motion_allowed(&mut self) -> bool {
        if self.motion_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            self.motion_checked = Some(Instant::now());
            self.motion_on = system_animations_on();
        }
        self.motion_on
    }

    /// Paint one zone. `motion` false draws only the grid
    /// (Lines and Dots) and no elements. Returns true while
    /// something is animating, so the caller keeps repainting.
    pub(super) fn paint(&mut self, painter: &egui::Painter, spec: &Spec, style: GridStyle, motion: bool, now: f64) -> bool {
        let rect = spec.rect;
        let cell = spec.cell;
        if rect.width() < cell * 2.0 || rect.height() < cell {
            return false;
        }
        let cols = (rect.width() / cell).floor() as usize;
        let rows = spec.rows.unwrap_or((rect.height() / cell).floor() as usize).max(1);
        let origin = egui::pos2(
            (rect.min.x + (rect.width() - cols as f32 * cell) / 2.0).round(),
            (rect.min.y + (rect.height() - rows as f32 * cell) / 2.0).round(),
        );
        // (Re)build the zone when its grid changed size.
        let idx = match self.zones.iter().position(|(id, _, _)| *id == spec.id) {
            Some(i) if self.zones[i].1 == (cols, rows) => i,
            found => {
                let word_box = R { x0: 4.0, y0: 4.0 + spec.skip_top as f32 * cell, x1: cols as f32 * cell - 4.0, y1: rows as f32 * cell - 4.0 };
                let max = spec.max.min((cols * rows.saturating_sub(spec.skip_top)) / 3).max(1);
                let z = Zone::new(cell, cols, rows, spec.skip_top, word_box, max, spec.base, spec.word_fs, now, &mut self.rng);
                match found {
                    Some(i) => {
                        self.zones[i] = (spec.id, (cols, rows), z);
                        i
                    }
                    None => {
                        self.zones.push((spec.id, (cols, rows), z));
                        self.zones.len() - 1
                    }
                }
            }
        };
        let ctx = painter.ctx().clone();
        let measure = |t: &str, fs: f32| ctx.fonts(|f| f.layout_no_wrap(t.to_string(), egui::FontId::proportional(fs.max(1.0)), Color32::WHITE).size().x);
        let zone = &mut self.zones[idx].2;
        if motion {
            zone.step(now, &mut self.rng, &measure);
        }

        // Where the elements are this frame (screen coordinates).
        struct Shown {
            c: egui::Pos2,
            o: f32,
            s: f32,
            i: usize,
        }
        let mut shown: Vec<Shown> = Vec::new();
        if motion {
            for (i, e) in zone.elems.iter().enumerate() {
                let Some(rc) = e.rect else { continue };
                let (o, dy, s) = envelope(e, now);
                if o <= 0.005 {
                    continue;
                }
                let (x, y) = rc.center();
                let c = egui::pos2(origin.x + x, origin.y + y + dy);
                shown.push(Shown { c, o: o * fade_at(rect, spec.fade, c), s, i });
            }
        }

        // ---- grid ----
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let base = style.alpha();
        let ink = ink();
        let halo = |p: egui::Pos2| -> f32 {
            shown
                .iter()
                .map(|e| (e.o * 2.6).min(1.0) * (1.0 - e.c.distance(p) / (2.0 * cell)).max(0.0))
                .fold(0.0, f32::max)
        };
        let first = |lo: f32, o: f32| o - ((o - lo) / cell).ceil() * cell;
        let x_start = first(rect.min.x, origin.x);
        let y_start = first(rect.min.y, origin.y);
        let xs: Vec<f32> = (0..).map(|k| x_start + k as f32 * cell).take_while(|x| *x <= rect.max.x).collect();
        let ys: Vec<f32> = (0..).map(|k| y_start + k as f32 * cell).take_while(|y| *y <= rect.max.y).collect();
        match style {
            GridStyle::Dots => {
                for &x in &xs {
                    for &y in &ys {
                        let p = egui::pos2(x, y);
                        let a = base * fade_at(rect, spec.fade, p);
                        if a > 0.002 {
                            painter.circle_filled(p, 1.1, ink.gamma_multiply(a));
                        }
                    }
                }
            }
            GridStyle::Lines | GridStyle::Halo => {
                // Segment by segment, so each can take its own
                // opacity (edge fades, halo distance).
                let seg = |a: egui::Pos2, b: egui::Pos2| {
                    let m = egui::pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                    let k = if style == GridStyle::Halo { halo(m) } else { 1.0 };
                    let al = base * k * fade_at(rect, spec.fade, m);
                    if al > 0.002 {
                        painter.line_segment([a, b], Stroke::new(1.0_f32, ink.gamma_multiply(al)));
                    }
                };
                let step = cell / 2.0;
                for &x in &xs {
                    let x = x + 0.5;
                    let mut y = rect.min.y;
                    while y < rect.max.y {
                        let y2 = (y + step).min(rect.max.y);
                        seg(egui::pos2(x, y), egui::pos2(x, y2));
                        y = y2;
                    }
                }
                for &y in &ys {
                    let y = y + 0.5;
                    let mut x = rect.min.x;
                    while x < rect.max.x {
                        let x2 = (x + step).min(rect.max.x);
                        seg(egui::pos2(x, y), egui::pos2(x2, y));
                        x = x2;
                    }
                }
            }
        }

        // ---- elements ----
        for sh in &shown {
            let e = &zone.elems[sh.i];
            let fs = e.fs * sh.s;
            let accent = match e.kind {
                Kind::Word => tone_col(WORDS[e.word].1),
                Kind::Icon => tone_col(ICONS[e.icon].1),
                _ if e.down => down_col(),
                _ => up_text(),
            }
            .gamma_multiply(sh.o);
            let text_col = pal().text.gamma_multiply(sh.o);
            match e.kind {
                Kind::Icon => {
                    let side = (cell - 12.0).min(zone.base * 1.4 * e.scale) * sh.s;
                    icons::paint(&painter, ICONS[e.icon].0, egui::Rect::from_center_size(sh.c, Vec2::splat(side)), accent, 2.0);
                }
                Kind::Arrow => arrow(&painter, sh.c, fs * 0.9, e.down, accent),
                Kind::Num | Kind::Pair => {
                    let font = egui::FontId::proportional(fs);
                    let g = ctx.fonts(|f| f.layout_no_wrap(NUMS[e.num].to_string(), font, text_col));
                    let aw = if e.kind == Kind::Pair { ARROW_EM * fs + PAIR_GAP } else { 0.0 };
                    let left = sh.c.x - (aw + g.size().x) / 2.0;
                    if e.kind == Kind::Pair {
                        arrow(&painter, egui::pos2(left + ARROW_EM * fs / 2.0, sh.c.y), fs * 0.8, e.down, accent);
                    }
                    painter.galley(egui::pos2(left + aw, sh.c.y - g.size().y / 2.0), g, text_col);
                }
                Kind::Word => {
                    let mut job = egui::text::LayoutJob::default();
                    job.append(
                        WORDS[e.word].0,
                        0.0,
                        egui::TextFormat { font_id: egui::FontId::proportional(fs), color: accent, extra_letter_spacing: 0.12 * fs, ..Default::default() },
                    );
                    let g = ctx.fonts(|f| f.layout_job(job));
                    painter.galley(sh.c - g.size() / 2.0, g, accent);
                }
            }
        }
        motion
    }
}

impl FluxApp {
    /// Paint a decor zone if the decor is on, and keep it moving
    /// (20 frames a second) only while the window is visible.
    pub(super) fn paint_decor(&mut self, painter: &egui::Painter, spec: &Spec, now: f64) {
        if !self.decor_on {
            return;
        }
        let ctx = painter.ctx().clone();
        let hidden = ctx.input(|i| i.viewport().minimized.unwrap_or(false)) || tray::main_minimized();
        if hidden {
            return;
        }
        let motion = self.decor.motion_allowed();
        if self.decor.paint(painter, spec, self.decor_grid, motion, now) {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
