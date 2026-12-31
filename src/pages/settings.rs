use crate::*;
use super::*;

impl FluxApp {
    // Options
    // -----------------------------------------------------------
    pub(crate) fn settings_page(&mut self, ui: &mut egui::Ui) {
        page_head(ui, "opts", "muted", "Options", |_| {});
        const TABS: [(&str, &str, &str); 4] = [
            ("General", "opts", "blue"),
            ("Monthly quota", "quota", "orange"),
            ("Appearance", "sun", "purple"),
            ("About", "info", "teal"),
        ];
        let mut pick = None;
        let tab = self.opt_tab.min(3) as usize;
        let mut edit_quota = false;
        split(
            ui,
            240.0,
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, (label, icon, t)) in TABS.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), egui::Sense::click());
                    if i == tab {
                        ui.painter().rect_filled(r, 5.0, pal().nav_sel);
                        ui.painter().rect_stroke(r, 5.0, Stroke::new(1.0_f32, sel_border()));
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 5.0, pal().nav_hov);
                    }
                    icons::paint(ui.painter(), icon, egui::Rect::from_center_size(egui::pos2(r.min.x + 16.0, r.center().y), Vec2::splat(16.0)), tone(t), 2.0);
                    ui.painter().text(egui::pos2(r.min.x + 34.0, r.center().y), egui::Align2::LEFT_CENTER, *label, egui::FontId::proportional(13.0), if i == tab { pal().text } else { pal().nav_text });
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        pick = Some(i as u8);
                    }
                }
            },
            |ui| {
                ui.label(RichText::new(TABS[tab].0).size(17.0).strong().color(pal().text));
                let mut clear_err = false;
                if let Some(ref err) = self.settings_error {
                    egui::Frame::none()
                        .fill(danger_bg())
                        .stroke(Stroke::new(1.0_f32, danger_line()))
                        .rounding(8.0)
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Could not save settings: {err}")).color(danger_text()).size(12.5));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if cbutton(ui, "Dismiss", false, false).clicked() {
                                        clear_err = true;
                                    }
                                });
                            });
                        });
                }
                if clear_err {
                    self.settings_error = None;
                }
                match tab {
                    0 => {
                        group(ui, "Taskbar", |ui| {
                            setrow_icon(ui, "stats", "blue", "Taskbar speed strip", "Live download and upload speeds docked next to the tray clock", |ui| {
                                Self::toggle_switch(ui, &mut self.show_strip);
                            });
                            setrow_icon(ui, "font", "muted", "Font", "The typeface of the speed text", |ui| {
                                egui::ComboBox::from_id_salt("dock-face").width(200.0).selected_text(self.dock_font.face.as_str()).show_ui(ui, |ui| {
                                    for f in DOCK_FACES {
                                        ui.selectable_value(&mut self.dock_font.face, f.to_string(), f);
                                    }
                                });
                            });
                            setrow_icon(ui, "text_size", "muted", "Text size", "Relative to the taskbar's height", |ui| {
                                let opts = [("Small", 46u8), ("Medium", 56), ("Large", 66), ("Huge", 76)];
                                let cur = opts.iter().position(|o| o.1 == self.dock_font.size_pct).unwrap_or(1);
                                let names: Vec<&str> = opts.iter().map(|o| o.0).collect();
                                if let Some(i) = segmented(ui, &names, cur, true) {
                                    self.dock_font.size_pct = opts[i].1;
                                }
                            });
                            setrow_icon(ui, "text_style", "muted", "Style", "Bold and italic", |ui| {
                                // Right-to-left: reads "Bold [ ]  Italic [ ]".
                                Self::toggle_switch(ui, &mut self.dock_font.italic);
                                ui.label(RichText::new("Italic").color(text2()));
                                ui.add_space(14.0);
                                Self::toggle_switch(ui, &mut self.dock_font.bold);
                                ui.label(RichText::new("Bold").color(text2()));
                            });
                        });
                        group(ui, "Units", |ui| {
                            setrow_icon(ui, "conn", "teal", "Speed units", "How rates are shown everywhere", |ui| {
                                if let Some(i) = segmented(ui, &["KB/s", "Kbit/s"], if self.use_bits { 1 } else { 0 }, true) {
                                    self.use_bits = i == 1;
                                }
                            });
                        });
                        self.general_startup_groups(ui);
                    }
                    1 => {
                        group(ui, "Monthly quota", |ui| {
                            setrow_icon(ui, "quota", "orange", "Quota size", "Your data cap for one cycle", |ui| {
                                if cbutton(ui, "Edit\u{2026}", false, false).clicked() {
                                    edit_quota = true;
                                }
                                ui.label(RichText::new(quota_label(self.monthly_limit_gb)).strong().color(pal().text));
                            });
                            setrow_icon(ui, "cal", "blue", "Cycle start", "The day of the month the counter resets", |ui| {
                                ui.label(RichText::new(format!("Day {}", self.cycle_day)).strong().color(pal().text));
                            });
                        });
                        let mut alerts_changed = false;
                        let mut alerts_on = self.quota_alerts.enabled;
                        let mut warn_pct = self.quota_alerts.warn_pct;
                        let mut over_prof = self.quota_alerts.over_quota_profile_id();
                        let prev_prof = over_prof;
                        group(ui, "Quota alerts & auto-actions", |ui| {
                            setrow_icon(
                                ui,
                                "bell",
                                "orange",
                                "Windows alert notifications",
                                "Show a one-time notification per billing cycle when usage crosses your thresholds.",
                                |ui| {
                                    Self::toggle_switch(ui, &mut alerts_on);
                                },
                            );
                            setrow_icon(
                                ui,
                                "limit",
                                "orange",
                                "Warning threshold",
                                "Alert when monthly usage reaches this percentage of your cap.",
                                |ui| {
                                    let lbl = if warn_pct == 0 {
                                        "Off".to_string()
                                    } else {
                                        format!("{warn_pct}%")
                                    };
                                    egui::ComboBox::from_id_salt("quota-warn-pct")
                                        .width(120.0)
                                        .selected_text(lbl)
                                        .show_ui(ui, |ui| {
                                            for &(text, val) in &[
                                                ("Off", 0u8),
                                                ("50%", 50),
                                                ("75%", 75),
                                                ("80%", 80),
                                                ("90%", 90),
                                            ] {
                                                ui.selectable_value(&mut warn_pct, val, text);
                                            }
                                        });
                                },
                            );
                            setrow_icon(
                                ui,
                                "prof",
                                "purple",
                                "When 100% quota is reached",
                                "Optionally switch to a stricter profile automatically once you hit your monthly cap.",
                                |ui| {
                                    let lbl = over_prof
                                        .map(|p| format!("Switch to {}", p.label()))
                                        .unwrap_or_else(|| "Do nothing".to_string());
                                    egui::ComboBox::from_id_salt("quota-over-prof")
                                        .width(190.0)
                                        .selected_text(lbl)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut over_prof, None, "Do nothing");
                                            for id in ProfileId::ALL {
                                                ui.selectable_value(
                                                    &mut over_prof,
                                                    Some(id),
                                                    format!("Switch to {}", id.label()),
                                                );
                                            }
                                        });
                                },
                            );
                        });
                        if alerts_on != self.quota_alerts.enabled {
                            self.quota_alerts.enabled = alerts_on;
                            alerts_changed = true;
                        }
                        if warn_pct != self.quota_alerts.warn_pct {
                            self.quota_alerts.warn_pct = warn_pct;
                            alerts_changed = true;
                        }
                        if over_prof != prev_prof {
                            self.quota_alerts.set_over_quota_profile(over_prof);
                            alerts_changed = true;
                        }
                        if alerts_changed {
                            let used = self.cycle_month_total();
                            let cap = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
                            self.quota_alerts.rearm_if_below(used, cap);
                            self.persist_settings();
                        }
                    }
                    2 => {
                        group(ui, "Theme", |ui| {
                            setrow_icon(ui, "sun", "purple", "Theme", "Changes the whole app right away", |ui| {
                                if let Some(i) = segmented(ui, &["Light", "Dark"], if self.light_mode { 0 } else { 1 }, true) {
                                    self.light_mode = i == 0;
                                    self.theme_dirty = true;
                                }
                            });
                        });
                        group(ui, "Background animation", |ui| {
                            setrow_icon(ui, "all", "blue", "Idle animation", "Faint demo numbers, words and icons on a grid in the empty part of the sidebar and the toolbar. Decoration only, not measurements. Stops when Windows animations are off.", |ui| {
                                if super::about_page::onoff(ui, &mut self.decor_on) {
                                    self.persist_settings();
                                }
                            });
                            setrow_icon(ui, "grid", "muted", "Grid", "Halo shows the grid only around each element", |ui| {
                                let cur = super::decor::GridStyle::ALL.iter().position(|g| *g == self.decor_grid).unwrap_or(0);
                                let labels: Vec<&str> = super::decor::GridStyle::ALL.iter().map(|g| g.label()).collect();
                                if let Some(i) = segmented(ui, &labels, cur, true) {
                                    self.decor_grid = super::decor::GridStyle::ALL[i];
                                    self.persist_settings();
                                }
                            });
                        });
                    }
                    _ => {
                        self.about_section(ui);
                        group(ui, "Data", |ui| {
                            setrow_icon(ui, "folder", "teal", "Data folder", &format!("Rules and usage statistics: {}", private_path(&self.data_dir.display().to_string())), |ui| {
                                if cbutton(ui, "Open folder", false, false).clicked() {
                                    fluxlimiter::shell_actions::open_folder(&self.data_dir);
                                }
                            });
                        });
                    }
                }
            },
        );
        if let Some(i) = pick {
            self.opt_tab = i;
        }
        if edit_quota {
            self.open_monthly_edit();
        }
    }

    // -----------------------------------------------------------
    // Window chrome
    // -----------------------------------------------------------

}
