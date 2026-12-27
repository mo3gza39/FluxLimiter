use crate::apps_page::{content_frame, search_box};
use crate::*;
use super::*;

impl FluxApp {
    // Rules
    // -----------------------------------------------------------
    pub(crate) fn rules_page(&mut self, ui: &mut egui::Ui) {
        let mut rules = self.rules.all();
        rules.sort_by_key(|a| a.name.to_lowercase());
        let profile = self.rules.active_profile().label();
        let mut new_for: Option<AppTraffic> = None;
        let candidates: Vec<AppTraffic> = self
            .snap
            .apps
            .iter()
            .filter(|a| !a.exe_path.is_empty() && self.rules.get_or_default(&a.exe_path, &a.name).is_empty())
            .cloned()
            .collect();
        page_head(ui, "rules", "purple", "Rules", |ui| {
            ui.label(RichText::new(format!("Profile: {profile}")).color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let resp = cbutton(ui, "+  New rule", true, false);
                let pid = ui.id().with("new-rule-pop");
                if resp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(pid));
                }
                egui::popup_below_widget(ui, pid, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    ui.set_min_width(240.0);
                    menu_item_style(ui);
                    ui.label(RichText::new("Pick an application").size(11.5).color(pal().muted));
                    if candidates.is_empty() {
                        ui.label(RichText::new("Every running app already has a rule.").color(pal().muted));
                    }
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for a in &candidates {
                            if menu_row(ui, &a.name, pal().text, false, true) {
                                new_for = Some(a.clone());
                            }
                        }
                    });
                });
            });
        });
        if let Some(a) = new_for {
            let r = self.rules.get_or_default(&a.exe_path, &a.name);
            self.quick_limit = Some(QuickLimit::from_rule(&r));
        }
        if rules.is_empty() {
            content_frame(ui, |ui| {
                info_box(ui, "No rules yet. Pick an app with New rule, or use Limit / Block on the Applications page.");
            });
            return;
        }
        let sel_key = self
            .rules_sel
            .clone()
            .filter(|k| rules.iter().any(|r| r.exe_path.eq_ignore_ascii_case(k)))
            .unwrap_or_else(|| rules[0].exe_path.clone());
        self.rules_sel = Some(sel_key.clone());
        let cur = rules.iter().find(|r| r.exe_path.eq_ignore_ascii_case(&sel_key)).cloned().unwrap();
        let mut pick: Option<String> = None;
        let mut update: Option<Rule> = None;
        let mut delete = false;
        let mut limit_from_block = false;
        let (now_wd, now_min) = fluxlimiter::rules::current_local_weekday_and_minute();
        let tex = self.app_icon(ui.ctx(), &cur.exe_path);
        split(
            ui,
            340.0,
            |ui| {
                for r in &rules {
                    let on = r.exe_path.eq_ignore_ascii_case(&sel_key);
                    let resp = side_item(ui, on, |ui| {
                        ui.horizontal(|ui| {
                            if r.blocked {
                                pill(ui, "Block", danger_bg(), danger_text());
                            } else if r.exempt && !r.has_limit() {
                                pill(ui, "Exempt", pal().tile_green.0, ok_text());
                            } else if r.is_scheduled() && !r.is_active_at(now_wd, now_min) {
                                pill(ui, "Sched", pal().tile_blue.0, tone("blue"));
                            } else {
                                pill(ui, "Limit", warn_bg(), warn_text());
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(egui::Label::new(RichText::new(&r.name).strong().color(pal().text)).truncate());
                                let what = if r.blocked {
                                    "All traffic blocked".to_string()
                                } else if r.exempt && !r.has_limit() {
                                    "Exempt from profile default cap".to_string()
                                } else {
                                    let base = format!(
                                        "In {} \u{00b7} Out {}",
                                        limit_label(r.limit_down_kbps),
                                        limit_label(r.limit_up_kbps)
                                    );
                                    if let Some(sched) = r.schedule.filter(|s| s.enabled) {
                                        format!("{base} \u{00b7} {}", sched.summary())
                                    } else {
                                        base
                                    }
                                };
                                ui.add(egui::Label::new(RichText::new(what).size(12.0).color(pal().muted)).truncate());
                            });
                        });
                    });
                    if resp.clicked() {
                        pick = Some(r.exe_path.clone());
                    }
                }
            },
            |ui| {
                ui.horizontal(|ui| {
                    Self::icon_slot(ui, &tex);
                    ui.label(RichText::new(&cur.name).size(18.0).strong().color(pal().text));
                });
                egui::Frame::none()
                    .fill(pal().card)
                    .stroke(Stroke::new(1.0_f32, pal().border))
                    .rounding(8.0)
                    .inner_margin(egui::Margin::same(16.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::Grid::new("rule-form").num_columns(2).spacing([16.0, 14.0]).min_col_width(140.0).show(ui, |ui| {
                            ui.label(RichText::new("Applies to").color(pal().muted));
                            ui.add(egui::Label::new(RichText::new(&cur.exe_path).color(pal().text)).truncate());
                            ui.end_row();
                            ui.label(RichText::new("Action").color(pal().muted));
                            if let Some(i) = segmented(ui, &["Limit", "Block"], if cur.blocked { 1 } else { 0 }, true) {
                                if i == 0 && !cur.has_limit() {
                                    // A block-only rule has no speeds to
                                    // fall back to: dropping the block
                                    // would empty (delete) the rule, so
                                    // ask for the limits first.
                                    limit_from_block = true;
                                } else {
                                    let mut r = cur.clone();
                                    r.blocked = i == 1;
                                    update = Some(r);
                                }
                            }
                            ui.end_row();
                            for is_down in [true, false] {
                                ui.label(RichText::new(if is_down { "Download limit" } else { "Upload limit" }).color(pal().muted));
                                let v = if is_down { cur.limit_down_kbps } else { cur.limit_up_kbps };
                                let mut label = limit_label(v);
                                let before = label.clone();
                                ui.add_enabled_ui(!cur.blocked, |ui| {
                                    egui::ComboBox::from_id_salt(("rule-lim", is_down)).width(180.0).selected_text(&label).show_ui(ui, |ui| {
                                        for preset in LIMIT_PRESETS_KBPS {
                                            ui.selectable_value(&mut label, preset.to_string(), preset);
                                        }
                                    });
                                });
                                if label != before {
                                    let mut r = cur.clone();
                                    if is_down {
                                        r.limit_down_kbps = parse_limit_kbps(&label);
                                    } else {
                                        r.limit_up_kbps = parse_limit_kbps(&label);
                                    }
                                    update = Some(r);
                                }
                                ui.end_row();
                            }
                            // Schedule row (for speed-limit rules)
                            if !cur.blocked && cur.has_limit() {
                                ui.label(RichText::new("Schedule").color(pal().muted));
                                let mut sched = cur.schedule.unwrap_or_default();
                                let before_sched = sched;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 8.0;
                                    ui.horizontal(|ui| {
                                        Self::toggle_switch(ui, &mut sched.enabled);
                                        let status = if !sched.enabled {
                                            "Always active"
                                        } else if sched.is_active_at(now_wd, now_min) {
                                            "Active right now"
                                        } else {
                                            "Inactive right now (uncapped)"
                                        };
                                        let col = if !sched.enabled {
                                            pal().muted
                                        } else if sched.is_active_at(now_wd, now_min) {
                                            ok_text()
                                        } else {
                                            tone("blue")
                                        };
                                        ui.label(RichText::new(status).color(col).size(12.5));
                                    });
                                    if sched.enabled {
                                        let mut start_h = (sched.start_min / 60).min(23) as u8;
                                        let mut end_h = (sched.end_min / 60).min(23) as u8;
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("From").color(pal().muted).size(12.0));
                                            egui::ComboBox::from_id_salt(("sched-start", &cur.exe_path))
                                                .width(82.0)
                                                .selected_text(format!("{start_h:02}:00"))
                                                .show_ui(ui, |ui| {
                                                    for h in 0u8..24 {
                                                        ui.selectable_value(&mut start_h, h, format!("{h:02}:00"));
                                                    }
                                                });
                                            ui.label(RichText::new("to").color(pal().muted).size(12.0));
                                            egui::ComboBox::from_id_salt(("sched-end", &cur.exe_path))
                                                .width(82.0)
                                                .selected_text(format!("{end_h:02}:00"))
                                                .show_ui(ui, |ui| {
                                                    for h in 0u8..24 {
                                                        ui.selectable_value(&mut end_h, h, format!("{h:02}:00"));
                                                    }
                                                });
                                            if start_h > end_h {
                                                ui.label(RichText::new("(overnight)").color(pal().muted).size(11.5));
                                            }
                                        });
                                        sched.start_min = (start_h as u16) * 60;
                                        sched.end_min = (end_h as u16) * 60;

                                        ui.horizontal(|ui| {
                                            use fluxlimiter::rules::RuleSchedule;
                                            let preset_idx = match sched.days_mask & 0x7F {
                                                RuleSchedule::ALL_DAYS => 0,
                                                RuleSchedule::WEEKDAYS => 1,
                                                RuleSchedule::WEEKENDS => 2,
                                                _ => usize::MAX,
                                            };
                                            if let Some(i) = segmented(ui, &["Daily", "Mon\u{2013}Fri", "Sat\u{2013}Sun"], preset_idx, true) {
                                                sched.days_mask = match i {
                                                    0 => RuleSchedule::ALL_DAYS,
                                                    1 => RuleSchedule::WEEKDAYS,
                                                    _ => RuleSchedule::WEEKENDS,
                                                };
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            const DAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
                                            for (i, &lbl) in DAYS.iter().enumerate() {
                                                let bit = 1u8 << i;
                                                let on = (sched.days_mask & bit) != 0;
                                                let btn = egui::Button::new(
                                                    RichText::new(lbl)
                                                        .size(11.5)
                                                        .color(if on { Color32::WHITE } else { pal().muted }),
                                                )
                                                .fill(if on { tone("blue") } else { pal().card_inner })
                                                .stroke(Stroke::new(1.0_f32, pal().border))
                                                .rounding(4.0)
                                                .min_size(Vec2::new(26.0, 24.0));
                                                if ui.add(btn).clicked() {
                                                    sched.days_mask ^= bit;
                                                }
                                            }
                                        });
                                    }
                                });
                                if sched != before_sched {
                                    let mut r = cur.clone();
                                    r.schedule = if sched.enabled { Some(sched) } else { None };
                                    update = Some(r);
                                }
                                ui.end_row();
                            }
                            ui.label(RichText::new("Profile").color(pal().muted));
                            ui.label(RichText::new(profile).color(pal().text));
                            ui.end_row();
                        });
                    });
                let plain = if cur.blocked {
                    format!("In plain words: {} cannot connect; Windows Firewall blocks it.", cur.name)
                } else if cur.exempt && !cur.has_limit() {
                    format!("In plain words: {} is exempt from this profile's default cap.", cur.name)
                } else {
                    let d = cur.limit_down_kbps.map(|v| format!("download to {}", limit_label(Some(v))));
                    let u = cur.limit_up_kbps.map(|v| format!("upload to {}", limit_label(Some(v))));
                    let parts: Vec<String> = [d, u].into_iter().flatten().collect();
                    if parts.is_empty() {
                        format!("In plain words: {} has no limit.", cur.name)
                    } else if let Some(sched) = cur.schedule.filter(|s| s.enabled) {
                        let state = if sched.is_active_at(now_wd, now_min) {
                            "currently active"
                        } else {
                            "currently inactive"
                        };
                        format!(
                            "In plain words: for {}, limit {} during {} ({state}).",
                            cur.name,
                            parts.join(" and "),
                            sched.summary()
                        )
                    } else {
                        format!("In plain words: for {}, limit {}, all the time.", cur.name, parts.join(" and "))
                    }
                };
                info_box(ui, &plain);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Changes apply as soon as you make them.").color(pal().muted).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if cbutton(ui, "Delete rule", false, true).clicked() {
                            delete = true;
                        }
                    });
                });
            },
        );
        if let Some(k) = pick {
            self.rules_sel = Some(k);
        }
        if limit_from_block {
            let mut q = QuickLimit::from_rule(&cur);
            q.blocked = false;
            self.quick_limit = Some(q);
        }
        if let Some(r) = update {
            let prev = cur.blocked;
            self.commit_rule(r, prev);
        }
        if delete {
            let mut r = cur.clone();
            r.limit_down_kbps = None;
            r.limit_up_kbps = None;
            r.blocked = false;
            r.exempt = false;
            r.schedule = None;
            self.commit_rule(r, cur.blocked);
            self.rules_sel = None;
        }
    }

    // -----------------------------------------------------------
}
