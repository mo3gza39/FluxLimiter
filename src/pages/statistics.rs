use crate::apps_page::content_frame;
use crate::*;
use super::*;

fn top_apps(ui: &mut egui::Ui, entries: &[(String, String, u64, u64)], limit: usize) {
    let total: u64 = entries.iter().map(|e| e.2 + e.3).sum::<u64>().max(1);
    let mut list: Vec<_> = entries.to_vec();
    list.sort_by(|a, b| (b.2 + b.3).cmp(&(a.2 + a.3)));
    let peak = list.first().map(|e| e.2 + e.3).unwrap_or(1).max(1);
    if list.is_empty() {
        ui.label(RichText::new("No per-app usage recorded for this period yet; it builds up while the measurement engine runs.").color(pal().muted).size(12.5));
        return;
    }
    let shown = list.len().min(limit);
    let rest: u64 = list.iter().skip(limit).map(|e| e.2 + e.3).sum();
    let mut rows: Vec<(String, u64)> = list.iter().take(shown).map(|e| (e.1.clone(), e.2 + e.3)).collect();
    if rest > 0 {
        rows.push((format!("Other ({} apps)", list.len() - shown), rest));
    }
    for (name, v) in rows {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
        let w = r.width();
        cell(ui, r.min.x, r, 160.0, name, pal().text, 13.0);
        let bar = egui::Rect::from_min_max(egui::pos2(r.min.x + 176.0, r.center().y - 7.0), egui::pos2(r.max.x - 136.0, r.center().y + 7.0));
        ui.painter().rect_filled(bar, egui::Rounding { nw: 0.0, sw: 0.0, ne: 4.0, se: 4.0 }, pal().row_line);
        let fw = bar.width() * (v as f32 / peak as f32).min(1.0);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(bar.min, Vec2::new(fw.max(2.0), bar.height())),
            egui::Rounding { nw: 0.0, sw: 0.0, ne: 4.0, se: 4.0 },
            chart_down(),
        );
        ui.painter().text(egui::pos2(r.min.x + w - 56.0, r.center().y), egui::Align2::RIGHT_CENTER, format_bytes(v), egui::FontId::proportional(13.0), pal().text);
        ui.painter().text(
            egui::pos2(r.max.x, r.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{}%", (v as f64 * 100.0 / total as f64).round()),
            egui::FontId::proportional(12.5),
            pal().muted,
        );
    }
}

/// Days in a calendar month (Gregorian leap years).
fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The quota card's network switch: Wi-Fi icon, the
/// network's name and a chevron, at button height.
fn net_picker_button(ui: &mut egui::Ui, name: &str) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let tw = ui.ctx().fonts(|f| f.layout_no_wrap(name.to_string(), font.clone(), Color32::WHITE).size().x);
    let w = (tw + 60.0).clamp(130.0, 260.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Show the quota for another network");
    let p = ui.painter();
    p.rect_filled(r, 6.0, if resp.hovered() { pal().tile } else { pal().card_inner });
    p.rect_stroke(r, 6.0, Stroke::new(1.0_f32, ctrlb()));
    icons::paint(p, "wifi", egui::Rect::from_center_size(egui::pos2(r.min.x + 16.0, r.center().y), Vec2::splat(15.0)), tone("blue"), 2.0);
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font, pal().text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w - 56.0);
    let g = ui.ctx().fonts(|f| f.layout_job(job));
    p.galley(egui::pos2(r.min.x + 30.0, r.center().y - g.size().y / 2.0), g, pal().text);
    let c = egui::pos2(r.max.x - 13.0, r.center().y);
    p.add(egui::Shape::line(vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 4.0, c.y - 2.0)], Stroke::new(1.6_f32, pal().muted)));
    resp
}

impl FluxApp {
    // -----------------------------------------------------------
    // Statistics
    // -----------------------------------------------------------
    pub(crate) fn statistics_page(&mut self, ui: &mut egui::Ui) {
        // Period: the whole calendar month (default, every day
        // of it on the chart, future days empty), or the last
        // 7 / 30 days.
        let cur = match self.stats_days {
            7 => 1,
            30 => 2,
            _ => 0,
        };
        let mut export_fmt: Option<&str> = None;
        page_head(ui, "stats", "yellow", "Statistics", |ui| {
            ui.label(RichText::new("Traffic history and the apps behind it.").color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(i) = segmented(ui, &["This month", "7 days", "30 days"], cur, false) {
                    self.stats_days = [0, 7, 30][i];
                    self.stats_selected_day = None;
                }
                ui.add_space(8.0);
                if cbutton(ui, "Export JSON", false, false).clicked() {
                    export_fmt = Some("json");
                }
                if cbutton(ui, "Export CSV", false, false).clicked() {
                    export_fmt = Some("csv");
                }
            });
        });
        let today_n = self.stats.last_days(1).first().map(|d| d.0.clone()).unwrap_or_default();
        let (days, n, pn) = match cur {
            1 => (self.stats.last_days(7), 7usize, "Last 7 days".to_string()),
            2 => (self.stats.last_days(30), 30, "Last 30 days".to_string()),
            _ => {
                let dom: usize = today_n.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
                let mut days = self.stats.last_days(dom);
                let (y, m): (i32, u32) = (
                    today_n.get(0..4).and_then(|v| v.parse().ok()).unwrap_or(2000),
                    today_n.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(1),
                );
                for d in dom + 1..=days_in_month(y, m) as usize {
                    days.push((format!("{y:04}-{m:02}-{d:02}"), 0, 0));
                }
                (days, dom, "This month".to_string())
            }
        };
        let sel_day = self.stats_selected_day.filter(|&i| i < days.len());
        let sel_date = sel_day.map(|i| days[i].0.clone());
        let sd: u64 = days.iter().map(|d| d.1).sum();
        let su: u64 = days.iter().map(|d| d.2).sum();
        let peak = days.iter().max_by_key(|d| d.1 + d.2).cloned();
        let (md, mu) = self.stats.current_month();
        let apps = if let Some(ref date) = sel_date {
            self.stats.apps_on(date)
        } else if cur == 0 {
            self.stats.apps_current_month()
        } else {
            self.stats.apps_last_days(n as i64)
        };
        // The monthly quota (what the Monthly Usage page used to
        // show): used / left / cap of the current cycle.
        // Which network the quota card counts: the connected
        // one by default, any network the user picks, or all.
        let cycle_from = self.cycle_start().unwrap_or_default();
        let per_net = self.net_usage.totals_since(&cycle_from);
        if let Some(ext) = export_fmt {
            let content = if ext == "json" {
                fluxlimiter::export::stats_to_json(&pn, &days, &apps, &per_net)
            } else {
                fluxlimiter::export::stats_to_csv(&pn, &days, &apps, &per_net)
            };
            let msg = match fluxlimiter::export::write_export("statistics", ext, &content) {
                Ok(p) => format!(
                    "Exported {}",
                    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
                ),
                Err(e) => format!("Export failed: {e}"),
            };
            self.export_note = Some((Instant::now(), msg));
        }
        let connected = self.net_info.lock().ok().and_then(|g| g.clone()).filter(|n| n.1).map(|n| n.0);
        let shown_net: Option<String> = match self.quota_net.as_str() {
            "*" => None,
            "" => connected.clone(),
            n => Some(n.to_string()),
        };
        let used = match &shown_net {
            Some(n) => per_net.iter().find(|(k, _)| k == n).map(|(_, b)| *b).unwrap_or(0),
            None => self.cycle_month_total(),
        };
        let mut pick_net: Option<String> = None;
        let quota = (self.monthly_limit_gb * 1024.0 * 1024.0 * 1024.0) as u64;
        let frac = if quota > 0 { used as f64 / quota as f64 } else { 0.0 };
        let next_reset = self.next_reset();
        let mut edit = false;
        egui::ScrollArea::vertical().id_salt("stats-scroll").show(ui, |ui| {
            content_frame(ui, |ui| {
                if let Some((at, ref msg)) = self.export_note {
                    if at.elapsed() < std::time::Duration::from_secs(8) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(msg).color(ok_text()).size(12.5));
                            if cbutton(ui, "Open exports folder", false, false).clicked() {
                                fluxlimiter::shell_actions::open_folder(&fluxlimiter::export::exports_dir());
                            }
                        });
                        ui.add_space(6.0);
                    }
                }
                let (st, fill, fg) = if frac >= 1.0 {
                    ("Over limit", danger_bg(), danger_text())
                } else if frac >= 0.8 {
                    ("Near limit", warn_bg(), warn_text())
                } else {
                    ("On track", pal().tile_green.0, ok_text())
                };
                titled_card(
                    ui,
                    "Monthly quota",
                    |ui| {
                        pill(ui, st, fill, fg);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if cbutton(ui, "Edit quota\u{2026}", false, false).clicked() {
                                edit = true;
                            }
                            ui.add_space(8.0);
                            let label = shown_net.clone().unwrap_or_else(|| "All networks".to_string());
                            let resp = net_picker_button(ui, &label);
                            let pid = ui.id().with("quota-net-pop");
                            if resp.clicked() {
                                ui.memory_mut(|m| m.toggle_popup(pid));
                            }
                            egui::popup::popup_above_or_below_widget(ui, pid, &resp, egui::AboveOrBelow::Below, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                                ui.set_min_width(260.0);
                                menu_item_style(ui);
                                ui.label(RichText::new("Network \u{00b7} this cycle").size(11.5).color(pal().muted));
                                ui.add_space(2.0);
                                let total = self.cycle_month_total();
                                if menu_row_i(ui, "all", "blue", "All networks", &format_bytes(total), false, true) {
                                    pick_net = Some("*".to_string());
                                }
                                menu_divider(ui);
                                if per_net.is_empty() {
                                    menu_row_k(ui, "", "No network usage yet", "", false, false);
                                }
                                for (n, b) in &per_net {
                                    let on_now = connected.as_deref() == Some(n.as_str());
                                    let text = if on_now { format!("{n}  \u{00b7}  connected") } else { n.clone() };
                                    if menu_row_i(ui, "wifi", if on_now { "green" } else { "muted" }, &text, &format_bytes(*b), false, true) {
                                        // The connected network is the default:
                                        // picking it follows whatever is connected.
                                        pick_net = Some(if on_now { String::new() } else { n.clone() });
                                    }
                                }
                            });
                        });
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            let fact = |ui: &mut egui::Ui, label: &str, value: String| {
                                ui.label(RichText::new(label).size(12.5).color(pal().muted));
                                ui.label(RichText::new(value).size(13.5).strong().color(pal().text));
                                ui.add_space(18.0);
                            };
                            fact(ui, "Used", format!("{} ({}%)", format_bytes(used), (frac * 100.0).round()));
                            fact(ui, "Left", format_bytes(quota.saturating_sub(used)));
                            fact(ui, "Cap", quota_label(self.monthly_limit_gb));
                            fact(ui, "Resets", next_reset.clone());
                            fact(ui, "Cycle starts on day", self.cycle_day.to_string());
                        });
                        ui.add_space(8.0);
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), egui::Sense::hover());
                        ui.painter().rect_filled(r, 4.0, pal().bar_track);
                        let bar_col = if frac >= 1.0 { tone("red") } else if frac >= 0.8 { tone("orange") } else { tone("blue") };
                        if frac > 0.0 {
                            ui.painter().rect_filled(egui::Rect::from_min_size(r.min, Vec2::new((r.width() * frac.min(1.0) as f32).max(8.0), 8.0)), 4.0, bar_col);
                        }
                    },
                );
                ui.add_space(12.0);
                ui.columns(4, |c| {
                    kpi_card(&mut c[0], "Downloaded", &format_bytes(sd), pal().text, &pn);
                    kpi_card(&mut c[1], "Uploaded", &format_bytes(su), pal().text, &pn);
                    let avg = (sd + su) / n.max(1) as u64;
                    let peak_s = peak.as_ref().map(|p| format!("Peak: {} \u{00b7} {}", p.0, format_bytes(p.1 + p.2))).unwrap_or_default();
                    kpi_card(&mut c[2], "Daily average", &format_bytes(avg), pal().text, &peak_s);
                    if cur == 0 {
                        // Month view: the totals above already are
                        // this month, so the fourth card projects it.
                        let proj = (sd + su) / n.max(1) as u64 * days.len() as u64;
                        kpi_card(&mut c[3], "Projected month", &format_bytes(proj), pal().text, "at this month's daily pace");
                    } else {
                        kpi_card(&mut c[3], "This month", &format_bytes(md + mu), pal().text, &format!("of {}", quota_label(self.monthly_limit_gb)));
                    }
                });
                ui.add_space(12.0);
                let mut clicked_day: Option<usize> = None;
                let mut clear_day = false;
                titled_card(ui, "Daily usage", chart_legend, |ui| {
                    clicked_day = daily_chart(ui, &days, 220.0, sel_day);
                });
                ui.add_space(12.0);
                let apps_title = match &sel_date {
                    Some(d) => format!("Top applications \u{00b7} {d}"),
                    None => format!("Top applications \u{00b7} {pn}"),
                };
                titled_card(
                    ui,
                    &apps_title,
                    |ui| {
                        if sel_date.is_some() {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if cbutton(ui, "Show all days", false, false).clicked() {
                                    clear_day = true;
                                }
                            });
                        }
                    },
                    |ui| top_apps(ui, &apps, 8),
                );
                if clear_day {
                    self.stats_selected_day = None;
                } else if let Some(idx) = clicked_day {
                    self.stats_selected_day = if self.stats_selected_day == Some(idx) {
                        None
                    } else {
                        Some(idx)
                    };
                }
            });
        });
        if edit {
            self.open_monthly_edit();
        }
        if let Some(n) = pick_net {
            self.quota_net = n;
        }
    }

    // -----------------------------------------------------------
}
