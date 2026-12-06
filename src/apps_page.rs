//! The Applications page: the app's home screen, laid out
//! like the concept design. A toolbar (Limit, Block, Allow |
//! Rules, Statistics, Firewall | filter), four KPI cards, the
//! applications table and, under it, the selected app's open
//! connections. Every control writes rules through the same
//! paths as before (`RulesStore::set`, `queue_firewall`, the
//! quick-limit window), so the engine sees exactly what it
//! always did.

use super::*;

/// Table column layout: fractions of the table's width.
const COLS: [(&str, f32); 8] = [
    ("Application", 0.0),
    ("Download", 0.30),
    ("Upload", 0.39),
    ("Limit In", 0.48),
    ("Limit Out", 0.59),
    ("Today", 0.70),
    ("Conn.", 0.80),
    ("Status", 0.87),
];
const ROW_H: f32 = 46.0;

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
            RowState::Saved => "Saved only",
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
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(10.0));
    let g = p.ctx().fonts(|f| f.layout_job(job));
    let r = egui::Rect::from_min_size(egui::pos2(pos.x, pos.y - g.size().y / 2.0), g.size());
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

    /// The concept toolbar across the top of the page.
    fn apps_toolbar(&mut self, ui: &mut egui::Ui) {
        let sel = self.selected_row_app().filter(|a| !a.exe_path.is_empty());
        let sel_rule = sel.as_ref().map(|a| self.rules.get_or_default(&a.exe_path, &a.name));
        let can = sel.is_some();
        page_bar(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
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
            if hint(tool_button(ui, "allow", "green", "Allow", can && has_any), "Remove the block and limits of").clicked() {
                self.act_allow_selected();
            }
            vsep(ui);
            let now = ui.ctx().input(|i| i.time);
            if tool_button(ui, "rules", "purple", "Rules", true).clicked() {
                self.navigate(NavTarget::Page(Page::Rules), now);
            }
            if tool_button(ui, "stats", "yellow", "Statistics", true).clicked() {
                self.navigate(NavTarget::Page(Page::Statistics), now);
            }
            if tool_button(ui, "fw", "green", "Firewall", true).clicked() {
                self.navigate(NavTarget::Page(Page::Firewall), now);
            }
            let net = self.net_info.lock().ok().and_then(|g| g.clone());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                search_box(ui, &mut self.search, "Filter apps\u{2026}", 240.0);
                ui.add_space(8.0);
                net_chip(ui, net.as_ref());
            });
        });
    }

    pub(super) fn applications_page(&mut self, ui: &mut egui::Ui) {
        self.apps_toolbar(ui);
        content_frame(ui, |ui| {
            self.apps_banner(ui);
            self.apps_kpis(ui);
            ui.add_space(12.0);
            let rows = self.app_rows();
            // Keep a selection like the concept does: the
            // first visible row until the user picks one.
            if self
                .selected_app
                .as_ref()
                .map(|k| !rows.iter().any(|r| &app_key(&r.app) == k))
                .unwrap_or(true)
            {
                self.selected_app = rows.first().map(|r| app_key(&r.app));
            }
            let detail_h = if self.detail_open { 262.0 } else { 56.0 };
            let table_h = (ui.available_height() - detail_h - 12.0).max(180.0);
            self.apps_table(ui, &rows, table_h);
            ui.add_space(12.0);
            self.apps_detail(ui);
        });
    }

    /// The honest measurement note (per-app numbers need the
    /// ETW session, which needs administrator rights).
    fn apps_banner(&mut self, ui: &mut egui::Ui) {
        if self.snap.etw_active {
            return;
        }
        let (text, restart) = match self.snap.etw_error {
            Some(5) => ("Per-app speeds are off: FluxLimiter must run as administrator to measure them.".to_string(), true),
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
                        std::process::exit(0);
                    }
                });
            });
        ui.add_space(12.0);
    }

    fn apps_kpis(&mut self, ui: &mut egui::Ui) {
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
        let (down, up) = (self.snap.down_bps, self.snap.up_bps);
        ui.columns(4, |cols| {
            kpi(&mut cols[0], "Download now", |ui| {
                ui.label(RichText::new(format_speed(down, bits)).size(22.0).strong().color(down_col()));
                spark(ui, &history, 0, down_col());
            });
            kpi(&mut cols[1], "Upload now", |ui| {
                ui.label(RichText::new(format_speed(up, bits)).size(22.0).strong().color(up_text()));
                spark(ui, &history, 1, up_text());
            });
            kpi(&mut cols[2], "Used today", |ui| {
                ui.label(RichText::new(format_bytes(today_d + today_u)).size(22.0).strong().color(pal().text));
                let frac = if quota > 0 { (month as f64 / quota as f64).min(1.0) as f32 } else { 0.0 };
                bar8(ui, frac, if frac >= 0.9 { tone("red") } else { tone("teal") });
                ui.label(
                    RichText::new(format!("Month {} of {}", format_bytes(month), quota_label(self.monthly_limit_gb)))
                        .size(11.5)
                        .color(pal().muted),
                );
            });
            kpi(&mut cols[3], "Connections", |ui| {
                ui.label(RichText::new(conns.to_string()).size(22.0).strong().color(tone("blue")));
                ui.label(RichText::new(format!("{n_lim} limited \u{00b7} {n_blk} blocked")).size(12.0).color(pal().muted));
            });
        });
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
            .map(|v| if v.connected { v.apps.keys().cloned().collect() } else { Default::default() })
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
            None => rows.sort_by(|a, b| {
                (b.app.down_rate + b.app.up_rate)
                    .total_cmp(&(a.app.down_rate + a.app.up_rate))
                    .then_with(|| b.today.unwrap_or(0).cmp(&a.today.unwrap_or(0)))
                    .then_with(|| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))
            }),
        }
        rows
    }

    fn apps_table(&mut self, ui: &mut egui::Ui, rows: &[AppRow], height: f32) {
        let bits = self.use_bits;
        let etw = self.snap.etw_active;
        let mut changed: Option<(Rule, bool)> = None;
        let mut open_quick: Option<Rule> = None;
        let mut new_sort: Option<SortCol> = None;
        egui::Frame::none()
            .fill(table_col())
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height);
                let w = ui.available_width();
                // One column grid for the header and every row:
                // the same left edge and inner width, so each
                // value starts exactly under its heading.
                let iw = w - 28.0;
                // Header row on its own tone, with a line under it.
                let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, 36.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    hdr,
                    egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 },
                    th_col(),
                );
                ui.painter().hline(hdr.x_range(), hdr.max.y - 0.5, Stroke::new(1.0_f32, pal().border));
                for (i, (name, x)) in COLS.iter().enumerate() {
                    let sort = match i {
                        0 => Some(SortCol::Name),
                        1 => Some(SortCol::Down),
                        2 => Some(SortCol::Up),
                        6 => Some(SortCol::Connections),
                        _ => None,
                    };
                    let pos = egui::pos2(hdr.min.x + 14.0 + x * iw, hdr.center().y);
                    let active = sort.is_some() && sort == self.sort_col;
                    let r = ui.painter().text(
                        pos,
                        egui::Align2::LEFT_CENTER,
                        *name,
                        egui::FontId::proportional(12.5),
                        if active { pal().text } else { text2() },
                    );
                    // Sort arrow, drawn (the UI font has no
                    // triangle glyphs).
                    let r = if active {
                        let c = egui::pos2(r.max.x + 9.0, r.center().y);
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
                        let resp = ui.interact(r.expand(4.0), ui.id().with(("apps-sort", i)), egui::Sense::click());
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            new_sort = Some(sc);
                        }
                    }
                }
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
                    .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                        for row in &rows[range] {
                            let a = &row.app;
                            let key = app_key(a);
                            let has_path = !a.exe_path.is_empty();
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), egui::Sense::click());
                            let selected = self.selected_app.as_deref() == Some(key.as_str());
                            let p = ui.painter().clone();
                            if selected {
                                p.rect_filled(rect, 0.0, rowsel_col());
                            } else if resp.hovered() {
                                p.rect_filled(rect, 0.0, pal().nav_hov);
                            }
                            p.hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0_f32, pal().row_line));
                            let x = |f: f32| rect.min.x + 14.0 + f * iw;
                            let cy = rect.center().y;
                            // Application: icon + name + path.
                            let tile = egui::Rect::from_center_size(egui::pos2(x(0.0) + 14.0, cy), Vec2::splat(28.0));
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
                            let name_w = x(COLS[1].1) - x(0.0) - 46.0;
                            clipped(&p, egui::pos2(x(0.0) + 38.0, cy - 8.0), a.name.clone(), name_w, egui::FontId::proportional(13.5), pal().text);
                            let sub = if has_path { a.exe_path.clone() } else { "Protected system process".to_string() };
                            clipped(&p, egui::pos2(x(0.0) + 38.0, cy + 9.0), sub, name_w, egui::FontId::proportional(11.0), muted2());
                            // Speeds (measured only).
                            let speed = |v: f64| if etw { format_speed(v, bits) } else { "\u{2014}".to_string() };
                            clipped(&p, egui::pos2(x(COLS[1].1), cy), speed(a.down_rate), iw * 0.085, egui::FontId::proportional(13.0), down_col());
                            clipped(&p, egui::pos2(x(COLS[2].1), cy), speed(a.up_rate), iw * 0.085, egui::FontId::proportional(13.0), up_text());
                            // Limit pills.
                            for (ci, is_down) in [(3usize, true), (4usize, false)] {
                                let v = if is_down { row.rule.limit_down_kbps } else { row.rule.limit_up_kbps };
                                let on = v.is_some();
                                let text = if !has_path { "\u{2014}".to_string() } else if on { limit_label(v) } else { "Off".to_string() };
                                let font = egui::FontId::proportional(12.0);
                                let tw = ui.ctx().fonts(|f| f.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE).size().x);
                                let pill = egui::Rect::from_min_size(egui::pos2(x(COLS[ci].1), cy - 12.0), Vec2::new(tw + 22.0, 24.0));
                                if has_path {
                                    let presp = ui.interact(pill, ui.id().with(("lim", &key, is_down)), egui::Sense::click());
                                    let (fill, line, fg) = if on {
                                        (warn_bg(), warn_line(), warn_text())
                                    } else if presp.hovered() {
                                        (pal().tile, ctrlb(), pal().text)
                                    } else {
                                        (Color32::TRANSPARENT, ctrlb(), pal().muted)
                                    };
                                    p.rect_filled(pill, 12.0, fill);
                                    p.rect_stroke(pill, 12.0, Stroke::new(1.0_f32, line));
                                    p.text(pill.center(), egui::Align2::CENTER_CENTER, &text, font, fg);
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
                                } else {
                                    p.text(egui::pos2(pill.min.x, cy), egui::Align2::LEFT_CENTER, &text, font, pal().muted);
                                }
                            }
                            // Today, connections.
                            let today = row.today.map(format_bytes).unwrap_or_else(|| "\u{2014}".to_string());
                            clipped(&p, egui::pos2(x(COLS[5].1), cy), today, iw * 0.09, egui::FontId::proportional(13.0), text2());
                            clipped(&p, egui::pos2(x(COLS[6].1), cy), a.connections.to_string(), iw * 0.06, egui::FontId::proportional(13.0), text2());
                            // Status pill.
                            let (fill, fg) = row.state.colors();
                            let font = egui::FontId::proportional(11.5);
                            let label = row.state.label();
                            let tw = ui.ctx().fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), fg).size().x);
                            let pill = egui::Rect::from_min_size(egui::pos2(x(COLS[7].1), cy - 10.0), Vec2::new(tw + 18.0, 20.0));
                            p.rect_filled(pill, 10.0, fill);
                            p.text(pill.center(), egui::Align2::CENTER_CENTER, label, font, fg);
                            if row.state == RowState::Saved {
                                ui.interact(pill, ui.id().with(("saved", &key)), egui::Sense::hover()).on_hover_text(
                                    "The limit is saved but not enforced: the limiting engine needs FluxLimiter to run as administrator (or the FluxLimiter service).",
                                );
                            }
                            // Select / context menu.
                            if resp.clicked() || resp.secondary_clicked() {
                                self.selected_app = Some(key.clone());
                            }
                            app_context_menu(&resp, a, &mut self.rules, &self.fw_result, &self.fw_states, &mut self.quick_limit);
                        }
                    });
            });
        if let Some(sc) = new_sort {
            if self.sort_col == Some(sc) {
                if self.sort_asc {
                    self.sort_asc = false;
                } else {
                    self.sort_col = None;
                }
            } else {
                self.sort_col = Some(sc);
                self.sort_asc = true;
            }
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

    /// The selected app's pane under the table: a header line
    /// (status, live speeds, today, Block) that opens into the
    /// live chart with its limit lines and the app's usage.
    fn apps_detail(&mut self, ui: &mut egui::Ui) {
        let Some(a) = self.selected_row_app() else { return };
        let rule = self.rules.get_or_default(&app_key(&a), &a.name);
        let enforced = self
            .engine_view
            .lock()
            .ok()
            .filter(|v| v.connected)
            .map(|v| v.apps.contains_key(&a.exe_path.to_lowercase()))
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
        let tex = if a.exe_path.is_empty() { None } else { self.app_icon(ui.ctx(), &a.exe_path) };
        let hist: Vec<(f32, f32)> = self.app_hist.get(&app_key(&a)).map(|h| h.iter().copied().collect()).unwrap_or_default();
        let bits = self.use_bits;
        let etw = self.snap.etw_active;
        let open = self.detail_open;
        let mut toggle = false;
        let mut block_toggle = false;
        egui::Frame::none()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(14.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Header: chevron + app (click to open / close),
                // status, live speeds, today, Block.
                ui.horizontal(|ui| {
                    ui.set_min_height(38.0);
                    let (hr, hresp) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::click());
                    let c = hr.center();
                    let pts = if open {
                        vec![egui::pos2(c.x - 4.5, c.y - 2.0), egui::pos2(c.x, c.y + 2.5), egui::pos2(c.x + 4.5, c.y - 2.0)]
                    } else {
                        vec![egui::pos2(c.x - 2.0, c.y - 4.5), egui::pos2(c.x + 2.5, c.y), egui::pos2(c.x - 2.0, c.y + 4.5)]
                    };
                    if hresp.hovered() {
                        ui.painter().rect_filled(hr, 5.0, pal().nav_hov);
                    }
                    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.8_f32, text2())));
                    let tile = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover()).0;
                    match &tex {
                        Some(t) => {
                            ui.painter().image(t.id(), tile, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        None => letter_tile(ui.painter(), tile, &a.name),
                    }
                    // Name (and, when open, the path under it), laid
                    // out by hand so the block sits on the row's
                    // centre line like the icon and the pill.
                    let name_g = ui.painter().layout_no_wrap(a.name.clone(), egui::FontId::proportional(14.0), pal().text);
                    let path_g = (open && !a.exe_path.is_empty()).then(|| {
                        let mut job = egui::text::LayoutJob::simple_singleline(a.exe_path.clone(), egui::FontId::proportional(11.5), muted2());
                        job.wrap = egui::text::TextWrapping::truncate_at_width(360.0);
                        ui.painter().layout_job(job)
                    });
                    let gap_y = 2.0;
                    let text_w = name_g.size().x.max(path_g.as_ref().map_or(0.0, |g| g.size().x));
                    let text_h = name_g.size().y + path_g.as_ref().map_or(0.0, |g| g.size().y + gap_y);
                    let (nr, nresp) = ui.allocate_exact_size(Vec2::new(text_w, 38.0), egui::Sense::click());
                    let top = nr.center().y - text_h / 2.0;
                    let name_h = name_g.size().y;
                    ui.painter().galley(egui::pos2(nr.min.x, top), name_g, pal().text);
                    if let Some(g) = path_g {
                        ui.painter().galley(egui::pos2(nr.min.x, top + name_h + gap_y), g, muted2());
                    }
                    if hresp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if open { "Hide details" } else { "Show details" }).clicked()
                        || nresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                    {
                        toggle = true;
                    }
                    ui.add_space(6.0);
                    let (fill, fg) = st.colors();
                    super::pages::pill(ui, st.label(), fill, fg);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !a.exe_path.is_empty() {
                            let (txt, danger) = if rule.blocked { ("Unblock", false) } else { ("Block", true) };
                            if super::pages::cbutton(ui, txt, false, danger).clicked() {
                                block_toggle = true;
                            }
                            ui.add_space(8.0);
                        }
                        let fact = |ui: &mut egui::Ui, label: &str, value: String, col: Color32| {
                            ui.label(RichText::new(value).size(13.0).strong().color(col));
                            ui.label(RichText::new(label).size(12.5).color(pal().muted));
                            ui.add_space(10.0);
                        };
                        fact(ui, "Today", format_bytes(usage[0]), pal().text);
                        if etw {
                            fact(ui, "Up", format_speed(a.up_rate, bits), up_text());
                            fact(ui, "Down", format_speed(a.down_rate, bits), down_col());
                        }
                    });
                });
                if !open {
                    return;
                }
                ui.add_space(6.0);
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0_f32, pal().row_line));
                ui.add_space(10.0);
                // Body: live chart (left), usage (right).
                let w = ui.available_width();
                let body_h = 176.0;
                let (body, _) = ui.allocate_exact_size(Vec2::new(w, body_h), egui::Sense::hover());
                let gap = 14.0;
                let left = egui::Rect::from_min_size(body.min, Vec2::new((w - gap) * 0.62, body_h));
                let right = egui::Rect::from_min_max(egui::pos2(left.max.x + gap, body.min.y), body.max);
                let lim_d = if rule.blocked { None } else { rule.limit_down_kbps.map(|k| k as f64 * 1024.0) };
                let lim_u = if rule.blocked { None } else { rule.limit_up_kbps.map(|k| k as f64 * 1024.0) };
                inset_box(ui, left, |ui, inner| live_chart(ui, inner, &hist, lim_d, lim_u, bits, etw));
                inset_box(ui, right, |ui, inner| usage_box(ui, inner, usage));
                ui.add_space(4.0);
            });
        if toggle {
            self.detail_open = !self.detail_open;
            self.persist_settings();
        }
        // Block / Unblock flips only the block flag; the app's
        // saved limits stay as they are.
        if block_toggle && !a.exe_path.is_empty() {
            let mut r = self.rules.get_or_default(&a.exe_path, &a.name);
            let prev = r.blocked;
            r.blocked = !prev;
            self.commit_rule(r, prev);
        }
    }
}

/// A recessed box inside the detail pane; `paint` draws into
/// its inner rect.
fn inset_box(ui: &mut egui::Ui, rect: egui::Rect, paint: impl FnOnce(&mut egui::Ui, egui::Rect)) {
    ui.painter().rect_filled(rect, 8.0, table_col());
    ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0_f32, pal().row_line));
    paint(ui, rect.shrink2(Vec2::new(14.0, 12.0)));
}

/// "Live · last 60 s": the app's download and upload over the
/// last minute, with each saved limit as a dashed line in its
/// series' colour -- the limiter visibly holding the line.
fn live_chart(ui: &mut egui::Ui, r: egui::Rect, hist: &[(f32, f32)], lim_d: Option<f64>, lim_u: Option<f64>, bits: bool, etw: bool) {
    let p = ui.painter().clone();
    // Title and legend.
    let mut x = r.min.x;
    let y0 = r.min.y + 8.0;
    let g = p.text(egui::pos2(x, y0), egui::Align2::LEFT_CENTER, "Live \u{b7} last 60 s", egui::FontId::proportional(12.5), text2());
    x = g.max.x + 14.0;
    for (label, col) in [("Download", chart_down()), ("Upload", chart_up())] {
        p.rect_filled(egui::Rect::from_center_size(egui::pos2(x + 4.0, y0), Vec2::splat(8.0)), 2.0, col);
        let g = p.text(egui::pos2(x + 12.0, y0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(11.5), pal().muted);
        x = g.max.x + 12.0;
    }
    if lim_d.is_some() || lim_u.is_some() {
        p.add(egui::Shape::dashed_line(&[egui::pos2(x, y0), egui::pos2(x + 14.0, y0)], Stroke::new(1.5_f32, pal().muted), 3.0, 2.0));
        p.text(egui::pos2(x + 18.0, y0), egui::Align2::LEFT_CENTER, "Limit", egui::FontId::proportional(11.5), pal().muted);
    }
    let plot = egui::Rect::from_min_max(egui::pos2(r.min.x + 58.0, r.min.y + 26.0), egui::pos2(r.max.x, r.max.y - 16.0));
    if !etw {
        p.text(plot.center(), egui::Align2::CENTER_CENTER, "Per-app speeds need administrator rights", egui::FontId::proportional(12.5), pal().muted);
        return;
    }
    // Y scale: the peak or the limits, whichever is higher,
    // rounded up to a 1-2-5 step.
    let peak = hist.iter().fold(0.0_f64, |m, s| m.max(s.0 as f64).max(s.1 as f64));
    let want = peak.max(lim_d.unwrap_or(0.0)).max(lim_u.unwrap_or(0.0)).max(1024.0) * 1.15;
    let mag = 10f64.powf(want.log10().floor());
    let top = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|v| *v >= want).unwrap_or(10.0 * mag);
    let yv = |v: f64| plot.max.y - plot.height() * (v / top).min(1.0) as f32;
    for f in [0.0, 0.5, 1.0] {
        let y = yv(top * f);
        p.hline(plot.x_range(), y, Stroke::new(1.0_f32, pal().row_line));
        p.text(egui::pos2(plot.min.x - 8.0, y), egui::Align2::RIGHT_CENTER, format_speed(top * f, bits), egui::FontId::proportional(10.5), muted2());
    }
    p.text(egui::pos2(plot.min.x, plot.max.y + 9.0), egui::Align2::LEFT_CENTER, "60 s", egui::FontId::proportional(10.5), muted2());
    p.text(egui::pos2(plot.max.x, plot.max.y + 9.0), egui::Align2::RIGHT_CENTER, "now", egui::FontId::proportional(10.5), muted2());
    // Limit lines, labelled at the right end.
    let mut label_y: Vec<f32> = Vec::new();
    for (lim, col, name) in [(lim_d, chart_down(), "In"), (lim_u, chart_up(), "Out")] {
        if let Some(v) = lim {
            let y = yv(v);
            p.add(egui::Shape::dashed_line(&[egui::pos2(plot.min.x, y), egui::pos2(plot.max.x, y)], Stroke::new(1.5_f32, col), 6.0, 5.0));
            let mut ly = y - 8.0;
            if label_y.iter().any(|o| (o - ly).abs() < 12.0) {
                ly = y + 9.0;
            }
            label_y.push(ly);
            p.text(egui::pos2(plot.max.x - 2.0, ly), egui::Align2::RIGHT_CENTER, format!("{name} limit {}", format_speed(v, bits)), egui::FontId::proportional(10.5), col);
        }
    }
    // The two series, oldest at the left; a short history
    // starts at the right ("now") and grows leftward.
    const N: usize = 60;
    let n = hist.len().min(N);
    if n >= 2 {
        let step = plot.width() / (N - 1) as f32;
        let x0 = plot.max.x - step * (n - 1) as f32;
        for (idx, col) in [(0usize, chart_down()), (1usize, chart_up())] {
            let pts: Vec<egui::Pos2> = hist[hist.len() - n..]
                .iter()
                .enumerate()
                .map(|(i, s)| egui::pos2(x0 + i as f32 * step, yv(if idx == 0 { s.0 as f64 } else { s.1 as f64 })))
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, col)));
        }
    } else {
        p.text(plot.center(), egui::Align2::CENTER_CENTER, "Collecting\u{2026}", egui::FontId::proportional(12.0), pal().muted);
    }
}

/// "Usage": this app's traffic today, over the last 7 days and
/// this month, each with a bar against the month.
fn usage_box(ui: &mut egui::Ui, r: egui::Rect, v: [u64; 3]) {
    let p = ui.painter().clone();
    p.text(egui::pos2(r.min.x, r.min.y + 8.0), egui::Align2::LEFT_CENTER, "Usage", egui::FontId::proportional(12.5), text2());
    let max = v.iter().copied().max().unwrap_or(0).max(1);
    let rows = [("Today", v[0]), ("Last 7 days", v[1]), ("This month", v[2])];
    let top = r.min.y + 40.0;
    let gap = ((r.max.y - top) / 3.0).max(26.0);
    for (i, (label, val)) in rows.iter().enumerate() {
        let y = top + gap * i as f32;
        p.text(egui::pos2(r.min.x, y), egui::Align2::LEFT_CENTER, *label, egui::FontId::proportional(12.5), pal().muted);
        p.text(egui::pos2(r.max.x, y), egui::Align2::RIGHT_CENTER, format_bytes(*val), egui::FontId::proportional(13.0), pal().text);
        let bar = egui::Rect::from_min_max(egui::pos2(r.min.x + 96.0, y - 3.0), egui::pos2(r.max.x - 90.0, y + 3.0));
        if bar.width() > 20.0 {
            p.rect_filled(bar, 3.0, pal().bar_track);
            let fw = bar.width() * (*val as f32 / max as f32);
            if fw > 0.0 {
                p.rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new(fw.max(3.0), bar.height())), 3.0, chart_down());
            }
        }
    }
}

/// A KPI card: small muted label over its content.
fn kpi(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(74.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(label).size(12.0).color(pal().muted));
            add(ui);
        });
}

/// A 24 px sparkline of the last samples (no fill, 2 px).
fn spark(ui: &mut egui::Ui, history: &[(f32, f32)], idx: usize, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), egui::Sense::hover());
    if history.len() < 2 {
        return;
    }
    let peak = history.iter().map(|s| if idx == 0 { s.0 } else { s.1 }).fold(1.0_f32, f32::max);
    let n = history.len();
    let pts: Vec<egui::Pos2> = history
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let v = if idx == 0 { s.0 } else { s.1 };
            egui::pos2(
                rect.min.x + rect.width() * i as f32 / (n - 1) as f32,
                rect.max.y - 2.0 - (v / peak) * (rect.height() - 4.0),
            )
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0_f32, color)));
}

/// The concept's 8 px progress bar.
fn bar8(ui: &mut egui::Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, pal().bar_track);
    if frac > 0.0 {
        let fill = egui::Rect::from_min_size(rect.min, Vec2::new((rect.width() * frac).max(8.0), 8.0));
        ui.painter().rect_filled(fill, 4.0, color);
    }
}

/// A 1 px vertical separator between toolbar groups.
pub(super) fn vsep(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 40.0), egui::Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0_f32, ctrlb()));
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
fn net_chip(ui: &mut egui::Ui, net: Option<&(String, bool)>) {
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
    resp.on_hover_text(if up { format!("Connected to {name}") } else if net.is_some() { format!("{name}: not connected") } else { "Reading the network name\u{2026}".to_string() });
}

/// The full-width bar at the top of a page (the concept's
/// .toolbar / .head): bar tone, bottom line, 8x12 padding.
pub(super) fn page_bar(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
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
