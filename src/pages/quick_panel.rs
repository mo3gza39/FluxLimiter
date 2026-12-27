//! Modern Tray Quick Panel flyout (modeled on `Tray.dc.html`),
//! opened by right-clicking the system tray icon.

use crate::*;
use super::*;

fn paint_spark_card(
    ui: &mut egui::Ui,
    arrow: &str,
    label: &str,
    speed_text: &str,
    accent: Color32,
    samples: &[f32],
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 92.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, pal().card);
    p.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, pal().border));

    // Title row: arrow + label
    let mut job = egui::text::LayoutJob::default();
    job.append(
        arrow,
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(12.0), accent),
    );
    job.append(
        &format!(" {label}"),
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(12.0), pal().muted),
    );
    let g = ui.ctx().fonts(|f| f.layout_job(job));
    p.galley(egui::pos2(rect.min.x + 12.0, rect.min.y + 10.0), g, pal().muted);

    // Big speed value
    p.text(
        egui::pos2(rect.min.x + 12.0, rect.min.y + 30.0),
        egui::Align2::LEFT_TOP,
        speed_text,
        egui::FontId::proportional(19.0),
        pal().text,
    );

    // Mini area sparkline along the bottom 28 px
    if samples.len() >= 2 {
        let peak = samples.iter().copied().fold(1.0_f32, f32::max);
        let chart_h = 26.0_f32;
        let base_y = rect.max.y - 1.0;
        let x0 = rect.min.x + 1.0;
        let w = (rect.width() - 2.0).max(1.0);
        let n = samples.len();
        let step = w / (n - 1) as f32;
        let fill_col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 38);
        let mut pts = Vec::with_capacity(n);
        for (i, &v) in samples.iter().enumerate() {
            let x = x0 + i as f32 * step;
            let frac = (v / peak).clamp(0.0, 1.0);
            let y = base_y - 2.0 - frac * (chart_h - 4.0);
            pts.push(egui::pos2(x, y));
            p.line_segment(
                [egui::pos2(x, y), egui::pos2(x, base_y)],
                Stroke::new((step + 0.6).max(1.0), fill_col),
            );
        }
        p.add(egui::Shape::line(pts, Stroke::new(1.6_f32, accent)));
    }
}

fn footer_icon_btn(ui: &mut egui::Ui, tip: &str, draw: impl FnOnce(&egui::Painter, egui::Rect, Color32)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, pal().nav_hov);
    }
    draw(ui.painter(), rect.shrink(9.0), text2());
    resp
}

impl FluxApp {
    /// Modern right-click Tray Quick Panel (matching `Tray.dc.html`):
    /// live download/upload sparkline cards, monthly quota bar,
    /// top 3 active apps, quick profile switcher, and footer actions.
    pub(crate) fn tray_quick_panel(&mut self, ctx: &egui::Context) {
        if !self.quick_panel_open {
            return;
        }
        let down_str = format_speed(self.snap.down_bps, self.use_bits);
        let up_str = format_speed(self.snap.up_bps, self.use_bits);
        let down_hist: Vec<f32> = self.history.iter().map(|h| h.0).collect();
        let up_hist: Vec<f32> = self.history.iter().map(|h| h.1).collect();

        let (td, tu) = self.stats.today();
        let today_total = td + tu;
        let month_used = self.cycle_month_total();
        let quota_bytes = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        let quota_frac = if quota_bytes > 0 {
            (month_used as f32 / quota_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let quota_right = if month_used >= quota_bytes && quota_bytes > 0 {
            format!("{} over {}", format_bytes(month_used - quota_bytes), quota_label(self.monthly_limit_gb))
        } else {
            format!("{} left of {}", format_bytes(quota_bytes.saturating_sub(month_used)), quota_label(self.monthly_limit_gb))
        };

        let (eng_label, eng_col) = self
            .engine_view
            .lock()
            .map(|v| {
                if v.connected && v.running && !v.apps.is_empty() {
                    let n = v.apps.len();
                    (
                        format!("{n} {} running", if n == 1 { "limit" } else { "limits" }),
                        ok_text(),
                    )
                } else if v.connected {
                    ("Engine ready".to_string(), pal().muted)
                } else {
                    ("Limits not running".to_string(), warn_text())
                }
            })
            .unwrap_or_else(|_| ("Limits not running".to_string(), warn_text()));

        let mut ranked: Vec<(String, String, String, u64, u64)> = self
            .snap
            .apps
            .iter()
            .filter(|a| !a.name.is_empty())
            .map(|a| {
                (
                    app_key(a),
                    a.exe_path.clone(),
                    a.name.clone(),
                    (a.down_rate + a.up_rate) as u64,
                    a.down_bytes + a.up_bytes,
                )
            })
            .collect();
        ranked.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.4.cmp(&a.4)));
        let top_apps: Vec<(String, String, String, Option<egui::TextureHandle>)> = ranked
            .into_iter()
            .take(3)
            .map(|(key, exe, name, rate_bps, _)| {
                let rate = format_speed(rate_bps as f64, self.use_bits);
                let tex = self.app_icon(ctx, &exe);
                (key, name, rate, tex)
            })
            .collect();

        let mut active_prof = self.rules.active_profile();
        let prev_prof = active_prof;

        let panel_w = 370.0_f32;
        let panel_h = 408.0_f32;
        let mut builder = egui::ViewportBuilder::default()
            .with_title("FluxLimiter Quick Panel")
            .with_inner_size([panel_w, panel_h])
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false);
        if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
            builder = builder.with_position([
                (monitor.x - panel_w - 12.0).max(8.0),
                (monitor.y - panel_h - 56.0).max(8.0),
            ]);
        }

        let mut close_panel = false;
        let mut open_main = false;
        let mut open_options = false;
        let mut check_updates = false;
        let mut do_exit = false;
        let mut pick_app: Option<String> = None;
        let seen_focus = &mut self.quick_panel_seen_focus;

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("tray_quick_panel"),
            builder,
            |vctx, _| {
                let focused = vctx.input(|i| i.focused);
                if focused {
                    *seen_focus = true;
                } else if *seen_focus {
                    close_panel = true;
                }
                if vctx.input(|i| i.key_pressed(egui::Key::Escape) || i.viewport().close_requested()) {
                    close_panel = true;
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(pal().bg)
                            .stroke(Stroke::new(1.0_f32, ctrlb()))
                            .rounding(10.0),
                    )
                    .show(vctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        // Body
                        egui::Frame::none()
                            .inner_margin(egui::Margin {
                                left: 16.0,
                                right: 16.0,
                                top: 14.0,
                                bottom: 10.0,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                // Header row
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("FluxLimiter").size(14.5).strong().color(pal().text));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(&eng_label).size(12.0).color(eng_col));
                                    });
                                });
                                ui.add_space(12.0);
                                // 2 live speed cards with sparklines
                                ui.columns(2, |cols| {
                                    paint_spark_card(
                                        &mut cols[0],
                                        "\u{2193}",
                                        "Download",
                                        &down_str,
                                        chart_down(),
                                        &down_hist,
                                    );
                                    paint_spark_card(
                                        &mut cols[1],
                                        "\u{2191}",
                                        "Upload",
                                        &up_str,
                                        up_text(),
                                        &up_hist,
                                    );
                                });
                                ui.add_space(12.0);
                                // Quota summary row
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Today").size(12.5).color(pal().muted));
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(format_bytes(today_total)).size(12.5).strong().color(pal().text));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let qcol = if quota_frac >= 1.0 {
                                            danger_text()
                                        } else if quota_frac >= 0.8 {
                                            warn_text()
                                        } else {
                                            pal().muted
                                        };
                                        ui.label(RichText::new(&quota_right).size(12.5).color(qcol));
                                    });
                                });
                                ui.add_space(6.0);
                                // 6px quota bar
                                let (bar_r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), egui::Sense::hover());
                                ui.painter().rect_filled(bar_r, 3.0, pal().row_line);
                                let bar_col = if quota_frac >= 1.0 {
                                    danger_text()
                                } else if quota_frac >= 0.8 {
                                    warn_text()
                                } else {
                                    tone("blue")
                                };
                                let fill_w = (bar_r.width() * quota_frac).max(if quota_frac > 0.0 { 4.0 } else { 0.0 });
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(bar_r.min, Vec2::new(fill_w, bar_r.height())),
                                    3.0,
                                    bar_col,
                                );
                                ui.add_space(14.0);
                                // Top 3 active apps
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Using the network now").size(12.0).color(pal().muted));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new("Down + up").size(12.0).color(pal().muted));
                                    });
                                });
                                ui.add_space(4.0);
                                if top_apps.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("No active network traffic right now.").size(12.0).color(pal().muted));
                                    ui.add_space(8.0);
                                } else {
                                    for (exe, name, rate, tex) in &top_apps {
                                        let (r, resp) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 34.0),
                                            egui::Sense::click(),
                                        );
                                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if resp.hovered() {
                                            ui.painter().rect_filled(r, 6.0, pal().nav_hov);
                                        }
                                        let icon_r = egui::Rect::from_center_size(
                                            egui::pos2(r.min.x + 16.0, r.center().y),
                                            Vec2::splat(18.0),
                                        );
                                        match tex {
                                            Some(t) => {
                                                ui.painter().image(
                                                    t.id(),
                                                    icon_r,
                                                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                                    Color32::WHITE,
                                                );
                                            }
                                            None => {
                                                icons::paint(ui.painter(), "sys", icon_r, pal().muted, 1.8);
                                            }
                                        }
                                        ui.painter().text(
                                            egui::pos2(r.max.x - 8.0, r.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            rate,
                                            egui::FontId::proportional(12.5),
                                            pal().text,
                                        );
                                        let max_w = (r.width() - 120.0).max(40.0);
                                        let mut job = egui::text::LayoutJob::simple_singleline(
                                            name.clone(),
                                            egui::FontId::proportional(13.0),
                                            pal().text,
                                        );
                                        job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
                                        let g = vctx.fonts(|f| f.layout_job(job));
                                        ui.painter().galley(
                                            egui::pos2(r.min.x + 34.0, r.center().y - g.size().y / 2.0),
                                            g,
                                            pal().text,
                                        );
                                        if resp.clicked() {
                                            pick_app = Some(exe.clone());
                                        }
                                    }
                                }
                                ui.add_space(8.0);
                                // Profile switcher row
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Profile").size(13.0).color(text2()));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        egui::ComboBox::from_id_salt("qp-profile")
                                            .width(190.0)
                                            .selected_text(active_prof.label())
                                            .show_ui(ui, |ui| {
                                                for id in ProfileId::ALL {
                                                    ui.selectable_value(&mut active_prof, id, id.label());
                                                }
                                            });
                                    });
                                });
                            });

                        // Bottom action bar (pinned to bottom of card)
                        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                            let foot = egui::Frame::none()
                                .fill(pal().card)
                                .rounding(egui::Rounding { nw: 0.0, ne: 0.0, sw: 10.0, se: 10.0 })
                                .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        if cbutton(ui, "Open FluxLimiter", true, false).clicked() {
                                            open_main = true;
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            if footer_icon_btn(ui, "Exit FluxLimiter", |p, r, c| {
                                                let s = Stroke::new(1.6_f32, c);
                                                let mid_y = r.center().y;
                                                p.line_segment([egui::pos2(r.min.x + 2.0, r.min.y + 1.0), egui::pos2(r.min.x + 2.0, r.max.y - 1.0)], s);
                                                p.line_segment([egui::pos2(r.min.x + 2.0, r.min.y + 1.0), egui::pos2(r.center().x, r.min.y + 1.0)], s);
                                                p.line_segment([egui::pos2(r.min.x + 2.0, r.max.y - 1.0), egui::pos2(r.center().x, r.max.y - 1.0)], s);
                                                p.line_segment([egui::pos2(r.center().x - 1.0, mid_y), egui::pos2(r.max.x - 1.0, mid_y)], s);
                                                p.line_segment([egui::pos2(r.max.x - 5.0, mid_y - 3.5), egui::pos2(r.max.x - 1.0, mid_y)], s);
                                                p.line_segment([egui::pos2(r.max.x - 5.0, mid_y + 3.5), egui::pos2(r.max.x - 1.0, mid_y)], s);
                                            })
                                            .clicked()
                                            {
                                                do_exit = true;
                                            }
                                            if footer_icon_btn(ui, "Options", |p, r, c| {
                                                icons::paint(p, "opts", r, c, 1.8);
                                            })
                                            .clicked()
                                            {
                                                open_options = true;
                                            }
                                            if footer_icon_btn(ui, "Check for updates", |p, r, c| {
                                                icons::paint(p, "update", r, c, 1.8);
                                            })
                                            .clicked()
                                            {
                                                check_updates = true;
                                            }
                                        });
                                    });
                                });
                            ui.painter().hline(
                                foot.response.rect.x_range(),
                                foot.response.rect.min.y,
                                Stroke::new(1.0_f32, pal().border),
                            );
                        });
                    });
            },
        );

        if active_prof != prev_prof {
            self.activate_profile(active_prof);
        }
        if let Some(exe) = pick_app {
            self.quick_panel_open = false;
            self.page = Page::Applications;
            self.selected_app = Some(exe);
            tray::show_main();
        } else if open_main {
            self.quick_panel_open = false;
            tray::show_main();
        } else if open_options {
            self.quick_panel_open = false;
            self.page = Page::Settings;
            tray::show_main();
        } else if check_updates {
            self.quick_panel_open = false;
            tray::show_main();
            self.check_updates_now();
        } else if do_exit {
            self.quick_panel_open = false;
            self.quit(ctx);
        } else if close_panel {
            self.quick_panel_open = false;
        }
    }
}
