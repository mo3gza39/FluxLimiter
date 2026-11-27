//! The Flow page ("Riverbed"): every app's traffic drawn as a
//! stream of water, and every limit as a gate you drag.
//!
//! * Download streams flow left -> right above the midline
//!   (cyan); upload streams flow right -> left below it
//!   (violet), mirrored lane for lane.
//! * A limited stream has a gate at 62% of the canvas. The gate
//!   opening is drawn on the same scale as the water, so it is
//!   visible at a glance whether the stream is wider than its
//!   gate. Upstream of the gate a reservoir fills with the
//!   packets the limiter holds right now; downstream the band
//!   narrows to the REAL shaped rate the engine reports.
//!   Dropped packets spill off the gate as amber droplets.
//! * Dragging a gate sets the limit; double-click removes it.
//!
//! All layout / scaling / spring maths lives in `flow_view`
//! (pure, unit-tested); this file only paints and wires input.
//! It is a child module of `main`, so it reads `FluxApp`'s
//! private fields directly.

use super::*;
use eframe::egui;
use eframe::egui::{Align, Align2, FontId, Mesh, Pos2, Rect, Rounding, Sense, Shape};
use fluxlimiter::flow_view::{
    drag_y_to_kbps, drop_delta, lane_width, order_lanes, particles_for, snap_kbps, LaneId,
    LaneInput, OrderBy, ParticleKind, ParticlePool, PeakNorm, Spring, MAX_LIMIT_KBPS,
    MIN_LIMIT_KBPS,
};
use std::collections::{HashMap, HashSet};

/// An in-progress gate drag. The limit is only written when the
/// drag ends; until then the gate is drawn at `live_kbps`.
pub(super) struct GateDrag {
    exe_key: String,
    exe_path: String,
    app_name: String,
    is_down: bool,
    creating: bool,
    live_kbps: u32,
}

/// Remembers the engine's cumulative drop counters between
/// polls so the dock can tell "dropping right now" from
/// "dropped once, long ago".
#[derive(Default)]
struct DropTracker {
    prev: HashMap<String, u64>,
    last_drop_at: Option<Instant>,
}

/// What the dock needs to know about the limiter's queue.
#[derive(Default)]
pub(super) struct GatePressure {
    pub active: bool,
    pub max_queued: u64,
    pub recent_drop: bool,
    /// (exe file name, queued, dropped) of the busiest gate.
    pub worst: Option<(String, u64, u64)>,
}

impl GatePressure {
    /// The extra balloon line, only when something is queued
    /// or has been dropped.
    pub(super) fn hover_line(&self) -> Option<String> {
        if !self.active {
            return None;
        }
        let (name, q, d) = self.worst.as_ref()?;
        if *q == 0 && *d == 0 {
            return None;
        }
        Some(format!("Gate: {name} {q} queued, {d} dropped"))
    }
}

/// Per-page UI state: springs, queue smoothing, particle pool.
pub(super) struct FlowState {
    order_by: OrderBy,
    calm_mode: bool,
    last_frame: Instant,
    last_tick: Instant,
    lane_w: HashMap<(String, bool), Spring>,
    shaped_w: HashMap<(String, bool), Spring>,
    gate_open: HashMap<(String, bool), Spring>,
    sink_until: HashMap<(String, bool), Instant>,
    queue_smooth: HashMap<String, f32>,
    queue_peak: PeakNorm,
    drop_prev: HashMap<String, u64>,
    dash_accum: HashMap<(String, bool), f32>,
    pool: ParticlePool,
    drag: Option<GateDrag>,
    drops: Mutex<DropTracker>,
}

impl Default for FlowState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            order_by: OrderBy::LiveRate,
            calm_mode: false,
            last_frame: now,
            last_tick: now.checked_sub(Duration::from_secs(2)).unwrap_or(now),
            lane_w: HashMap::new(),
            shaped_w: HashMap::new(),
            gate_open: HashMap::new(),
            sink_until: HashMap::new(),
            queue_smooth: HashMap::new(),
            queue_peak: PeakNorm::new(0.18),
            drop_prev: HashMap::new(),
            dash_accum: HashMap::new(),
            pool: ParticlePool::default(),
            drag: None,
            drops: Mutex::new(DropTracker::default()),
        }
    }
}

/// One lane's data, gathered once per frame.
struct LaneRow {
    key: String,
    label: String,
    exe_path: String,
    is_app: bool,
    down_bps: f64,
    up_bps: f64,
    session_down: u64,
    session_up: u64,
    connections: u32,
    rule_down: Option<u32>,
    rule_up: Option<u32>,
}

/// Appends a sine-meandering band to a triangle strip.
#[allow(clippy::too_many_arguments)]
fn append_meander_strip(
    verts: &mut Vec<egui::epaint::Vertex>,
    indices: &mut Vec<u32>,
    x0: f32,
    x1: f32,
    y_center: f32,
    w0: f32,
    w1: f32,
    phase: f32,
    col: Color32,
) {
    if x1 <= x0 + 0.5 || (w0 < 0.5 && w1 < 0.5) {
        return;
    }
    const STEPS: usize = 24;
    let base = verts.len() as u32;
    let dx = x1 - x0;
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let w = w0 + (w1 - w0) * t;
        let half = (w * 0.5).max(0.75);
        let meander = (t * std::f32::consts::TAU * 1.5 + phase).sin() * 3.0 * (w / 24.0).clamp(0.15, 1.0);
        let yc = y_center + meander;
        let x = x0 + dx * t;
        verts.push(egui::epaint::Vertex {
            pos: Pos2::new(x, yc - half),
            uv: egui::epaint::WHITE_UV,
            color: col,
        });
        verts.push(egui::epaint::Vertex {
            pos: Pos2::new(x, yc + half),
            uv: egui::epaint::WHITE_UV,
            color: col,
        });
    }
    for i in 0..STEPS as u32 {
        let v = base + i * 2;
        indices.extend_from_slice(&[v, v + 1, v + 2, v + 1, v + 3, v + 2]);
    }
}

fn paint_dashed_segment(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    const DASH: f32 = 4.0;
    const GAP: f32 = 3.0;
    let delta = b - a;
    let len = delta.length();
    if len <= 0.5 {
        return;
    }
    let dir = delta / len;
    let mut t = 0.0_f32;
    while t < len {
        let t1 = (t + DASH).min(len);
        painter.line_segment([a + dir * t, a + dir * t1], stroke);
        t += DASH + GAP;
    }
}

/// All four sides, dashed (an offline gate).
fn paint_dashed_rect(painter: &egui::Painter, rect: Rect, stroke: Stroke) {
    if rect.width() < 0.5 || rect.height() < 0.5 {
        return;
    }
    paint_dashed_segment(painter, rect.left_top(), rect.right_top(), stroke);
    paint_dashed_segment(painter, rect.right_top(), rect.right_bottom(), stroke);
    paint_dashed_segment(painter, rect.right_bottom(), rect.left_bottom(), stroke);
    paint_dashed_segment(painter, rect.left_bottom(), rect.left_top(), stroke);
}

/// One enforced gate post: a vertical cyan -> violet gradient
/// (the app's reserved gradient), sampled over the whole bar so
/// the two posts of one gate read as one object.
fn paint_gate_post(painter: &egui::Painter, post: Rect, bar: Rect) {
    if post.height() < 0.5 {
        return;
    }
    let at = |y: f32| {
        CYAN.lerp_to_gamma(PURPLE, ((y - bar.top()) / bar.height().max(1.0)).clamp(0.0, 1.0))
    };
    let (ct, cb) = (at(post.top()), at(post.bottom()));
    let uv = egui::epaint::WHITE_UV;
    let mut mesh = Mesh::default();
    mesh.vertices.extend_from_slice(&[
        egui::epaint::Vertex { pos: post.left_top(), uv, color: ct },
        egui::epaint::Vertex { pos: post.right_top(), uv, color: ct },
        egui::epaint::Vertex { pos: post.left_bottom(), uv, color: cb },
        egui::epaint::Vertex { pos: post.right_bottom(), uv, color: cb },
    ]);
    mesh.indices.extend_from_slice(&[0, 1, 2, 1, 3, 2]);
    painter.add(Shape::mesh(mesh));
}

fn paint_pill_label(painter: &egui::Painter, center: Pos2, text: &str, bg: Color32, border: Color32, fg: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(11.0), fg);
    let pad = Vec2::new(10.0, 4.0);
    let pill = Rect::from_center_size(center, galley.size() + pad * 2.0);
    painter.rect_filled(pill, Rounding::same(6.0), bg);
    painter.rect_stroke(pill, Rounding::same(6.0), Stroke::new(1.0, border));
    painter.galley(pill.min + pad, galley, fg);
}

fn trim_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn lane_tooltip(
    ui: &mut egui::Ui,
    row: &LaneRow,
    live: Option<&engine_client::LiveLimit>,
    limited: bool,
    engine_enforced: bool,
    use_bits: bool,
) {
    ui.label(RichText::new(&row.label).strong());
    if !row.exe_path.is_empty() {
        ui.label(RichText::new(&row.exe_path).small().color(pal().muted));
    }
    ui.separator();
    ui.label(format!(
        "Live: \u{2193} {}  \u{2191} {}",
        format_speed(row.down_bps, use_bits),
        format_speed(row.up_bps, use_bits)
    ));
    ui.label(format!(
        "Session: \u{2193} {}  \u{2191} {}",
        format_bytes(row.session_down),
        format_bytes(row.session_up)
    ));
    ui.label(format!("Connections: {}", row.connections));
    if limited {
        ui.separator();
        match (engine_enforced, live) {
            (true, Some(l)) => {
                ui.label(format!(
                    "Shaped: \u{2193} {}  \u{2191} {}",
                    format_speed(l.down_rate_kbps * 1024.0, use_bits),
                    format_speed(l.up_rate_kbps * 1024.0, use_bits)
                ));
                ui.label(format!("Queued: {}  Dropped: {}", l.queued, l.dropped));
            }
            _ => {
                ui.label(RichText::new("Gate offline: limit saved, not enforced").color(AMBER));
            }
        }
    }
}

impl FluxApp {
    /// The limiter's queue state for the dock (called from
    /// `sync_dock`, which takes `&self`, hence the Mutex).
    pub(super) fn gate_pressure(&self) -> GatePressure {
        let snap = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        if !(snap.connected && snap.running) {
            return GatePressure::default();
        }
        let now = Instant::now();
        let mut gp = GatePressure { active: true, ..Default::default() };
        let mut worst: Option<(&String, u64, u64)> = None;
        if let Ok(mut tr) = self.flow.drops.lock() {
            tr.prev.retain(|k, _| snap.apps.contains_key(k));
            for (exe, l) in &snap.apps {
                if l.down_kbps.is_none() && l.up_kbps.is_none() {
                    continue;
                }
                gp.max_queued = gp.max_queued.max(l.queued);
                let prev = tr.prev.insert(exe.clone(), l.dropped);
                if drop_delta(prev, l.dropped) > 0 {
                    tr.last_drop_at = Some(now);
                }
                let better = match worst {
                    None => true,
                    Some((_, q, d)) => (l.queued, l.dropped) > (q, d),
                };
                if better {
                    worst = Some((exe, l.queued, l.dropped));
                }
            }
            gp.recent_drop = tr
                .last_drop_at
                .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(2));
        }
        gp.worst = worst.map(|(exe, q, d)| {
            let short = std::path::Path::new(exe)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(exe.as_str())
                .to_string();
            (short, q, d)
        });
        gp
    }

    /// Dashboard strip: the same river, 96 px tall, top 5
    /// lanes, no labels. Clicking it opens the Flow page.
    pub(super) fn flow_strip(&mut self, ui: &mut egui::Ui) {
        let engine_snap = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        let w = ui.available_width().max(200.0);
        let resp = self.render_river_canvas(ui, Vec2::new(w, 96.0), 5, false, &engine_snap);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            self.page = Page::Flow;
        }
    }

    pub(super) fn flow_page(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let engine_snap = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        let engine_enforced = engine_snap.connected && engine_snap.running;

        let limited_count = self
            .snap
            .apps
            .iter()
            .filter(|a| {
                !a.exe_path.is_empty() && {
                    let r = self.rules.get_or_default(&a.exe_path, &a.name);
                    r.limit_down_kbps.is_some() || r.limit_up_kbps.is_some()
                }
            })
            .count();

        egui::Frame::none()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .rounding(Rounding::same(8.0))
            .inner_margin(egui::Margin::symmetric(12.0, 6.0))
            .show(ui, |ui| {
                ui.set_min_height(24.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("\u{2193} {}", format_speed(self.snap.down_bps, self.use_bits)))
                            .color(down_col())
                            .strong()
                            .size(13.0),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("\u{2191} {}", format_speed(self.snap.up_bps, self.use_bits)))
                            .color(up_text())
                            .strong()
                            .size(13.0),
                    );
                    ui.separator();
                    ui.label(RichText::new(format!("{limited_count}")).color(CYAN).strong().size(12.5));
                    ui.label(RichText::new("limited").size(12.0).color(p.muted));
                    if limited_count > 0 && !engine_enforced {
                        ui.separator();
                        ui.label(
                            RichText::new("Gate offline: limit saved, not enforced")
                                .size(11.5)
                                .color(AMBER),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        for (is_calm, label) in [(false, "Live"), (true, "Calm")] {
                            let active = self.flow.calm_mode == is_calm;
                            let btn = egui::Button::new(
                                RichText::new(label).size(11.5).color(if active { p.text } else { p.muted }),
                            )
                            .fill(if active { p.border } else { Color32::TRANSPARENT })
                            .rounding(Rounding::same(5.0));
                            if ui.add(btn).clicked() {
                                self.flow.calm_mode = is_calm;
                                if is_calm {
                                    self.flow.pool.clear();
                                }
                            }
                        }
                        ui.label(RichText::new("Motion:").size(11.5).color(p.muted));
                        ui.add_space(10.0);
                        for (mode, label) in [(OrderBy::LiveRate, "Live rate"), (OrderBy::TodayBytes, "Session")] {
                            let active = self.flow.order_by == mode;
                            let btn = egui::Button::new(
                                RichText::new(label).size(11.5).color(if active { p.text } else { p.muted }),
                            )
                            .fill(if active { p.border } else { Color32::TRANSPARENT })
                            .rounding(Rounding::same(5.0));
                            if ui.add(btn).clicked() {
                                self.flow.order_by = mode;
                            }
                        }
                        ui.label(RichText::new("Order:").size(11.5).color(p.muted));
                    });
                });
            });

        ui.add_space(8.0);
        let avail = ui.available_size();
        let canvas = Vec2::new(avail.x.max(320.0), (avail.y - 4.0).clamp(240.0, 2000.0));
        let _ = self.render_river_canvas(ui, canvas, 12, true, &engine_snap);
    }

    /// Paints the river into a `canvas_size` box. `interactive`
    /// is true on the Flow page (labels, gates you can drag)
    /// and false for the dashboard strip.
    fn render_river_canvas(
        &mut self,
        ui: &mut egui::Ui,
        canvas_size: Vec2,
        max_lanes: usize,
        interactive: bool,
        engine_snap: &engine_client::EngineView,
    ) -> egui::Response {
        let p = pal();
        let (rect, canvas_resp) = ui.allocate_exact_size(canvas_size, Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, Rounding::same(10.0), p.card);
        painter.rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.0, p.border));

        let now_inst = Instant::now();
        let dt = now_inst
            .duration_since(self.flow.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.flow.last_frame = now_inst;
        let phase_t = ui.input(|i| i.time as f32);
        let engine_enforced = engine_snap.connected && engine_snap.running;
        let use_bits = self.use_bits;

        let mid_y = rect.center().y;
        let half_h = (rect.height() * 0.5 - 10.0).max(20.0);
        let mid_col = Color32::from_rgba_unmultiplied(p.muted.r(), p.muted.g(), p.muted.b(), 38);
        painter.line_segment(
            [Pos2::new(rect.left() + 8.0, mid_y), Pos2::new(rect.right() - 8.0, mid_y)],
            Stroke::new(1.0, mid_col),
        );
        // "Internet" (left) and "This PC" (right) edge bars.
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left() + 2.0, rect.top() + 8.0),
                Pos2::new(rect.left() + 5.0, rect.bottom() - 8.0),
            ),
            Rounding::same(1.5),
            CYAN.gamma_multiply(0.55),
        );
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.right() - 5.0, rect.top() + 8.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 8.0),
            ),
            Rounding::same(1.5),
            PURPLE.gamma_multiply(0.55),
        );

        if self.snap.apps.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Traffic will appear here as it flows",
                FontId::proportional(13.0),
                p.muted,
            );
            return canvas_resp;
        }
        if interactive {
            painter.text(
                Pos2::new(rect.left() + 12.0, rect.top() + 6.0),
                Align2::LEFT_TOP,
                "Internet",
                FontId::proportional(11.0),
                p.muted,
            );
            painter.text(
                Pos2::new(rect.right() - 12.0, rect.top() + 6.0),
                Align2::RIGHT_TOP,
                "This PC",
                FontId::proportional(11.0),
                p.muted,
            );
            // Esc abandons a drag; nothing was written yet.
            if self.flow.drag.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.flow.drag = None;
            }
        }

        // ---- lanes ----
        let inputs: Vec<LaneInput> = self
            .snap
            .apps
            .iter()
            .map(|a| LaneInput {
                key: if a.exe_path.is_empty() {
                    format!("name:{}", a.name.to_lowercase())
                } else {
                    a.exe_path.to_lowercase()
                },
                name: a.name.clone(),
                exe_path: a.exe_path.clone(),
                pid: a.pid,
                down_bps: a.down_rate,
                up_bps: a.up_rate,
                down_today: a.down_bytes,
                up_today: a.up_bytes,
                connections: a.connections,
            })
            .collect();
        let lanes = order_lanes(&inputs, self.flow.order_by, max_lanes);
        if lanes.is_empty() {
            return canvas_resp;
        }
        let rows: Vec<LaneRow> = lanes
            .iter()
            .map(|lane| match lane {
                LaneId::App(a) => {
                    let (rd, ru) = if a.exe_path.is_empty() {
                        (None, None)
                    } else {
                        let r = self.rules.get_or_default(&a.exe_path, &a.name);
                        (r.limit_down_kbps, r.limit_up_kbps)
                    };
                    LaneRow {
                        key: a.key.clone(),
                        label: a.name.clone(),
                        exe_path: a.exe_path.clone(),
                        is_app: true,
                        down_bps: a.down_bps,
                        up_bps: a.up_bps,
                        session_down: a.down_today,
                        session_up: a.up_today,
                        connections: a.connections,
                        rule_down: rd,
                        rule_up: ru,
                    }
                }
                LaneId::Other { count, down_bps, up_bps, down_today, up_today, connections } => LaneRow {
                    key: "__other__".to_string(),
                    label: format!("Other ({count} apps)"),
                    exe_path: String::new(),
                    is_app: false,
                    down_bps: *down_bps,
                    up_bps: *up_bps,
                    session_down: *down_today,
                    session_up: *up_today,
                    connections: *connections,
                    rule_down: None,
                    rule_up: None,
                },
            })
            .collect();

        let lane_count = rows.len();
        let slot_h = (half_h / lane_count as f32).clamp(6.0, 56.0);
        let label_w = if interactive { (rect.width() * 0.2).clamp(110.0, 170.0) } else { 0.0 };
        let x_left = rect.left() + 10.0;
        let band_left = x_left + label_w;
        let x_right = rect.right() - 10.0;
        let span_x = (x_right - band_left).max(40.0);
        let gate_x = band_left + span_x * 0.62;

        // One scale for water and gates.
        let mut max_rate_bps = 64.0 * 1024.0_f64;
        let mut all_idle = true;
        for r in &rows {
            if r.down_bps > 1.0 || r.up_bps > 1.0 {
                all_idle = false;
            }
            max_rate_bps = max_rate_bps.max(r.down_bps).max(r.up_bps);
            for k in [r.rule_down, r.rule_up].into_iter().flatten() {
                max_rate_bps = max_rate_bps.max(k as f64 * 1024.0);
            }
        }
        if let Some(d) = &self.flow.drag {
            max_rate_bps = max_rate_bps.max(d.live_kbps as f64 * 1024.0);
        }

        // Queue smoothing: one normaliser shared by all lanes.
        let mut max_smooth = 0.0_f32;
        if engine_enforced {
            self.flow.queue_smooth.retain(|k, _| engine_snap.apps.contains_key(k));
            for (k, l) in &engine_snap.apps {
                let sm = self.flow.queue_smooth.entry(k.clone()).or_insert(l.queued as f32);
                *sm += (l.queued as f32 - *sm) * (dt * 6.0).clamp(0.0, 1.0);
                max_smooth = max_smooth.max(*sm);
            }
        }
        let _ = self.flow.queue_peak.update(max_smooth, dt);
        let queue_peak = self.flow.queue_peak.peak.max(1.0);

        // Once a second: drop-counter deltas, and forget lanes that vanished.
        let tick = now_inst.duration_since(self.flow.last_tick) >= Duration::from_secs(1);
        if tick {
            self.flow.last_tick = now_inst;
            let keys: HashSet<&String> = rows.iter().map(|r| &r.key).collect();
            self.flow.lane_w.retain(|(k, _), _| keys.contains(k));
            self.flow.shaped_w.retain(|(k, _), _| keys.contains(k));
            self.flow.gate_open.retain(|(k, _), _| keys.contains(k));
            self.flow.dash_accum.retain(|(k, _), _| keys.contains(k));
            self.flow.drop_prev.retain(|k, _| engine_snap.apps.contains_key(k));
            self.flow.sink_until.retain(|_, until| *until > now_inst);
        }

        let mut verts: Vec<egui::epaint::Vertex> = Vec::with_capacity(lane_count * 4 * 50);
        let mut indices: Vec<u32> = Vec::with_capacity(lane_count * 4 * 144);
        let water_slot = painter.add(Shape::Noop);
        let mut any_moving = false;
        let mut any_limit = false;

        for (idx, row) in rows.iter().enumerate() {
            let live = engine_snap.apps.get(&row.key);

            // Effective limits (a drag in progress overrides the saved value).
            let (mut eff_down, mut eff_up) = (row.rule_down, row.rule_up);
            if let Some(d) = &self.flow.drag {
                if d.exe_key == row.key {
                    if d.is_down {
                        eff_down = Some(d.live_kbps);
                    } else {
                        eff_up = Some(d.live_kbps);
                    }
                }
            }
            if eff_down.is_some() || eff_up.is_some() {
                any_limit = true;
            }
            let reservoir_down = match (eff_down.is_some(), eff_up.is_some()) {
                (true, false) => Some(true),
                (false, true) => Some(false),
                (true, true) => Some(row.down_bps >= row.up_bps),
                (false, false) => None,
            };
            let q_fill = if engine_enforced {
                let sm = self.flow.queue_smooth.get(&row.key).copied().unwrap_or(0.0);
                (sm / queue_peak).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut drops_n = 0u32;
            if tick && engine_enforced && !self.flow.calm_mode {
                if let Some(l) = live {
                    let prev = self.flow.drop_prev.insert(row.key.clone(), l.dropped);
                    drops_n = particles_for(drop_delta(prev, l.dropped), 6);
                }
            }

            for is_down in [true, false] {
                let y_center = if is_down {
                    mid_y - (idx as f32 + 0.5) * slot_h
                } else {
                    mid_y + (idx as f32 + 0.5) * slot_h
                };
                let dir_rect = Rect::from_min_max(
                    Pos2::new(x_left, y_center - slot_h * 0.5),
                    Pos2::new(x_right, y_center + slot_h * 0.5),
                );
                let map_key = (row.key.clone(), is_down);
                let live_bps = if is_down { row.down_bps } else { row.up_bps };
                let limit = if is_down { eff_down } else { eff_up };
                let has_limit = limit.is_some();
                let usable = slot_h * 0.82;

                let shaped_bps = match (engine_enforced && has_limit, live) {
                    (true, Some(l)) => (if is_down { l.down_rate_kbps } else { l.up_rate_kbps }) * 1024.0,
                    _ => live_bps,
                };
                let target_live = lane_width(live_bps, max_rate_bps, usable);
                let target_shaped = lane_width(shaped_bps, max_rate_bps, usable);
                let live_w = self
                    .flow
                    .lane_w
                    .entry(map_key.clone())
                    .or_insert_with(|| Spring::new(target_live))
                    .step(target_live, dt);
                let shaped_w = self
                    .flow
                    .shaped_w
                    .entry(map_key.clone())
                    .or_insert_with(|| Spring::new(target_shaped))
                    .step(target_shaped, dt);
                if (live_w - target_live).abs() > 0.25 || (shaped_w - target_shaped).abs() > 0.25 {
                    any_moving = true;
                }

                let base = if is_down { down_col() } else { up_text() };
                let band = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), if has_limit { 185 } else { 150 });
                let phase = idx as f32 * 0.9
                    + if self.flow.calm_mode || all_idle {
                        0.0
                    } else if is_down {
                        -phase_t * 1.6
                    } else {
                        phase_t * 1.6
                    };

                // Water. Download: wide part left of the gate, shaped part right of it.
                // Upload mirrors that.
                if live_bps <= 1.0 && live_w < 0.5 && shaped_w < 0.5 {
                    // Idle lane: a faint line on the full page only. On the
                    // dashboard strip ten of these read as a barcode.
                    if interactive {
                        let idle = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 40);
                        painter.line_segment(
                            [Pos2::new(band_left, y_center), Pos2::new(x_right, y_center)],
                            Stroke::new(1.0, idle),
                        );
                    }
                } else if !has_limit {
                    append_meander_strip(&mut verts, &mut indices, band_left, x_right, y_center, live_w, live_w, phase, band);
                } else if is_down {
                    append_meander_strip(&mut verts, &mut indices, band_left, gate_x - 5.0, y_center, live_w, live_w, phase, band);
                    append_meander_strip(&mut verts, &mut indices, gate_x + 5.0, x_right, y_center, shaped_w, shaped_w, phase + 1.1, band);
                } else {
                    append_meander_strip(&mut verts, &mut indices, band_left, gate_x - 5.0, y_center, shaped_w, shaped_w, phase, band);
                    append_meander_strip(&mut verts, &mut indices, gate_x + 5.0, x_right, y_center, live_w, live_w, phase + 1.1, band);
                }

                // Reservoir upstream of the gate: what the limiter is holding right now.
                if engine_enforced && reservoir_down == Some(is_down) && q_fill > 0.02 {
                    let basin_w = 90.0_f32.min(span_x * 0.28);
                    let basin_h = (slot_h * 0.86 * q_fill).clamp(3.0, slot_h * 0.9);
                    let basin = if is_down {
                        Rect::from_min_max(
                            Pos2::new(gate_x - 5.0 - basin_w, y_center - basin_h * 0.5),
                            Pos2::new(gate_x - 5.0, y_center + basin_h * 0.5),
                        )
                    } else {
                        Rect::from_min_max(
                            Pos2::new(gate_x + 5.0, y_center - basin_h * 0.5),
                            Pos2::new(gate_x + 5.0 + basin_w, y_center + basin_h * 0.5),
                        )
                    };
                    painter.rect_filled(
                        basin,
                        Rounding::same(6.0),
                        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 110),
                    );
                    painter.rect_stroke(basin, Rounding::same(6.0), Stroke::new(1.0, AMBER.gamma_multiply(0.55)));
                }

                // Gate (only while limited, or sinking after removal).
                let sinking = self
                    .flow
                    .sink_until
                    .get(&map_key)
                    .is_some_and(|until| *until > now_inst);
                let bar_h = slot_h * 0.9;
                if has_limit || sinking {
                    let target_open = match limit {
                        Some(k) => lane_width(k as f64 * 1024.0, max_rate_bps, usable),
                        None => bar_h,
                    };
                    let open_px = self
                        .flow
                        .gate_open
                        .entry(map_key.clone())
                        .or_insert_with(|| Spring::new(target_open))
                        .step(target_open, dt);
                    if (open_px - target_open).abs() > 0.25 || sinking {
                        any_moving = true;
                    }
                    let bar = Rect::from_center_size(Pos2::new(gate_x, y_center), Vec2::new(10.0, bar_h));
                    let open_half = (open_px * 0.5).clamp(0.5, bar_h * 0.5);
                    let top_post = Rect::from_min_max(bar.min, Pos2::new(bar.max.x, y_center - open_half));
                    let bot_post = Rect::from_min_max(Pos2::new(bar.min.x, y_center + open_half), bar.max);
                    if engine_enforced {
                        paint_gate_post(&painter, top_post, bar);
                        paint_gate_post(&painter, bot_post, bar);
                    } else {
                        let dash = Stroke::new(
                            1.2,
                            Color32::from_rgba_unmultiplied(p.muted.r(), p.muted.g(), p.muted.b(), 190),
                        );
                        paint_dashed_rect(&painter, top_post, dash);
                        paint_dashed_rect(&painter, bot_post, dash);
                    }
                    if interactive {
                        if let Some(k) = limit {
                            // Knob on the opening's lip, then the tag.
                            let knob = Pos2::new(gate_x, y_center - open_half);
                            painter.circle_filled(knob, 4.0, GRAD_INK);
                            painter.circle_stroke(knob, 4.0, Stroke::new(1.2, base));
                            let q = live.map(|l| l.queued).unwrap_or(0);
                            let speed = format_speed(k as f64 * 1024.0, use_bits);
                            let tag = if engine_enforced {
                                format!("{speed} \u{00b7} {q} queued")
                            } else {
                                format!("{speed} \u{00b7} saved")
                            };
                            painter.text(
                                Pos2::new(gate_x, bar.top() - 1.0),
                                Align2::CENTER_BOTTOM,
                                tag,
                                FontId::proportional(10.0),
                                p.muted,
                            );
                            if engine_enforced && reservoir_down == Some(is_down) {
                                if let Some(l) = live {
                                    if l.dropped > 0 {
                                        painter.text(
                                            Pos2::new(gate_x, bar.bottom() + 1.0),
                                            Align2::CENTER_TOP,
                                            format!("\u{25be} {} dropped", l.dropped),
                                            FontId::proportional(10.0),
                                            AMBER,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                // Motion (Live mode only): one dash per ~70 px of travel, droplets on new drops.
                if !self.flow.calm_mode && !all_idle {
                    if live_bps > 512.0 {
                        let speed = (((live_bps / max_rate_bps).sqrt() as f32) * 400.0).clamp(30.0, 400.0);
                        let acc = self.flow.dash_accum.entry(map_key.clone()).or_insert(0.0);
                        *acc += dt * speed;
                        while *acc >= 70.0 {
                            *acc -= 70.0;
                            let (sx, vx) = if is_down { (band_left + 6.0, speed) } else { (x_right - 6.0, -speed) };
                            let ttl = (span_x / speed).clamp(0.4, 8.0);
                            let _ = self.flow.pool.spawn(
                                ParticleKind::Dash { is_down },
                                sx,
                                y_center,
                                vx,
                                0.0,
                                ttl,
                                idx as u16,
                            );
                        }
                    }
                    if drops_n > 0 && has_limit && reservoir_down == Some(is_down) {
                        for n in 0..drops_n {
                            let spread = n as f32 - drops_n as f32 * 0.5;
                            let _ = self.flow.pool.spawn(
                                ParticleKind::Droplet,
                                gate_x,
                                y_center,
                                (if is_down { 18.0 } else { -18.0 }) + spread * 6.0,
                                -30.0 - n as f32 * 4.0,
                                0.7,
                                idx as u16,
                            );
                        }
                    }
                }

                // Labels (name on the download row, rates on the upload row).
                if interactive {
                    if is_down {
                        painter.text(
                            Pos2::new(x_left + 4.0, y_center),
                            Align2::LEFT_CENTER,
                            trim_label(&row.label, ((label_w - 8.0) / 6.5) as usize),
                            FontId::proportional(11.0),
                            if row.is_app { p.text } else { p.muted },
                        );
                    } else if slot_h >= 11.0 {
                        painter.text(
                            Pos2::new(x_left + 4.0, y_center),
                            Align2::LEFT_CENTER,
                            format!(
                                "\u{2193} {}  \u{2191} {}",
                                format_speed(row.down_bps, use_bits),
                                format_speed(row.up_bps, use_bits)
                            ),
                            FontId::proportional(9.5),
                            p.muted,
                        );
                    }
                }

                // Input (full page only, real apps only). The lane is registered
                // BEFORE the gate so the gate sits on top and gets drag / double-click.
                if interactive && row.is_app {
                    let lane_id = ui.id().with(("flow_lane", row.key.as_str(), is_down));
                    let lane_resp = ui.interact(dir_rect, lane_id, Sense::click());
                    let gate_rect = Rect::from_center_size(
                        Pos2::new(gate_x, y_center),
                        Vec2::new(22.0, slot_h.max(16.0)),
                    );
                    let gate_id = ui.id().with(("flow_gate", row.key.as_str(), is_down));
                    let gate_resp = ui.interact(gate_rect, gate_id, Sense::click_and_drag());
                    if gate_resp.hovered() || gate_resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    }
                    let name = self
                        .snap
                        .apps
                        .iter()
                        .find(|a| a.exe_path.eq_ignore_ascii_case(&row.exe_path))
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| row.label.clone());

                    if has_limit && gate_resp.double_clicked() {
                        let mut r = self.rules.get_or_default(&row.exe_path, &name);
                        if is_down {
                            r.limit_down_kbps = None;
                        } else {
                            r.limit_up_kbps = None;
                        }
                        self.rules.set(r);
                        self.flow
                            .sink_until
                            .insert(map_key.clone(), now_inst + Duration::from_millis(200));
                        self.flow.drag = None;
                    } else if gate_resp.drag_started() && self.flow.drag.is_none() {
                        let start = match limit {
                            Some(k) => k,
                            None => snap_kbps((live_bps / 1024.0).max(1.0)),
                        };
                        self.flow.drag = Some(GateDrag {
                            exe_key: row.key.clone(),
                            exe_path: row.exe_path.clone(),
                            app_name: name.clone(),
                            is_down,
                            creating: !has_limit,
                            live_kbps: start.clamp(MIN_LIMIT_KBPS, MAX_LIMIT_KBPS),
                        });
                    }

                    let dragging_here = self
                        .flow
                        .drag
                        .as_ref()
                        .is_some_and(|d| d.exe_key == row.key && d.is_down == is_down);
                    if dragging_here {
                        any_moving = true;
                        if let Some(ptr) = ui.ctx().pointer_interact_pos() {
                            let kbps = drag_y_to_kbps(ptr.y, dir_rect.top(), dir_rect.bottom(), max_rate_bps)
                                .clamp(MIN_LIMIT_KBPS, MAX_LIMIT_KBPS);
                            let mut creating = false;
                            if let Some(d) = self.flow.drag.as_mut() {
                                d.live_kbps = kbps;
                                creating = d.creating;
                            }
                            let text = format!(
                                "{}{}",
                                if creating { "New gate: " } else { "" },
                                format_speed(kbps as f64 * 1024.0, use_bits)
                            );
                            let at = Pos2::new(gate_x, (ptr.y - 20.0).clamp(rect.top() + 14.0, rect.bottom() - 14.0));
                            paint_pill_label(&painter, at, &text, p.card, p.border, p.text);
                        }
                        if gate_resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                            if let Some(d) = self.flow.drag.take() {
                                let mut r = self.rules.get_or_default(&d.exe_path, &d.app_name);
                                if d.is_down {
                                    r.limit_down_kbps = Some(d.live_kbps);
                                } else {
                                    r.limit_up_kbps = Some(d.live_kbps);
                                }
                                self.rules.set(r);
                            }
                        }
                    }

                    if lane_resp.clicked() && self.flow.drag.is_none() {
                        let cur = self.rules.get_or_default(&row.exe_path, &name);
                        self.quick_limit = Some(QuickLimit::from_rule(&cur));
                    }
                    if let Some(app_row) = self
                        .snap
                        .apps
                        .iter()
                        .find(|a| a.exe_path.eq_ignore_ascii_case(&row.exe_path))
                    {
                        app_context_menu(
                            &lane_resp,
                            app_row,
                            &mut self.rules,
                            &self.fw_result,
                            &self.fw_states,
                            &mut self.quick_limit,
                        );
                    }
                    if self.flow.drag.is_none() {
                        let limited = row.rule_down.is_some() || row.rule_up.is_some();
                        let tip = |ui: &mut egui::Ui| {
                            lane_tooltip(ui, row, live, limited, engine_enforced, use_bits)
                        };
                        if gate_resp.hovered() {
                            gate_resp.clone().on_hover_ui(tip);
                        } else {
                            lane_resp.clone().on_hover_ui(tip);
                        }
                    }
                } else if interactive {
                    let id = ui.id().with(("flow_other", row.key.as_str(), is_down));
                    let resp = ui.interact(dir_rect, id, Sense::hover());
                    resp.on_hover_ui(|ui| lane_tooltip(ui, row, None, false, engine_enforced, use_bits));
                }
            }
        }

        // Water goes into the slot reserved before the gates, so gates and labels sit on top.
        if !verts.is_empty() {
            let mesh = Mesh {
                indices,
                vertices: verts,
                texture_id: egui::TextureId::default(),
            };
            painter.set(water_slot, Shape::mesh(mesh));
        }

        // Particles.
        if !self.flow.calm_mode && !all_idle {
            self.flow.pool.step(dt);
            for pt in self.flow.pool.iter_alive() {
                if !rect.contains(Pos2::new(pt.x, pt.y)) {
                    continue;
                }
                let alpha_f = 1.0 - pt.progress();
                match pt.kind {
                    ParticleKind::Dash { is_down } => {
                        let c = if is_down { down_col() } else { up_text() };
                        let col = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 89);
                        painter.line_segment(
                            [Pos2::new(pt.x - 5.0, pt.y), Pos2::new(pt.x + 5.0, pt.y)],
                            Stroke::new(2.0, col),
                        );
                    }
                    ParticleKind::Droplet => {
                        let col = Color32::from_rgba_unmultiplied(AMBER.r(), AMBER.g(), AMBER.b(), (alpha_f * 235.0) as u8);
                        painter.circle_filled(Pos2::new(pt.x, pt.y), 2.6, col);
                    }
                }
            }
            if self.flow.pool.alive_count() > 0 {
                any_moving = true;
            }
        } else {
            self.flow.pool.clear();
        }

        if all_idle {
            paint_pill_label(&painter, Pos2::new(rect.center().x, mid_y), "Still water", p.card, p.border, p.muted);
        }
        if interactive && any_limit && !engine_enforced {
            paint_pill_label(
                &painter,
                Pos2::new(gate_x, rect.bottom() - 16.0),
                "Gate offline: limit saved, not enforced",
                p.card,
                AMBER.gamma_multiply(0.6),
                AMBER,
            );
        }

        // 60 fps only while focused, in Live mode and something moves; otherwise 4 fps.
        let focused = ui.ctx().input(|i| i.focused);
        let live_moving = !self.flow.calm_mode && (!all_idle || any_moving);
        ui.ctx().request_repaint_after(if focused && live_moving {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(250)
        });

        canvas_resp
    }
}
