//! The Applications page: the app's home screen, laid out
//! like the concept design. A toolbar (Limit, Block, Allow |
//! Rules, Statistics, Firewall | filter), four KPI cards, the
//! applications table and, under it, the selected app's open
//! connections. Every control writes rules through the same
//! paths as before (`RulesStore::set`, `queue_firewall`, the
//! quick-limit window), so the engine sees exactly what it
//! always did.

use super::*;

/// The table's optional columns: label and the widest value it
/// normally shows. They are equally wide, with the label and
/// every value on the column's centre line, so the columns are
/// evenly spaced; one that needs more than its share gets it
/// (`table_cols`). The gear at the end of the header hides or
/// shows them.
const COLS: [(&str, &str); 7] = [
    ("Download", "999.9 KB/s"),
    ("Upload", "999.9 KB/s"),
    ("Limit In", "500 KB/s"),
    ("Limit Out", "500 KB/s"),
    ("Today", "999.9 MB"),
    ("Conn.", "999"),
    ("Status", "Saved only"),
];
/// The Application column (always shown) is this many equal
/// columns wide, and gives way down to `APP_MIN` in a narrow
/// table.
const APP_W: f32 = 2.8;
const APP_MIN: f32 = 130.0;
/// Space between the last column and the gear column.
const END_PAD: f32 = 22.0;

const GEAR_W: f32 = 36.0;
/// The app panel's width (right side, under the toolbar).
const PANEL_W: f32 = 340.0;

/// Sizes for the page's content: smaller while the app panel
/// is open so every column still fits without overlapping.
struct Zoom {
    row_h: f32,
    fs: f32,
    path: f32,
    th: f32,
    pill: f32,
    pill_x: f32,
    ico: f32,
    gap: f32,
    kpi: f32,
}

impl Zoom {
    fn new(panel: bool) -> Self {
        if panel {
            Zoom { row_h: 44.0, fs: 12.0, path: 10.5, th: 11.5, pill: 11.0, pill_x: 7.0, ico: 24.0, gap: 8.0, kpi: 19.0 }
        } else {
            Zoom { row_h: 48.0, fs: 13.0, path: 11.0, th: 12.5, pill: 12.0, pill_x: 10.0, ico: 28.0, gap: 12.0, kpi: 22.0 }
        }
    }
}

/// What a row's status pill says.
#[derive(Clone, Copy, PartialEq)]
enum RowState {
    Active,
    Idle,
    /// A saved limit the engine is enforcing now.
    Limited,
    /// A saved limit the engine is not enforcing.
    Saved,
    Blocked,
}

impl RowState {
    fn label(self) -> &'static str {
        match self {
            RowState::Active => "Active",
            RowState::Idle => "Idle",
            RowState::Limited => "Limited",
            RowState::Saved => "Not applied",
            RowState::Blocked => "Blocked",
        }
    }
    /// (fill, text) in the concept's pill trios.
    fn colors(self) -> (Color32, Color32) {
        match self {
            RowState::Active => (pal().tile_green.0, ok_text()),
            RowState::Idle => (pal().bar_track, text2()),
            RowState::Limited | RowState::Saved => (warn_bg(), warn_text()),
            RowState::Blocked => (danger_bg(), danger_text()),
        }
    }
}

/// One measured app plus everything its row shows.
struct AppRow {
    app: AppTraffic,
    rule: Rule,
    state: RowState,
    today: Option<u64>,
}

/// A small tool button: a 26 px concept icon over a label.
fn tool_button(ui: &mut egui::Ui, icon: &str, tone_name: &str, label: &str, enabled: bool) -> egui::Response {
    let size = Vec2::new(68.0, 52.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(rect, 6.0, pal().tile);
    }
    let col = if enabled { tone(tone_name) } else { tone("muted").gamma_multiply(0.5) };
    let ir = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.min.y + 18.0), Vec2::splat(24.0));
    icons::paint(p, icon, ir, col, 2.0);
    p.text(
        egui::pos2(rect.center().x, rect.max.y - 9.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        if enabled { pal().text } else { pal().muted.gamma_multiply(0.6) },
    );
    resp
}

/// A letter tile for apps without an icon, coloured by name.
fn letter_tile(p: &egui::Painter, rect: egui::Rect, name: &str) {
    const TONES: [&str; 6] = ["blue", "teal", "purple", "orange", "green", "red"];
    let h = name.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    p.rect_filled(rect, 6.0, tone(TONES[(h % TONES.len() as u32) as usize]));
    let ini: String = name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
    p.text(rect.center(), egui::Align2::CENTER_CENTER, ini, egui::FontId::proportional(11.0), Color32::WHITE);
}

/// Text truncated to `max_w`, left-aligned at `pos` (vertical centre).
fn clipped(p: &egui::Painter, pos: egui::Pos2, text: String, max_w: f32, font: egui::FontId, col: Color32) -> egui::Rect {
    clipped_at(p, pos, text, max_w, font, col, egui::Align::Min)
}

/// `clipped`, with `pos.x` as the text's left edge (`Min`),
/// middle (`Center`) or right edge (`Max`).
fn clipped_at(p: &egui::Painter, pos: egui::Pos2, text: String, max_w: f32, font: egui::FontId, col: Color32, align: egui::Align) -> egui::Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(10.0));
    let g = p.ctx().fonts(|f| f.layout_job(job));
    let left = match align {
        egui::Align::Min => pos.x,
        egui::Align::Center => pos.x - g.size().x / 2.0,
        egui::Align::Max => pos.x - g.size().x,
    };
    let r = egui::Rect::from_min_size(egui::pos2(left, pos.y - g.size().y / 2.0), g.size());
    p.galley(r.min, g, col);
    r
}

impl FluxApp {
    /// Make sure a socket table read is under way or fresh
    /// (shared by Connections and the Applications detail
    /// pane). The read runs on a background thread.
    pub(super) fn refresh_connections(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::Ordering;
        if let Some(fresh) = self.conn_job.lock().ok().and_then(|mut j| j.take()) {
            self.conn_cache = Some((Instant::now(), fresh));
        }
        let stale = self
            .conn_cache
            .as_ref()
            .map(|(t, _)| t.elapsed() >= Duration::from_millis(1500))
            .unwrap_or(true);
        if stale && !self.conn_busy.swap(true, Ordering::AcqRel) {
            let job = self.conn_job.clone();
            let busy = self.conn_busy.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let rows = read_connections();
                if let Ok(mut j) = job.lock() {
                    *j = Some(rows);
                }
                busy.store(false, Ordering::Release);
                ctx.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_millis(1500));
    }

    /// The row the toolbar acts on (None for path-less rows,
    /// which cannot carry a rule).
    pub(super) fn selected_row_app(&self) -> Option<AppTraffic> {
        let key = self.selected_app.as_ref()?;
        self.snap.apps.iter().find(|a| &app_key(a) == key).cloned()
    }

    /// Write `rule` and, when its block flag flipped, apply
    /// the Windows Firewall change -- the one path every
    /// control on this page uses.
    pub(super) fn commit_rule(&mut self, rule: Rule, prev_blocked: bool) {
        let (exe, name, blocked) = (rule.exe_path.clone(), rule.name.clone(), rule.blocked);
        self.rules.set(rule);
        if blocked != prev_blocked {
            queue_firewall(&self.fw_result, &self.fw_states, &exe, &name, blocked);
        }
    }

    /// Toolbar / menu actions on the selected app.
    pub(super) fn act_limit_selected(&mut self) {
        if let Some(a) = self.selected_row_app().filter(|a| !a.exe_path.is_empty()) {
            let cur = self.rules.get_or_default(&a.exe_path, &a.name);
            self.quick_limit = Some(QuickLimit::from_rule(&cur));
        }
    }
    pub(super) fn act_block_selected(&mut self) {
        if let Some(a) = self.selected_row_app().filter(|a| !a.exe_path.is_empty()) {
            let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
            let prev = r.blocked;
            r.blocked = true;
            self.commit_rule(r, prev);
        }
    }
    /// Allow = lift the app's block and its limits.
    pub(super) fn act_allow_selected(&mut self) {
        if let Some(a) = self.selected_row_app().filter(|a| !a.exe_path.is_empty()) {
            let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
            let prev = r.blocked;
            r.blocked = false;
            r.limit_down_kbps = None;
            r.limit_up_kbps = None;
            self.commit_rule(r, prev);
        }
    }

    /// True when the background traffic-limiting engine is connected and active.
    pub(super) fn engine_is_connected(&self) -> bool {
        self.engine_view
            .lock()
            .map(|v| v.connected)
            .unwrap_or(false)
    }

    /// True when at least one speed limit (per-app or default cap) is configured.
    fn has_any_speed_limits(&self) -> bool {
        self.rules.default_cap(self.rules.active_profile()).is_active()
            || self.rules.all().iter().any(|r| r.has_limit())
    }

    /// The streamlined toolbar across the top of the Applications page (`Main.dc.html`).
    fn apps_toolbar(&mut self, ui: &mut egui::Ui) {
        let sel = self.selected_row_app().filter(|a| !a.exe_path.is_empty());
        let sel_rule = sel.as_ref().map(|a| self.rules.get_or_default(&a.exe_path, &a.name));
        let can = sel.is_some();
        let mut gap: Option<(f32, f32)> = None;
        let mut left_end_x = 0.0_f32;
        let bar = page_bar(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let who = sel.as_ref().map(|a| a.name.clone()).unwrap_or_default();
            let hint = |r: egui::Response, what: &str| {
                if can {
                    r.on_hover_text(format!("{what} {who}"))
                } else {
                    r.on_hover_text("Select an application in the table first")
                }
            };
            if hint(tool_button(ui, "limit", "orange", "Limit", can), "Set download / upload limits for").clicked() {
                self.act_limit_selected();
            }
            let blocked = sel_rule.as_ref().map(|r| r.blocked).unwrap_or(false);
            if hint(tool_button(ui, "block", "red", "Block", can && !blocked), "Block in Windows Firewall:").clicked() {
                self.act_block_selected();
            }
            let has_any = sel_rule.as_ref().map(|r| !r.is_empty()).unwrap_or(false);
            let allow_resp = hint(tool_button(ui, "allow", "green", "Allow", can && has_any), "Remove the block and limits of");
            if allow_resp.clicked() {
                self.act_allow_selected();
            }
            left_end_x = allow_resp.rect.max.x;

            // Contextual selection hint matching Main.dc.html
            let sel_hint = if !can {
                "Select an app to limit or block it".to_string()
            } else if !self.detail_open {
                who.clone()
            } else {
                String::new()
            };
            if !sel_hint.is_empty() {
                ui.add_space(6.0);
                let lbl = ui.label(RichText::new(sel_hint).size(12.5).color(pal().muted));
                left_end_x = lbl.rect.max.x;
            }

            let net = self.net_info.lock().ok().and_then(|g| g.clone());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                search_box(ui, &mut self.search, "Filter apps\u{2026}", 240.0);
                ui.add_space(8.0);
                let chip = net_chip(ui, net.as_ref());
                gap = Some((left_end_x + 18.0, chip.min.x - 14.0));
            });
        });
        // The idle decor in the empty gap between the toolbar hint and the network chip.
        if let Some((x0, x1)) = gap {
            if x1 - x0 > 120.0 {
                let r = egui::Rect::from_min_max(egui::pos2(x0, bar.min.y + 1.0), egui::pos2(x1, bar.max.y - 1.0));
                let spec = super::decor::Spec {
                    id: "bar",
                    rect: r,
                    cell: (r.height() / 2.0).floor(),
                    rows: Some(2),
                    skip_top: 0,
                    max: 4,
                    base: 10.0,
                    word_fs: 8.5,
                    fade: super::decor::Fade { top: 0.0, bottom: 0.0, left: 56.0, right: 56.0 },
                };
                let now = ui.ctx().input(|i| i.time);
                self.paint_decor(ui.painter(), &spec, now);
            }
        }
    }

    pub(super) fn applications_page(&mut self, ui: &mut egui::Ui) {
        // The toolbar stays full width; the app panel opens
        // under it on the right and the content shrinks.
        self.apps_toolbar(ui);
        let rows = self.app_rows();
        // Keep a selection like the concept does: the first
        // visible row until the user picks one.
        if self
            .selected_app
            .as_ref()
            .map(|k| !rows.iter().any(|r| &app_key(&r.app) == k))
            .unwrap_or(true)
        {
            self.selected_app = rows.first().map(|r| app_key(&r.app));
        }
        let panel = self.detail_open && self.selected_row_app().is_some();
        let area = ui.available_rect_before_wrap();
        let (main, side) = if panel {
            let split = area.max.x - PANEL_W;
            (
                egui::Rect::from_min_max(area.min, egui::pos2(split, area.max.y)),
                Some(egui::Rect::from_min_max(egui::pos2(split, area.min.y), area.max)),
            )
        } else {
            (area, None)
        };
        let z = Zoom::new(panel);
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(main));
        content_frame(&mut left, |ui| {
            self.apps_banner(ui);
            self.apps_kpis(ui, &z);
            ui.add_space(12.0);
            let table_h = ui.available_height().max(180.0);
            self.apps_table(ui, &rows, table_h, &z);
        });
        if let Some(side) = side {
            ui.painter().rect_filled(side, 0.0, pal().sidebar);
            ui.painter().vline(side.min.x, side.y_range(), Stroke::new(1.0_f32, pal().border));
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(side));
            self.apps_panel(&mut right);
        }
        ui.advance_cursor_after_rect(area);
    }

    /// The honest measurement note + NotRunning limits banner (`NotRunning.dc.html`).
    fn apps_banner(&mut self, ui: &mut egui::Ui) {
        self.service_update_banner(ui);

        // If speed limits are configured but the traffic engine isn't connected,
        // surface the prominent NotRunning banner with a "Try again" action.
        if self.has_any_speed_limits() && !self.engine_is_connected() {
            egui::Frame::none()
                .fill(warn_bg())
                .stroke(Stroke::new(1.0_f32, warn_line()))
                .rounding(8.0)
                .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.set_width(ui.available_width());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if super::pages::cbutton(ui, "Try again", false, false).clicked() {
                                self.engine_sent.clear();
                                self.engine_sync_at = Instant::now() - std::time::Duration::from_secs(2);
                            }
                            ui.add_space(12.0);
                            let left_w = ui.available_width().max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(left_w, 0.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                                    icons::paint(ui.painter(), "info", ir, warn_text(), 2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Limits are saved, but the traffic engine isn't running \u{2014} speed limits are not being applied right now.",
                                            )
                                            .color(warn_text())
                                            .size(12.5),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                        });
                    });
                });
            ui.add_space(10.0);
        }

        if self.snap.etw_active {
            return;
        }
        let (text, restart) = match self.snap.etw_error {
            Some(5) => ("Per-app speeds are off: install the FluxLimiter service in Options (one approval, then never again), or run as administrator.".to_string(), true),
            Some(code) => (format!("Per-app speeds are off: the measurement engine failed to start (Windows error {code})."), false),
            None => ("Per-app speeds are starting\u{2026}".to_string(), false),
        };
        egui::Frame::none()
            .fill(warn_bg())
            .stroke(Stroke::new(1.0_f32, warn_line()))
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                    icons::paint(ui.painter(), "info", ir, warn_text(), 2.0);
                    ui.label(RichText::new(text).color(warn_text()).size(12.5));
                    if restart && super::pages::cbutton(ui, "Restart as administrator", false, false).clicked() && fluxlimiter::shell_actions::relaunch_elevated() {
                        self.exit_now();
                    }
                });
            });
        ui.add_space(12.0);
    }

    /// After the app updates itself, the background service is
    /// still the old exe: offer to update it (one approval).
    fn service_update_banner(&mut self, ui: &mut egui::Ui) {
        let own = env!("CARGO_PKG_VERSION");
        let Some(v) = self.svc_version.clone().filter(|v| v != own) else {
            return;
        };
        if self.svc_banner_hidden {
            return;
        }
        egui::Frame::none()
            .fill(tone("blue").gamma_multiply(0.10))
            .stroke(Stroke::new(1.0_f32, tone("blue").gamma_multiply(0.35)))
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                    icons::paint(ui.painter(), "update", ir, tone("blue"), 1.8);
                    ui.label(
                        RichText::new(format!("The background service is version {v}; this window is {own}. Update the service so both match."))
                            .color(pal().text)
                            .size(12.5),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if super::pages::cbutton(ui, "Later", false, false).clicked() {
                            self.svc_banner_hidden = true;
                        }
                        if self.svc_busy {
                            ui.add(egui::Spinner::new().size(16.0));
                        } else if super::pages::cbutton(ui, "Update service", true, false).clicked() {
                            self.run_svc_job("--install-service");
                        }
                    });
                });
            });
        ui.add_space(12.0);
    }

    fn apps_kpis(&mut self, ui: &mut egui::Ui, z: &Zoom) {
        let kf = z.kpi;
        let (today_d, today_u) = self.stats.today();
        let month = self.cycle_month_total();
        let quota = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        let conns: u32 = self.snap.apps.iter().map(|a| a.connections).sum();
        let mut n_lim = 0;
        let mut n_blk = 0;
        for r in self.rules.all() {
            if r.blocked {
                n_blk += 1;
            } else if r.has_limit() {
                n_lim += 1;
            }
        }
        let history = self.history.clone();
        let bits = self.use_bits;
        let panel_open = self.detail_open;
        let (down, up) = (self.snap.down_bps, self.snap.up_bps);
        let peak_down = history.iter().map(|s| s.0 as f64).fold(down, f64::max);
        let peak_up = history.iter().map(|s| s.1 as f64).fold(up, f64::max);

        let frame = egui::Frame::none()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(0.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.columns(4, |cols| {
                    let cell_pad = |ui: &mut egui::Ui, add: Box<dyn FnOnce(&mut egui::Ui)>| {
                        egui::Frame::none()
                            .inner_margin(egui::Margin::symmetric(14.0, 2.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(78.0);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                add(ui);
                            });
                    };
                    cell_pad(
                        &mut cols[0],
                        Box::new(|ui| {
                            let show_peak = !panel_open && peak_down > 0.0 && ui.available_width() >= 190.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("\u{2193} Download").size(12.0).color(pal().muted));
                                if show_peak {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("Peak {}", format_speed(peak_down, bits)))
                                                    .size(11.0)
                                                    .color(muted2()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            });
                            ui.label(RichText::new(format_speed(down, bits)).size(kf).strong().color(down_col()));
                            spark(ui, &history, 0, down_col());
                        }),
                    );
                    cell_pad(
                        &mut cols[1],
                        Box::new(|ui| {
                            let show_peak = !panel_open && peak_up > 0.0 && ui.available_width() >= 190.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("\u{2191} Upload").size(12.0).color(pal().muted));
                                if show_peak {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("Peak {}", format_speed(peak_up, bits)))
                                                    .size(11.0)
                                                    .color(muted2()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            });
                            ui.label(RichText::new(format_speed(up, bits)).size(kf).strong().color(up_text()));
                            spark(ui, &history, 1, up_text());
                        }),
                    );
                    cell_pad(
                        &mut cols[2],
                        Box::new(|ui| {
                            ui.label(RichText::new("Used today").size(12.0).color(pal().muted));
                            ui.label(RichText::new(format_bytes(today_d + today_u)).size(kf).strong().color(pal().text));
                            let frac = if quota > 0 { (month as f64 / quota as f64).min(1.0) as f32 } else { 0.0 };
                            bar8(ui, frac, if frac >= 0.9 { tone("red") } else { tone("blue") });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("Month {} of {}", format_bytes(month), quota_label(self.monthly_limit_gb)))
                                        .size(11.5)
                                        .color(pal().muted),
                                )
                                .truncate(),
                            );
                        }),
                    );
                    cell_pad(
                        &mut cols[3],
                        Box::new(|ui| {
                            ui.label(RichText::new("Connections").size(12.0).color(pal().muted));
                            ui.label(RichText::new(conns.to_string()).size(kf).strong().color(tone("blue")));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{n_lim} limited \u{00b7} {n_blk} blocked"))
                                        .size(12.0)
                                        .color(pal().muted),
                                )
                                .truncate(),
                            );
                        }),
                    );
                });
            });
        // Crisp 1px vertical dividers between the 4 KPI cells.
        let r = frame.response.rect;
        let step = r.width() / 4.0;
        for i in 1..4 {
            let x = r.min.x + step * i as f32;
            ui.painter().vline(x, r.y_range().shrink(8.0), Stroke::new(1.0_f32, pal().border));
        }
    }

    /// Visible rows: search + sidebar filters, sorted.
    fn app_rows(&self) -> Vec<AppRow> {
        let q = self.search.to_lowercase();
        let today: std::collections::HashMap<String, u64> = self
            .stats
            .today_apps()
            .into_iter()
            .map(|(path, name, d, u)| (if path.is_empty() { name.to_lowercase() } else { path.to_lowercase() }, d + u))
            .collect();
        let enforced: std::collections::HashSet<String> = self
            .engine_view
            .lock()
            .map(|v| v.apps.keys().filter(|e| v.enforces(e)).cloned().collect())
            .unwrap_or_default();
        let mut rows: Vec<AppRow> = self
            .snap
            .apps
            .iter()
            .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q) || a.exe_path.to_lowercase().contains(&q))
            .filter(|a| self.app_passes_sidebar_filter(a))
            .map(|a| {
                let rule = self.rules.get_or_default(&app_key(a), &a.name);
                let active = a.connections > 0 || a.down_rate > 0.0 || a.up_rate > 0.0;
                let state = if rule.blocked {
                    RowState::Blocked
                } else if rule.has_limit() {
                    if enforced.contains(&rule.exe_path.to_lowercase()) {
                        RowState::Limited
                    } else {
                        RowState::Saved
                    }
                } else if active {
                    RowState::Active
                } else {
                    RowState::Idle
                };
                let tkey = if a.exe_path.is_empty() { a.name.to_lowercase() } else { a.exe_path.to_lowercase() };
                AppRow { app: a.clone(), rule, state, today: today.get(&tkey).copied() }
            })
            .collect();
        let asc = self.sort_asc;
        let dir = |o: std::cmp::Ordering| if asc { o } else { o.reverse() };
        match self.sort_col {
            Some(SortCol::Name) => rows.sort_by(|a, b| dir(a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))),
            Some(SortCol::Connections) => rows.sort_by(|a, b| dir(a.app.connections.cmp(&b.app.connections))),
            Some(SortCol::Down) => rows.sort_by(|a, b| dir(a.app.down_rate.total_cmp(&b.app.down_rate))),
            Some(SortCol::Up) => rows.sort_by(|a, b| dir(a.app.up_rate.total_cmp(&b.app.up_rate))),
            Some(SortCol::Today) => rows.sort_by(|a, b| {
                dir(a.today.unwrap_or(0).cmp(&b.today.unwrap_or(0)))
                    .then_with(|| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))
            }),
            None => rows.sort_by(|a, b| {
                (b.app.down_rate + b.app.up_rate)
                    .total_cmp(&(a.app.down_rate + a.app.up_rate))
                    .then_with(|| b.today.unwrap_or(0).cmp(&a.today.unwrap_or(0)))
                    .then_with(|| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))
            }),
        }
        rows
    }

    /// Indices into `COLS` the user has not hidden.
    fn visible_cols(&self) -> Vec<usize> {
        (0..COLS.len()).filter(|&i| !self.hidden_cols.iter().any(|h| h == COLS[i].0)).collect()
    }

    fn apps_table(&mut self, ui: &mut egui::Ui, rows: &[AppRow], height: f32, z: &Zoom) {
        let bits = self.use_bits;
        let etw = self.snap.etw_active;
        let vis = self.visible_cols();
        let mut changed: Option<(Rule, bool)> = None;
        let mut open_quick: Option<Rule> = None;
        let mut new_sort: Option<SortCol> = None;
        let mut flip_col: Option<&'static str> = None;
        let mut reset_cols = false;
        let mut picked = false;
        egui::Frame::none()
            .fill(table_col())
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height);
                let w = ui.available_width();
                // What each column needs: its label or its
                // widest value (plus the pill around it).
                let needs: Vec<f32> = ui.ctx().fonts(|f| {
                    let width = |t: &str, size: f32| f.layout_no_wrap(t.to_string(), egui::FontId::proportional(size), Color32::WHITE).size().x;
                    vis.iter()
                        .map(|&i| {
                            let value = match i {
                                2 | 3 | 6 => width(COLS[i].1, z.pill) + 2.0 * z.pill_x,
                                _ => width(COLS[i].1, z.fs),
                            };
                            value.max(width(COLS[i].0, z.th)) + 2.0
                        })
                        .collect()
                });
                // One column grid for the header and every row.
                let geo = |left: f32| -> (f32, Vec<(f32, f32)>) {
                    let x0 = left + 16.0;
                    let x1 = left + w - 6.0 - GEAR_W - END_PAD;
                    let avail = (x1 - x0 - z.gap * vis.len() as f32).max(10.0);
                    let app_w = (avail * APP_W / (APP_W + vis.len() as f32))
                        .min(avail - needs.iter().sum::<f32>())
                        .max(APP_MIN.min(avail / 2.0));
                    let mut x = x0 + app_w + z.gap;
                    let mut cols = Vec::with_capacity(vis.len());
                    for cw in fluxlimiter::table_cols::column_widths(&needs, avail - app_w) {
                        cols.push((x, cw));
                        x += cw + z.gap;
                    }
                    (app_w, cols)
                };
                let tot_down: f64 = rows.iter().map(|r| r.app.down_rate).sum();
                let tot_up: f64 = rows.iter().map(|r| r.app.up_rate).sum();
                let tot_today: u64 = rows.iter().filter_map(|r| r.today).sum();
                let tot_conns: u32 = rows.iter().map(|r| r.app.connections).sum();
                let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, 50.0), egui::Sense::hover());
                ui.painter().rect_filled(hdr, egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 }, th_col());
                ui.painter().hline(hdr.x_range(), hdr.max.y - 0.5, Stroke::new(1.0_f32, pal().border));
                let (app_w, cols) = geo(hdr.min.x);
                let mut heads: Vec<(&str, String, Color32, f32, f32, Option<SortCol>, egui::Align)> = vec![(
                    "Application",
                    format!("{} {}", rows.len(), if rows.len() == 1 { "app" } else { "apps" }),
                    pal().muted,
                    hdr.min.x + 16.0,
                    app_w,
                    Some(SortCol::Name),
                    egui::Align::Min,
                )];
                for (k, &i) in vis.iter().enumerate() {
                    let (sort, tot_s, tot_c) = match i {
                        0 => (Some(SortCol::Down), if etw { format_speed(tot_down, bits) } else { "\u{2014}".to_string() }, down_col()),
                        1 => (Some(SortCol::Up), if etw { format_speed(tot_up, bits) } else { "\u{2014}".to_string() }, up_text()),
                        4 => (Some(SortCol::Today), format_bytes(tot_today), pal().text),
                        5 => (Some(SortCol::Connections), tot_conns.to_string(), pal().text),
                        _ => (None, String::new(), pal().muted),
                    };
                    heads.push((COLS[i].0, tot_s, tot_c, cols[k].0, cols[k].1, sort, egui::Align::Center));
                }
                for (hi, (name, tot_s, tot_c, x, cw, sort, align)) in heads.into_iter().enumerate() {
                    let active = sort.is_some() && sort == self.sort_col;
                    let ax = if align == egui::Align::Center { x + cw / 2.0 } else { x };
                    let r = clipped_at(
                        ui.painter(),
                        egui::pos2(ax, hdr.min.y + 16.0),
                        name.to_string(),
                        cw,
                        egui::FontId::proportional(z.th),
                        if active { pal().text } else { text2() },
                        align,
                    );
                    if !tot_s.is_empty() {
                        clipped_at(
                            ui.painter(),
                            egui::pos2(ax, hdr.min.y + 35.0),
                            tot_s,
                            cw,
                            egui::FontId::proportional((z.th - 0.5).max(10.5)),
                            tot_c,
                            align,
                        );
                    }
                    // Sort arrow, drawn (the UI font has no triangle glyphs).
                    let r = if active {
                        let c = egui::pos2(r.max.x + 8.0, r.center().y);
                        let (a, b, t) = if self.sort_asc {
                            (egui::pos2(c.x - 4.0, c.y + 2.0), egui::pos2(c.x + 4.0, c.y + 2.0), egui::pos2(c.x, c.y - 3.0))
                        } else {
                            (egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x + 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 3.0))
                        };
                        ui.painter().add(egui::Shape::convex_polygon(vec![a, b, t], tone("blue"), Stroke::NONE));
                        r.union(egui::Rect::from_center_size(c, Vec2::splat(8.0)))
                    } else {
                        r
                    };
                    if let Some(sc) = sort {
                        let resp = ui.interact(r.expand(4.0), ui.id().with(("apps-sort", hi)), egui::Sense::click());
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            new_sort = Some(sc);
                        }
                    }
                }
                // The gear: its own column at the end of the header.
                let gcol = egui::Rect::from_min_max(egui::pos2(hdr.max.x - 6.0 - GEAR_W, hdr.min.y), egui::pos2(hdr.max.x - 6.0, hdr.max.y));
                ui.painter().vline(gcol.min.x, gcol.y_range(), Stroke::new(1.0_f32, pal().border));
                let gb = egui::Rect::from_center_size(egui::pos2(gcol.max.x - 14.0, gcol.center().y), Vec2::splat(28.0));
                let pop_id = ui.id().with("apps-cols-pop");
                let open = ui.memory(|m| m.is_popup_open(pop_id));
                let gresp = ui
                    .interact(gb, ui.id().with("apps-cols"), egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Choose columns");
                let (gfill, gline, gfg) = if open {
                    (pal().nav_sel, tone("blue").gamma_multiply(0.6), link_col())
                } else if gresp.hovered() {
                    (pal().tile, ctrlb(), pal().text)
                } else {
                    (pal().card_inner, ctrlb(), text2())
                };
                ui.painter().rect_filled(gb, 6.0, gfill);
                ui.painter().rect_stroke(gb, 6.0, Stroke::new(1.0_f32, gline));
                icons::paint(ui.painter(), "opts", gb.shrink(6.5), gfg, 1.5);
                if gresp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(pop_id));
                }
                egui::popup::popup_above_or_below_widget(
                    ui,
                    pop_id,
                    &gresp,
                    egui::AboveOrBelow::Below,
                    egui::PopupCloseBehavior::CloseOnClickOutside,
                    |ui| {
                        ui.set_min_width(220.0);
                        menu_item_style(ui);
                        ui.label(RichText::new("Columns").size(11.5).color(pal().muted));
                        ui.add_space(2.0);
                        col_row(ui, "Application", true, false, "Always");
                        for (name, _) in COLS {
                            let on = !self.hidden_cols.iter().any(|h| h == name);
                            if col_row(ui, name, on, true, "") {
                                flip_col = Some(name);
                            }
                        }
                        menu_divider(ui);
                        if super::pages::menu_row_k(ui, "", "Reset to default", "", false, !self.hidden_cols.is_empty()) {
                            reset_cols = true;
                        }
                    },
                );
                if rows.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(if self.snap.apps.is_empty() {
                            "No application has network activity yet."
                        } else {
                            "No apps match."
                        })
                        .color(pal().muted));
                    });
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("apps-table")
                    .auto_shrink([false, false])
                    .show_rows(ui, z.row_h, rows.len(), |ui, range| {
                        for row in &rows[range] {
                            let a = &row.app;
                            let key = app_key(a);
                            let has_path = !a.exe_path.is_empty();
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, z.row_h), egui::Sense::click());
                            let selected = self.selected_app.as_deref() == Some(key.as_str());
                            let p = ui.painter().clone();
                            if selected {
                                p.rect_filled(rect, 0.0, rowsel_col());
                            } else if resp.hovered() {
                                p.rect_filled(rect, 0.0, pal().nav_hov);
                            }
                            p.hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0_f32, pal().row_line));
                            let (app_w, cols) = geo(rect.min.x);
                            let x0 = rect.min.x + 16.0;
                            let cy = rect.center().y;
                            // Application: icon + name + path.
                            let tile = egui::Rect::from_min_size(egui::pos2(x0, cy - z.ico / 2.0), Vec2::splat(z.ico));
                            match self.app_icon(ui.ctx(), &a.exe_path) {
                                Some(t) if has_path => {
                                    p.image(
                                        t.id(),
                                        tile.shrink(2.0),
                                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                _ => letter_tile(&p, tile, &a.name),
                            }
                            let tx = x0 + z.ico + 10.0;
                            let name_w = app_w - z.ico - 10.0;
                            clipped(&p, egui::pos2(tx, cy - 8.0), a.name.clone(), name_w, egui::FontId::proportional(z.fs + 0.5), pal().text);
                            let sub = if has_path { super::private_path(&a.exe_path) } else { "Protected system process".to_string() };
                            clipped(&p, egui::pos2(tx, cy + 9.0), sub, name_w, egui::FontId::proportional(z.path), muted2());
                            let speed = |v: f64| if etw { format_speed(v, bits) } else { "\u{2014}".to_string() };
                            let paint_heat = |cx: f32, cw: f32, val: f64, total: f64, min_floor: f64, col: Color32| {
                                if total >= min_floor && val >= min_floor {
                                    let share = (val / total).clamp(0.0, 1.0);
                                    let strength = if share >= 0.55 {
                                        0.16
                                    } else if share >= 0.30 {
                                        0.12
                                    } else if share >= 0.12 {
                                        0.08
                                    } else if share >= 0.03 {
                                        0.05
                                    } else {
                                        0.0
                                    };
                                    if strength > 0.0 {
                                        let hr = egui::Rect::from_min_max(
                                            egui::pos2(cx + 3.0, rect.min.y + 7.0),
                                            egui::pos2(cx + cw - 3.0, rect.max.y - 7.0),
                                        );
                                        p.rect_filled(hr, 5.0, col.gamma_multiply(strength));
                                    }
                                }
                            };
                            const SPEED_HEAT_FLOOR: f64 = 10_240.0; // 10 KB/s
                            const TODAY_HEAT_FLOOR: f64 = 10.0 * 1024.0 * 1024.0; // 10 MB
                            for (k, &ci) in vis.iter().enumerate() {
                                let (cx, cw) = cols[k];
                                let font = egui::FontId::proportional(z.fs);
                                match ci {
                                    0 => {
                                        if etw {
                                            paint_heat(cx, cw, a.down_rate, tot_down, SPEED_HEAT_FLOOR, down_col());
                                        }
                                        clipped_at(&p, egui::pos2(cx + cw / 2.0, cy), speed(a.down_rate), cw, font, down_col(), egui::Align::Center);
                                    }
                                    1 => {
                                        if etw {
                                            paint_heat(cx, cw, a.up_rate, tot_up, SPEED_HEAT_FLOOR, up_text());
                                        }
                                        clipped_at(&p, egui::pos2(cx + cw / 2.0, cy), speed(a.up_rate), cw, font, up_text(), egui::Align::Center);
                                    }
                                    2 | 3 => {
                                        let is_down = ci == 2;
                                        let v = if is_down { row.rule.limit_down_kbps } else { row.rule.limit_up_kbps };
                                        let on = v.is_some();
                                        let text = if !has_path { "\u{2014}".to_string() } else if on { limit_label(v) } else { "Off".to_string() };
                                        let pf = egui::FontId::proportional(z.pill);
                                        if !has_path {
                                            p.text(egui::pos2(cx + cw / 2.0, cy), egui::Align2::CENTER_CENTER, &text, font, pal().muted);
                                            continue;
                                        }
                                        let tw = ui.ctx().fonts(|f| f.layout_no_wrap(text.clone(), pf.clone(), Color32::WHITE).size().x);
                                        let pw = (tw + 2.0 * z.pill_x).min(cw);
                                        let pill = egui::Rect::from_min_size(egui::pos2(cx + (cw - pw) / 2.0, cy - 11.0), Vec2::new(pw, 22.0));
                                        let presp = ui.interact(pill, ui.id().with(("lim", &key, is_down)), egui::Sense::click());
                                        let (fill, line, fg) = if on {
                                            (warn_bg(), warn_line(), warn_text())
                                        } else if presp.hovered() {
                                            (pal().tile, ctrlb(), pal().text)
                                        } else {
                                            (Color32::TRANSPARENT, ctrlb(), pal().muted)
                                        };
                                        p.rect_filled(pill, 11.0, fill);
                                        p.rect_stroke(pill, 11.0, Stroke::new(1.0_f32, line));
                                        clipped(&p, egui::pos2(pill.min.x + z.pill_x.min((pw - tw).max(0.0) / 2.0 + 0.1), cy), text.clone(), pw - 4.0, pf, fg);
                                        let popup_id = ui.id().with(("lim-pop", &key, is_down));
                                        if presp.clone().on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                            ui.memory_mut(|m| m.toggle_popup(popup_id));
                                        }
                                        egui::popup_below_widget(ui, popup_id, &presp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                                            ui.set_min_width(180.0);
                                            menu_item_style(ui);
                                            ui.label(RichText::new(if is_down { "Download limit" } else { "Upload limit" }).size(11.5).color(pal().muted));
                                            let cur = limit_label(v);
                                            for preset in LIMIT_PRESETS_KBPS {
                                                let label = if preset == "Unlimited" { "Off" } else { preset };
                                                let mark = if cur == preset { "\u{2713}" } else { "" };
                                                if super::pages::menu_row_k(ui, mark, label, "", false, true) {
                                                    let mut r = row.rule.clone();
                                                    r.exe_path = a.exe_path.clone();
                                                    r.name = a.name.clone();
                                                    let nv = parse_limit_kbps(preset);
                                                    if is_down {
                                                        r.limit_down_kbps = nv;
                                                    } else {
                                                        r.limit_up_kbps = nv;
                                                    }
                                                    let prev = r.blocked;
                                                    changed = Some((r, prev));
                                                }
                                            }
                                            menu_divider(ui);
                                            if super::pages::menu_row_k(ui, "", "Custom\u{2026}", "", false, true) {
                                                open_quick = Some(row.rule.clone());
                                            }
                                        });
                                    }
                                    4 => {
                                        if let Some(t) = row.today {
                                            paint_heat(cx, cw, t as f64, tot_today as f64, TODAY_HEAT_FLOOR, tone("blue"));
                                        }
                                        let today = row.today.map(format_bytes).unwrap_or_else(|| "\u{2014}".to_string());
                                        clipped_at(&p, egui::pos2(cx + cw / 2.0, cy), today, cw, font, text2(), egui::Align::Center);
                                    }
                                    5 => {
                                        clipped_at(&p, egui::pos2(cx + cw / 2.0, cy), a.connections.to_string(), cw, font, text2(), egui::Align::Center);
                                    }
                                    _ => {
                                        let (fill, fg) = row.state.colors();
                                        let pf = egui::FontId::proportional(z.pill - 0.5);
                                        let label = row.state.label();
                                        let tw = ui.ctx().fonts(|f| f.layout_no_wrap(label.to_string(), pf.clone(), fg).size().x);
                                        let pw = (tw + 2.0 * (z.pill_x - 1.0)).min(cw);
                                        let pill = egui::Rect::from_min_size(egui::pos2(cx + (cw - pw) / 2.0, cy - 10.0), Vec2::new(pw, 20.0));
                                        p.rect_filled(pill, 10.0, fill);
                                        clipped(&p, egui::pos2(pill.min.x + ((pw - tw) / 2.0).max(2.0), cy), label.to_string(), pw - 4.0, pf, fg);
                                        if row.state == RowState::Saved {
                                            ui.interact(pill, ui.id().with(("saved", &key)), egui::Sense::hover()).on_hover_text(
                                                "The limit is saved but not enforced: install the FluxLimiter service (Options), or run FluxLimiter as administrator.",
                                            );
                                        }
                                    }
                                }
                            }
                            // Select (opens the app panel) / context menu.
                            if resp.clicked() {
                                self.selected_app = Some(key.clone());
                                picked = true;
                            }
                            if resp.secondary_clicked() {
                                self.selected_app = Some(key.clone());
                            }
                            app_context_menu(&resp, a, &mut self.rules, &self.fw_result, &self.fw_states, &mut self.quick_limit);
                        }
                    });
            });
        if let Some(sc) = new_sort {
            // Names start A to Z; numbers start with the largest
            // (most used today, fastest now). The second click
            // flips, the third goes back to the default order.
            let first_asc = sc == SortCol::Name;
            if self.sort_col == Some(sc) {
                if self.sort_asc == first_asc {
                    self.sort_asc = !first_asc;
                } else {
                    self.sort_col = None;
                }
            } else {
                self.sort_col = Some(sc);
                self.sort_asc = first_asc;
            }
        }
        if let Some(name) = flip_col {
            if let Some(i) = self.hidden_cols.iter().position(|h| h == name) {
                self.hidden_cols.remove(i);
            } else {
                self.hidden_cols.push(name.to_string());
            }
            self.persist_settings();
        }
        if reset_cols {
            self.hidden_cols.clear();
            self.persist_settings();
        }
        if picked && !self.detail_open {
            self.detail_open = true;
            self.persist_settings();
        }
        if let Some((r, prev)) = changed {
            self.commit_rule(r, prev);
        }
        if let Some(r) = open_quick {
            self.quick_limit = Some(QuickLimit::from_rule(&r));
        }
    }

    /// The selected app's usage today, over the last 7 days and
    /// this month, from the daily store (cached for 2 s).
    fn app_usage(&mut self, a: &AppTraffic) -> [u64; 3] {
        let key = app_key(a);
        if let Some((k, at, v)) = &self.detail_usage {
            if *k == key && at.elapsed() < Duration::from_secs(2) {
                return *v;
            }
        }
        let want = if a.exe_path.is_empty() { a.name.to_lowercase() } else { a.exe_path.to_lowercase() };
        let pick = |list: Vec<(String, String, u64, u64)>| -> u64 {
            list.into_iter()
                .filter(|(path, name, _, _)| {
                    let k = if path.is_empty() { name.to_lowercase() } else { path.to_lowercase() };
                    k == want
                })
                .map(|(_, _, d, u)| d + u)
                .sum()
        };
        let v = [pick(self.stats.today_apps()), pick(self.stats.apps_last_days(7)), pick(self.stats.apps_current_month())];
        self.detail_usage = Some((key, Instant::now(), v));
        v
    }

    /// The app panel on the right: the selected app's header,
    /// quick actions and its Usage, Rules, Details and Tools
    /// sections. Closing it gives the table its full width.
    fn apps_panel(&mut self, ui: &mut egui::Ui) {
        let Some(a) = self.selected_row_app() else { return };
        let key = app_key(&a);
        let has_path = !a.exe_path.is_empty();
        let rule = self.rules.get_or_default(&key, &a.name);
        let enforced = self
            .engine_view
            .lock()
            .map(|v| v.enforces(&a.exe_path.to_lowercase()))
            .unwrap_or(false);
        let active = a.connections > 0 || a.down_rate > 0.0 || a.up_rate > 0.0;
        let st = if rule.blocked {
            RowState::Blocked
        } else if rule.has_limit() {
            if enforced { RowState::Limited } else { RowState::Saved }
        } else if active {
            RowState::Active
        } else {
            RowState::Idle
        };
        let usage = self.app_usage(&a);
        let tex = if has_path { self.app_icon(ui.ctx(), &a.exe_path) } else { None };
        let bits = self.use_bits;
        let etw = self.snap.etw_active;
        // Sync inline speed limit inputs when the selected app changes.
        if self.panel_lim_key != key {
            self.panel_lim_key = key.clone();
            self.panel_lim_down = rule.limit_down_kbps.map(|v| v.to_string()).unwrap_or_default();
            self.panel_lim_up = rule.limit_up_kbps.map(|v| v.to_string()).unwrap_or_default();
        }
        let mut lim_down_str = self.panel_lim_down.clone();
        let mut lim_up_str = self.panel_lim_up.clone();
        let mut apply_inline: Option<(Option<u32>, Option<u32>)> = None;
        let mut clear_inline = false;
        let mut close = false;
        let mut act: Option<&'static str> = None;
        let section_line = |ui: &mut egui::Ui| {
            let r = ui.available_rect_before_wrap();
            ui.painter().hline(egui::Rangef::new(r.min.x - 16.0, r.max.x + 16.0), r.min.y, Stroke::new(1.0_f32, pal().border));
        };
        egui::ScrollArea::vertical()
            .id_salt("app-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::none().inner_margin(egui::Margin { left: 16.0, right: 16.0, top: 16.0, bottom: 12.0 }).show(ui, |ui| {
                    ui.set_width(PANEL_W - 32.0);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    // Header: icon, name and kind, close.
                    ui.horizontal(|ui| {
                        let (tile, _) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                        match &tex {
                            Some(t) => {
                                ui.painter().image(t.id(), tile.shrink(2.0), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            None => letter_tile(ui.painter(), tile, &a.name),
                        }
                        ui.add_space(4.0);
                        let (tr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width() - 34.0, 36.0), egui::Sense::hover());
                        clipped(ui.painter(), egui::pos2(tr.min.x, tr.min.y + 9.0), a.name.clone(), tr.width(), egui::FontId::proportional(15.0), pal().text);
                        let kind = format!("{} application", app_category(&a));
                        clipped(ui.painter(), egui::pos2(tr.min.x, tr.min.y + 27.0), kind, tr.width(), egui::FontId::proportional(12.0), pal().muted);
                        let cresp = super::pages::glass_close(ui).on_hover_text("Close panel");
                        if cresp.clicked() {
                            close = true;
                        }
                    });
                    let path = if has_path { super::private_path(&a.exe_path) } else { "Protected system process".to_string() };
                    ui.add(egui::Label::new(RichText::new(path).size(11.0).color(muted2())).wrap());
                    if has_path {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if ui
                                .add(egui::Label::new(RichText::new("Copy path").size(11.5).color(link_col())).sense(egui::Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                ui.ctx().copy_text(a.exe_path.clone());
                            }
                            if ui
                                .add(egui::Label::new(RichText::new("Open folder").size(11.5).color(link_col())).sense(egui::Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                act = Some("folder");
                            }
                        });
                    }
                    // Status and live speeds.
                    ui.horizontal(|ui| {
                        let (fill, fg) = st.colors();
                        super::pages::pill(ui, st.label(), fill, fg);
                        ui.add_space(6.0);
                        if etw {
                            ui.label(RichText::new("Down").size(12.0).color(pal().muted));
                            ui.label(RichText::new(format_speed(a.down_rate, bits)).size(12.0).strong().color(down_col()));
                            ui.add_space(6.0);
                            ui.label(RichText::new("Up").size(12.0).color(pal().muted));
                            ui.label(RichText::new(format_speed(a.up_rate, bits)).size(12.0).strong().color(up_text()));
                        }
                    });
                    // Limit / Block, side by side.
                    if has_path {
                        ui.columns(2, |c| {
                            if panel_button(&mut c[0], "limit", "Limit", up_text(), false).clicked() {
                                act = Some("limit");
                            }
                            let (label, danger) = if rule.blocked { ("Unblock", false) } else { ("Block", true) };
                            if panel_button(&mut c[1], if rule.blocked { "allow" } else { "block" }, label, if danger { danger_text() } else { ok_text() }, danger).clicked() {
                                act = Some("block");
                            }
                        });
                    }
                    ui.add_space(4.0);
                });
                // Usage.
                panel_section(ui, "app-sec-usage", "Usage", &section_line, |ui| {
                    ui.columns(3, |c| {
                        for (i, (label, v)) in [("Today", usage[0]), ("7 days", usage[1]), ("This month", usage[2])].into_iter().enumerate() {
                            c[i].spacing_mut().item_spacing.y = 2.0;
                            c[i].label(RichText::new(label).size(11.0).color(pal().muted));
                            c[i].label(RichText::new(format_bytes(v)).size(13.0).strong().color(pal().text));
                        }
                    });
                });
                // Inline Speed limits with live validation (Main.dc.html / NotRunning.dc.html).
                if has_path {
                    panel_section(ui, "app-sec-rules", "Speed limits", &section_line, |ui| {
                        let parse_field = |s: &str| -> Result<Option<u32>, ()> {
                            let t = s.trim();
                            if t.is_empty() {
                                return Ok(None);
                            }
                            match t.parse::<u32>() {
                                Ok(v) if v > 0 => Ok(Some(v)),
                                _ => Err(()),
                            }
                        };
                        let d_res = parse_field(&lim_down_str);
                        let u_res = parse_field(&lim_up_str);
                        let d_bad = d_res.is_err();
                        let u_bad = u_res.is_err();
                        ui.columns(2, |c| {
                            c[0].spacing_mut().item_spacing.y = 4.0;
                            c[0].label(RichText::new("Download (KB/s)").size(11.5).color(pal().muted));
                            egui::Frame::none()
                                .fill(pal().card_inner)
                                .stroke(Stroke::new(1.0_f32, if d_bad { danger_text() } else { ctrlb() }))
                                .rounding(6.0)
                                .inner_margin(egui::Margin::symmetric(8.0, 5.0))
                                .show(&mut c[0], |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut lim_down_str)
                                            .hint_text("Unlimited")
                                            .frame(false)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                            c[1].spacing_mut().item_spacing.y = 4.0;
                            c[1].label(RichText::new("Upload (KB/s)").size(11.5).color(pal().muted));
                            egui::Frame::none()
                                .fill(pal().card_inner)
                                .stroke(Stroke::new(1.0_f32, if u_bad { danger_text() } else { ctrlb() }))
                                .rounding(6.0)
                                .inner_margin(egui::Margin::symmetric(8.0, 5.0))
                                .show(&mut c[1], |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut lim_up_str)
                                            .hint_text("Unlimited")
                                            .frame(false)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                        });
                        if d_bad || u_bad {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Enter a whole number above 0, or leave blank for unlimited.")
                                    .size(11.5)
                                    .color(danger_text()),
                            );
                        }
                        ui.add_space(8.0);
                        let same = matches!((d_res, u_res), (Ok(dv), Ok(uv)) if dv == rule.limit_down_kbps && uv == rule.limit_up_kbps);
                        let can_apply = !d_bad && !u_bad && !same;
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(can_apply, egui::Button::new(RichText::new("Apply").size(12.5).strong().color(Color32::WHITE)).fill(MID_BLUE).rounding(6.0).min_size(Vec2::new(72.0, 30.0)))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                if let (Ok(dv), Ok(uv)) = (d_res, u_res) {
                                    apply_inline = Some((dv, uv));
                                }
                            }
                            if rule.has_limit()
                                && ui
                                    .add(
                                        egui::Button::new(RichText::new("Remove limits").size(12.5).color(pal().text))
                                            .fill(pal().tile)
                                            .stroke(Stroke::new(1.0_f32, ctrlb()))
                                            .rounding(6.0)
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                clear_inline = true;
                            }
                        });
                    });
                }
                // Details.
                panel_section(ui, "app-sec-details", "Details", &section_line, |ui| {
                    egui::Grid::new("app-details-grid").num_columns(2).spacing(Vec2::new(10.0, 6.0)).min_col_width(70.0).show(ui, |ui| {
                        let fact = |ui: &mut egui::Ui, k: &str, v: String, col: Color32| {
                            ui.label(RichText::new(k).size(12.0).color(pal().muted));
                            ui.add(egui::Label::new(RichText::new(v).size(12.0).color(col)).wrap());
                            ui.end_row();
                        };
                        fact(ui, "File", a.exe_path.rsplit('\\').next().filter(|s| !s.is_empty()).unwrap_or(&a.name).to_string(), pal().text);
                        fact(ui, "Type", app_category(&a).to_string(), pal().text);
                        fact(ui, "Connections", a.connections.to_string(), pal().text);
                        fact(ui, "Today", format_bytes(usage[0]), pal().text);
                    });
                });
                // Tools.
                panel_section(ui, "app-sec-tools", "Tools", &section_line, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(14.0, 6.0);
                        let link = |ui: &mut egui::Ui, t: &str| {
                            ui.add(egui::Label::new(RichText::new(t).size(12.0).color(link_col())).extend().sense(egui::Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                        };
                        if has_path && link(ui, "Open file location") {
                            act = Some("folder");
                        }
                        if link(ui, "Show connections") {
                            act = Some("conns");
                        }
                        if link(ui, "Usage history") {
                            act = Some("stats");
                        }
                        if has_path && link(ui, "Properties") {
                            act = Some("props");
                        }
                    });
                });
            });
        self.panel_lim_down = lim_down_str;
        self.panel_lim_up = lim_up_str;
        if clear_inline && has_path {
            let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
            let prev = r.blocked;
            r.limit_down_kbps = None;
            r.limit_up_kbps = None;
            self.commit_rule(r, prev);
            self.panel_lim_down.clear();
            self.panel_lim_up.clear();
        } else if let Some((dv, uv)) = apply_inline {
            if has_path {
                let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
                let prev = r.blocked;
                r.limit_down_kbps = dv;
                r.limit_up_kbps = uv;
                self.commit_rule(r, prev);
            }
        }
        if close {
            self.detail_open = false;
            self.persist_settings();
        }
        let now = ui.ctx().input(|i| i.time);
        match act {
            Some("limit") => self.act_limit_selected(),
            Some("block") if has_path => {
                let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
                let prev = r.blocked;
                r.blocked = !prev;
                self.commit_rule(r, prev);
            }
            Some("folder") => {
                fluxlimiter::shell_actions::open_file_location(&a.exe_path);
            }
            Some("props") => {
                fluxlimiter::shell_actions::file_properties(&a.exe_path);
            }
            Some("conns") => {
                self.conn_search = a.name.clone();
                self.navigate(NavTarget::Page(Page::Connections), now);
            }
            Some("stats") => self.navigate(NavTarget::Page(Page::Statistics), now),
            _ => {}
        }
    }
}

/// A column-chooser row in the app's menu style: a check box
/// in the marker column, the label, an optional note at the
/// right. Returns true when clicked.
fn col_row(ui: &mut egui::Ui, text: &str, on: bool, enabled: bool, key: &str) -> bool {
    let w = ui.available_width().max(220.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(rect, 5.0, pal().nav_sel);
    }
    let bx = egui::Rect::from_center_size(egui::pos2(rect.min.x + 15.0, rect.center().y), Vec2::splat(14.0));
    let blue = tone("blue");
    if on {
        let fill = if enabled { blue } else { blue.gamma_multiply(0.45) };
        p.rect_filled(bx, 4.0, fill);
        icons::paint(p, "check", bx.shrink(2.0), Color32::WHITE, 3.0);
    } else {
        p.rect_stroke(bx, 4.0, Stroke::new(1.2_f32, ctrlb()));
    }
    let fg = if enabled { pal().text } else { pal().muted };
    p.text(egui::pos2(rect.min.x + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(13.0), fg);
    if !key.is_empty() {
        p.text(egui::pos2(rect.max.x - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, key, egui::FontId::proportional(11.0), muted2());
    }
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A 34 px action button in the app panel: icon + label.
fn panel_button(ui: &mut egui::Ui, icon: &str, label: &str, icol: Color32, danger: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let (fill, line, fg) = if danger {
        (danger_bg(), danger_line(), danger_text())
    } else {
        (if resp.hovered() { pal().tile } else { pal().card_inner }, ctrlb(), pal().text)
    };
    let p = ui.painter();
    p.rect_filled(r, 8.0, if danger && resp.hovered() { fill.gamma_multiply(1.3) } else { fill });
    p.rect_stroke(r, 8.0, Stroke::new(1.0_f32, line));
    let font = egui::FontId::proportional(13.0);
    let tw = ui.ctx().fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), fg).size().x);
    let x = r.center().x - (tw + 20.0) / 2.0;
    icons::paint(p, icon, egui::Rect::from_min_size(egui::pos2(x, r.center().y - 7.0), Vec2::splat(14.0)), icol, 1.8);
    p.text(egui::pos2(x + 20.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
    resp
}

/// One collapsible section of the app panel: a chevron title,
/// its body, a line under it. Open/closed is kept per section.
fn panel_section(ui: &mut egui::Ui, id: &str, title: &str, line: &dyn Fn(&mut egui::Ui), body: impl FnOnce(&mut egui::Ui)) {
    let id = egui::Id::new(id);
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
    line(ui);
    egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(PANEL_W - 32.0);
        let (hr, hresp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), egui::Sense::click());
        let hresp = hresp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let c = egui::pos2(hr.min.x + 6.0, hr.center().y);
        let pts = if open {
            vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 4.0, c.y - 2.0)]
        } else {
            vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x + 2.0, c.y), egui::pos2(c.x - 2.0, c.y + 4.0)]
        };
        ui.painter().add(egui::Shape::line(pts, Stroke::new(1.6_f32, pal().muted)));
        ui.painter().text(egui::pos2(hr.min.x + 18.0, hr.center().y), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(12.5), text2());
        if hresp.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_persisted(id, open));
        }
        if open {
            ui.add_space(8.0);
            body(ui);
        }
    });
}


/// A 24 px smooth area sparkline of the last samples (gradient fill + 1.8 px line).
fn spark(ui: &mut egui::Ui, history: &[(f32, f32)], idx: usize, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), egui::Sense::hover());
    if history.len() < 2 {
        return;
    }
    let peak = history.iter().map(|s| if idx == 0 { s.0 } else { s.1 }).fold(1.0_f32, f32::max);
    let n = history.len();
    let step = rect.width() / (n - 1) as f32;
    let top_col = color.gamma_multiply(0.24);
    let bot_col = Color32::TRANSPARENT;
    let base_y = rect.max.y;
    let mut pts = Vec::with_capacity(n);
    let mut mesh = egui::Mesh::default();
    for (i, s) in history.iter().enumerate() {
        let v = if idx == 0 { s.0 } else { s.1 };
        let x = rect.min.x + step * i as f32;
        let y = base_y - 2.0 - (v / peak).clamp(0.0, 1.0) * (rect.height() - 4.0);
        pts.push(egui::pos2(x, y));
        mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(x, y),
            uv: egui::epaint::WHITE_UV,
            color: top_col,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(x, base_y),
            uv: egui::epaint::WHITE_UV,
            color: bot_col,
        });
        if i > 0 {
            let prev = ((i - 1) * 2) as u32;
            let curr = (i * 2) as u32;
            mesh.add_triangle(prev, prev + 1, curr);
            mesh.add_triangle(curr, prev + 1, curr + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.8_f32, color)));
}

/// The concept's 6 px progress bar.
fn bar8(ui: &mut egui::Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, pal().bar_track);
    if frac > 0.0 {
        let fill = egui::Rect::from_min_size(rect.min, Vec2::new((rect.width() * frac).max(6.0), 6.0));
        ui.painter().rect_filled(fill, 3.0, color);
    }
}

/// The concept's search field: icon + borderless input in a
/// 36 px control.
pub(super) fn search_box(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) {
    egui::Frame::none()
        .fill(pal().card_inner)
        .stroke(Stroke::new(1.0_f32, ctrlb()))
        .rounding(6.0)
        .inner_margin(egui::Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                icons::paint(ui.painter(), "search", ir, pal().muted, 2.0);
                ui.add(egui::TextEdit::singleline(text).hint_text(hint).frame(false).desired_width(f32::INFINITY));
            });
        });
}

/// What a remote endpoint reads as: the host name when its
/// reverse DNS is known (with the address after it), a tag
/// for local addresses ("This PC", "Local network"), or the
/// bare address while the name is being looked up.
pub(super) fn remote_text(e: Option<&(std::net::IpAddr, u16)>) -> (String, String) {
    let Some(e) = e.filter(|e| !(e.0.is_unspecified() && e.1 == 0)) else {
        return ("\u{2014}".to_string(), String::new());
    };
    let addr = if e.1 == 0 { e.0.to_string() } else { endpoint(e) };
    let scope = fluxlimiter::rdns::scope(e.0);
    if !scope.is_empty() {
        return (addr, scope.to_string());
    }
    match fluxlimiter::rdns::host_name(e.0) {
        Some(host) => (host, addr),
        None => (addr, String::new()),
    }
}

/// Paint a remote endpoint (see `remote_text`): the main text,
/// then the address or tag in a muted tone, within `max_w`.
pub(super) fn remote_cell(p: &egui::Painter, pos: egui::Pos2, e: Option<&(std::net::IpAddr, u16)>, max_w: f32) {
    let (main, sub) = remote_text(e);
    let r = clipped(p, pos, main, max_w, egui::FontId::proportional(12.5), pal().text);
    let left = max_w - r.width() - 10.0;
    if !sub.is_empty() && left > 30.0 {
        clipped(p, egui::pos2(r.max.x + 10.0, pos.y), sub, left, egui::FontId::proportional(11.5), muted2());
    }
}

/// The connected network beside the search box: a Wi-Fi
/// icon, the network's name and a state dot, at the search
/// box's height.
fn net_chip(ui: &mut egui::Ui, net: Option<&(String, bool)>) -> egui::Rect {
    let (name, up) = match net {
        Some((n, up)) => (n.clone(), *up),
        None => ("Checking network\u{2026}".to_string(), false),
    };
    let font = egui::FontId::proportional(13.0);
    let tw = ui.ctx().fonts(|f| f.layout_no_wrap(name.clone(), font.clone(), Color32::WHITE).size().x);
    let w = (tw + 56.0).clamp(140.0, 240.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 6.0, pal().card_inner);
    p.rect_stroke(r, 6.0, Stroke::new(1.0_f32, ctrlb()));
    let icol = if up { tone("blue") } else { pal().muted };
    icons::paint(p, "wifi", egui::Rect::from_center_size(egui::pos2(r.min.x + 18.0, r.center().y), Vec2::splat(16.0)), icol, 2.0);
    clipped(p, egui::pos2(r.min.x + 34.0, r.center().y), name.clone(), w - 58.0, font, if up { pal().text } else { pal().muted });
    p.circle_filled(egui::pos2(r.max.x - 13.0, r.center().y), 3.5, if up { ok_text() } else { warn_text() });
    resp.on_hover_text(if up { format!("Connected to {name}") } else if net.is_some() { name } else { "Reading the network name\u{2026}".to_string() });
    r
}

/// The full-width bar at the top of a page (the concept's
/// .toolbar / .head): bar tone, bottom line, 8x12 padding.
pub(super) fn page_bar(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Rect {
    let r = egui::Frame::none()
        .fill(bar_col())
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                add(ui);
            });
        });
    let rect = r.response.rect;
    ui.painter().hline(rect.x_range(), rect.max.y, Stroke::new(1.0_f32, pal().border));
    rect
}

/// Page content area under the bar (the concept's .main
/// padding: 14 px top, 16 px sides).
pub(super) fn content_frame(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .inner_margin(egui::Margin { left: 16.0, right: 16.0, top: 14.0, bottom: 14.0 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}
