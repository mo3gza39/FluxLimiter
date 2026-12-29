//! Modal dialogs: Monthly Quota editor and Quick Limit editor.

use crate::*;

impl FluxApp {
    /// Edit the monthly data cap and cycle start day (opened from Options,
    /// Statistics, or the Monthly KPI card). Saving writes the settings file;
    /// the card and the Monthly page read the same values.
    pub(crate) fn monthly_edit_window(&mut self, ctx: &egui::Context) {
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

    pub(crate) fn quick_limit_window(&mut self, ctx: &egui::Context) {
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
}
