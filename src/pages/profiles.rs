use crate::apps_page::content_frame;
use crate::*;
use super::*;

impl FluxApp {
    // Profiles
    // -----------------------------------------------------------
    pub(crate) fn profiles_page(&mut self, ui: &mut egui::Ui) {
        let active = self.rules.active_profile();
        page_head(ui, "prof", "purple", "Profiles", |ui| {
            ui.label(RichText::new("A profile is a set of limits and blocks you can switch in one click.").color(pal().muted));
        });
        let cur = self.prof_sel.unwrap_or(active);
        let mut pick = None;
        let mut activate = false;
        let rules = self.rules.profile_rules(cur);
        let (n_lim, n_blk) = self.rules.counts(cur);
        split(
            ui,
            340.0,
            |ui| {
                for id in ProfileId::ALL {
                    let resp = side_item(ui, id == cur, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 8.0, profile_accent(id).0);
                            icons::paint(ui.painter(), profile_icon(id).0, r.shrink(8.0), Color32::WHITE, 1.8);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(id.label()).strong().color(pal().text));
                                    if id == active {
                                        pill(ui, "Active", pal().tile_green.0, ok_text());
                                    }
                                });
                                ui.add(egui::Label::new(RichText::new(id.tagline()).size(12.0).color(pal().muted)).truncate());
                            });
                        });
                    });
                    if resp.clicked() {
                        pick = Some(id);
                    }
                }
            },
            |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(48.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 10.0, profile_accent(cur).0);
                    icons::paint(ui.painter(), profile_icon(cur).0, r.shrink(11.0), Color32::WHITE, 2.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(cur.label()).size(20.0).strong().color(pal().text));
                        ui.label(RichText::new(cur.tagline()).color(pal().muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if cur == active {
                            let _ = ui.add(
                                egui::Button::new(RichText::new("Active now").color(ok_text()).strong())
                                    .fill(pal().tile_green.0)
                                    .stroke(Stroke::NONE)
                                    .rounding(6.0)
                                    .min_size(Vec2::new(0.0, 34.0)),
                            );
                        } else if cbutton(ui, "Activate", true, false).clicked() {
                            activate = true;
                        }
                    });
                });
                let auto_on = self.rules.auto_profiles().enabled && self.rules.auto_profiles().has_any_rule();
                ui.columns(3, |c| {
                    kpi_card(&mut c[0], "Limits", &n_lim.to_string(), pal().text, "apps with a speed limit");
                    kpi_card(&mut c[1], "Blocks", &n_blk.to_string(), pal().text, "apps blocked in the firewall");
                    kpi_card(
                        &mut c[2],
                        "Switching",
                        if auto_on { "Auto" } else { "Manual" },
                        if auto_on { ok_text() } else { pal().text },
                        if auto_on {
                            "by network / metered state"
                        } else {
                            "from here, the sidebar or the Profiles menu"
                        },
                    );
                });
                if cur == ProfileId::Unrestricted {
                    info_box(ui, "Unrestricted is the no-limits mode: activating it clears its own set, so it never holds rules.");
                } else {
                    let cap = self.rules.default_cap(cur);
                    let presets: &[(&str, Option<u32>)] = &[
                        ("Unlimited", None),
                        ("64 KB/s", Some(64)),
                        ("128 KB/s", Some(128)),
                        ("256 KB/s", Some(256)),
                        ("512 KB/s", Some(512)),
                        ("1 MB/s", Some(1024)),
                        ("2 MB/s", Some(2048)),
                        ("5 MB/s", Some(5120)),
                    ];
                    let mut new_cap = cap;
                    let mut exempt_pick: Option<(String, String)> = None;
                    group(ui, "Default cap for unlisted apps", |ui| {
                        setrow(
                            ui,
                            "Download / Upload default cap",
                            "Applied automatically to any active app without its own rule (except Windows/Defender and Exempt apps).",
                            |ui| {
                                egui::ComboBox::from_id_salt(("prof-def-up", cur.id()))
                                    .width(105.0)
                                    .selected_text(limit_label(new_cap.up_kbps))
                                    .show_ui(ui, |ui| {
                                        for &(lbl, val) in presets {
                                            ui.selectable_value(&mut new_cap.up_kbps, val, lbl);
                                        }
                                    });
                                ui.label(RichText::new("/").color(pal().muted));
                                egui::ComboBox::from_id_salt(("prof-def-down", cur.id()))
                                    .width(105.0)
                                    .selected_text(limit_label(new_cap.down_kbps))
                                    .show_ui(ui, |ui| {
                                        for &(lbl, val) in presets {
                                            ui.selectable_value(&mut new_cap.down_kbps, val, lbl);
                                        }
                                    });
                            },
                        );
                        setrow(
                            ui,
                            "Allowlist (Exempt apps)",
                            "Exempt your game or meeting app so it stays wide open even when a default cap is active.",
                            |ui| {
                                egui::ComboBox::from_id_salt(("prof-exempt-add", cur.id()))
                                    .width(190.0)
                                    .selected_text("Exempt an active app\u{2026}")
                                    .show_ui(ui, |ui| {
                                        for a in &self.snap.apps {
                                            if a.exe_path.is_empty() || a.exe_path.eq_ignore_ascii_case("System") {
                                                continue;
                                            }
                                            if ui.selectable_label(false, &a.name).clicked() {
                                                exempt_pick = Some((a.exe_path.clone(), a.name.clone()));
                                            }
                                        }
                                    });
                            },
                        );
                    });
                    if new_cap != cap {
                        self.rules.set_default_cap(cur, new_cap);
                    }
                    if let Some((exe, name)) = exempt_pick {
                        let mut r = self.rules.get_in_profile(cur, &exe, &name);
                        r.exempt = true;
                        r.limit_down_kbps = None;
                        r.limit_up_kbps = None;
                        self.rules.set_in_profile(cur, r);
                    }
                }
                let cols = [("Application", 0.0), ("Limit In", 0.45), ("Limit Out", 0.62), ("Access", 0.80)];
                ui.label(RichText::new(format!("Rules in this profile \u{00b7} {}", rules.len())).strong().color(pal().text));
                let rules_c = rules.clone();
                table(ui, "prof-rules", &cols, rules_c.len(), 40.0, 260.0, "No rules in this profile.", |ui, i, rect, x| {
                    let r = &rules_c[i];
                    cell(ui, x(0), rect, x(1) - x(0) - 8.0, r.name.clone(), pal().text, 13.0);
                    for (k, v) in [(1usize, r.limit_down_kbps), (2usize, r.limit_up_kbps)] {
                        let (t, c) = if r.exempt {
                            ("Exempt".to_string(), ok_text())
                        } else {
                            match v {
                                Some(_) => (limit_label(v), warn_text()),
                                None => ("\u{2014}".to_string(), muted2()),
                            }
                        };
                        cell(ui, x(k), rect, 120.0, t, c, 13.0);
                    }
                    if r.blocked {
                        cell_pill(ui, x(3), rect, "Block", danger_bg(), danger_text());
                    } else if r.exempt {
                        cell_pill(ui, x(3), rect, "Exempt", pal().tile_green.0, ok_text());
                    } else {
                        cell_pill(ui, x(3), rect, "Allow", pal().tile_green.0, ok_text());
                    }
                });

                // Network-aware auto-profile switching (global across profiles)
                let net_now = self.net_info.lock().ok().and_then(|g| g.clone());
                let metered_now = self.net_metered.load(std::sync::atomic::Ordering::Relaxed);
                let net_hint = match &net_now {
                    Some((name, true)) if metered_now => {
                        format!("Current network: {name} (Metered). Manual switches stay active until the network changes.")
                    }
                    Some((name, true)) => {
                        format!("Current network: {name}. Manual switches stay active until the network changes.")
                    }
                    _ => "Switches automatically when you connect to a matching Wi-Fi/wired network or a metered connection.".to_string(),
                };
                let mut auto_enabled = self.rules.auto_profiles().enabled;
                let prev_enabled = auto_enabled;
                let mut metered_pick = self.rules.auto_profiles().metered();
                let prev_metered = metered_pick;
                let existing_rules: Vec<(String, String)> = self
                    .rules
                    .auto_profiles()
                    .network_rules
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let mut add_rule: Option<(String, ProfileId)> = None;
                let mut remove_rule: Option<String> = None;

                group(ui, "Auto-switch by network", |ui| {
                    setrow(ui, "Enable automatic switching", &net_hint, |ui| {
                        Self::toggle_switch(ui, &mut auto_enabled);
                    });
                    setrow(
                        ui,
                        "On metered connections",
                        "Hotspots, cellular, or Wi-Fi marked Metered in Windows (specific network rules below take priority).",
                        |ui| {
                            let label = metered_pick.map(ProfileId::label).unwrap_or("None (keep current)");
                            egui::ComboBox::from_id_salt("auto-metered-prof")
                                .width(160.0)
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut metered_pick, None, "None (keep current)");
                                    for id in ProfileId::ALL {
                                        ui.selectable_value(&mut metered_pick, Some(id), id.label());
                                    }
                                });
                        },
                    );
                    setrow(
                        ui,
                        "Add network rule",
                        "Match an exact Wi-Fi SSID or Windows network name.",
                        |ui| {
                            if cbutton(ui, "Add", true, false).clicked() && !self.auto_net_input.trim().is_empty() {
                                add_rule = Some((self.auto_net_input.trim().to_string(), self.auto_net_prof));
                            }
                            egui::ComboBox::from_id_salt("auto-net-prof-pick")
                                .width(130.0)
                                .selected_text(self.auto_net_prof.label())
                                .show_ui(ui, |ui| {
                                    for id in ProfileId::ALL {
                                        ui.selectable_value(&mut self.auto_net_prof, id, id.label());
                                    }
                                });
                            if let Some((ref cur_net, true)) = net_now {
                                if cbutton(ui, "Use current", false, false).clicked() {
                                    self.auto_net_input = cur_net.clone();
                                }
                            }
                            ui.add(
                                egui::TextEdit::singleline(&mut self.auto_net_input)
                                    .hint_text("Wi-Fi SSID / network\u{2026}")
                                    .desired_width(150.0),
                            );
                        },
                    );
                    for (net_name, pid_str) in &existing_rules {
                        let target_lbl = ProfileId::from_id(pid_str)
                            .map(ProfileId::label)
                            .unwrap_or(pid_str.as_str());
                        setrow(ui, net_name, &format!("Switches to {target_lbl}"), |ui| {
                            if cbutton(ui, "Remove", false, true).clicked() {
                                remove_rule = Some(net_name.clone());
                            }
                        });
                    }
                });

                let mut auto_changed = false;
                if auto_enabled != prev_enabled {
                    self.rules.set_auto_profiles_enabled(auto_enabled);
                    auto_changed = true;
                }
                if metered_pick != prev_metered {
                    self.rules.set_metered_profile(metered_pick);
                    auto_changed = true;
                }
                if let Some((net_name, pid)) = add_rule {
                    self.rules.set_network_profile(&net_name, pid);
                    self.auto_net_input.clear();
                    auto_changed = true;
                }
                if let Some(net_name) = remove_rule {
                    self.rules.remove_network_profile(&net_name);
                    auto_changed = true;
                }
                if auto_changed {
                    self.maybe_auto_switch_profile(true);
                }
            },
        );
        if let Some(id) = pick {
            self.prof_sel = Some(id);
        }
        if activate {
            self.activate_profile(cur);
        }
    }

    // -----------------------------------------------------------
}
