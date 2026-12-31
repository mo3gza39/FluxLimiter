use crate::apps_page::{content_frame, search_box};
use crate::*;
use super::*;

impl FluxApp {
    // Connections
    // -----------------------------------------------------------
    pub(crate) fn connections_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_connections(&ctx);
        let mut export_fmt: Option<&str> = None;
        page_head(ui, "conn", "teal", "Connections", |ui| {
            if let Some(i) = segmented(ui, &["By app", "Flat list"], if self.conn_grouped { 0 } else { 1 }, false) {
                self.conn_grouped = i == 0;
            }
            ui.add_space(6.0);
            let proto_labels = ["All protocols", "TCP", "UDP"];
            egui::ComboBox::from_id_salt("conn-proto")
                .width(108.0)
                .selected_text(proto_labels[self.conn_proto as usize % 3])
                .show_ui(ui, |ui| {
                    for (idx, lbl) in proto_labels.iter().enumerate() {
                        ui.selectable_value(&mut self.conn_proto, idx as u8, *lbl);
                    }
                });
            let state_labels = ["All states", "Established", "Listening"];
            egui::ComboBox::from_id_salt("conn-state")
                .width(112.0)
                .selected_text(state_labels[self.conn_state as usize % 3])
                .show_ui(ui, |ui| {
                    for (idx, lbl) in state_labels.iter().enumerate() {
                        ui.selectable_value(&mut self.conn_state, idx as u8, *lbl);
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                search_box(ui, &mut self.conn_search, "Filter by app, address or port", 220.0);
                ui.add_space(6.0);
                if cbutton(ui, "Export JSON", false, false).clicked() {
                    export_fmt = Some("json");
                }
                if cbutton(ui, "Export CSV", false, false).clicked() {
                    export_fmt = Some("csv");
                }
            });
        });
        let Some((stamp, all)) = self.conn_cache.take() else {
            content_frame(ui, |ui| {
                ui.label(RichText::new("Reading the connection table\u{2026}").color(pal().muted));
            });
            return;
        };
        let q = self.conn_search.to_lowercase();
        let proto_filter = self.conn_proto;
        let state_filter = self.conn_state;
        let rows: Vec<&ConnView> = all
            .iter()
            .filter(|c| {
                if proto_filter == 1 && !c.row.tcp {
                    return false;
                }
                if proto_filter == 2 && c.row.tcp {
                    return false;
                }
                if state_filter == 1 && c.row.state != "Established" {
                    return false;
                }
                if state_filter == 2 && c.row.state != "Listen" {
                    return false;
                }
                q.is_empty()
                    || c.name.to_lowercase().contains(&q)
                    || endpoint(&c.row.local).contains(&q)
                    || c.row.remote.as_ref().map(|r| endpoint(r).contains(&q)).unwrap_or(false)
                    || super::apps_page::remote_text(c.row.remote.as_ref()).0.to_lowercase().contains(&q)
                    || conn_state_label(c.row.state).to_lowercase().contains(&q)
                    || (if c.row.tcp { "tcp" } else { "udp" }).contains(&q)
                    || c.row.pid.to_string() == q
            })
            .collect();
        if let Some(ext) = export_fmt {
            let export_rows: Vec<fluxlimiter::export::ExportConnRow> = rows
                .iter()
                .map(|c| fluxlimiter::export::ExportConnRow {
                    app: c.name.clone(),
                    exe: c.exe.clone(),
                    protocol: if c.row.tcp { "TCP" } else { "UDP" }.to_string(),
                    local: endpoint(&c.row.local),
                    remote: c.row.remote.as_ref().map(endpoint).unwrap_or_default(),
                    state: conn_state_label(c.row.state).to_string(),
                    pid: c.row.pid,
                })
                .collect();
            let content = if ext == "json" {
                fluxlimiter::export::connections_to_json(&export_rows)
            } else {
                fluxlimiter::export::connections_to_csv(&export_rows)
            };
            let msg = match fluxlimiter::export::write_export("connections", ext, &content) {
                Ok(p) => format!(
                    "Exported {}",
                    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
                ),
                Err(e) => format!("Export failed: {e}"),
            };
            self.export_note = Some((Instant::now(), msg));
        }
        let tcp = all.iter().filter(|c| c.row.tcp).count();
        let est = all.iter().filter(|c| c.row.state == "Established").count();
        let lis = all.iter().filter(|c| c.row.state == "Listen").count();
        let mut icons_: std::collections::HashMap<String, Option<egui::TextureHandle>> = std::collections::HashMap::new();
        for c in &rows {
            if !icons_.contains_key(&c.exe) {
                let t = self.app_icon(ui.ctx(), &c.exe);
                icons_.insert(c.exe.clone(), t);
            }
        }
        let blocked_eps: Vec<fluxlimiter::rules::EndpointRule> = self.rules.endpoint_blocks().to_vec();
        let mut block_ep: Option<fluxlimiter::rules::EndpointRule> = None;
        let mut unblock_ep: Option<fluxlimiter::rules::EndpointRule> = None;
        let mut jump_to_app: Option<String> = None;
        let mut toggle_group: Option<String> = None;

        // Build display list: either grouped by app (with collapsible group headers) or flat.
        enum ConnItem<'a> {
            Group { key: String, name: String, exe: String, count: usize, collapsed: bool },
            Row(&'a ConnView),
        }
        let items: Vec<ConnItem<'_>> = if self.conn_grouped {
            let mut groups: std::collections::BTreeMap<String, (String, String, Vec<&ConnView>)> = std::collections::BTreeMap::new();
            for &c in &rows {
                let gkey = if c.exe.is_empty() { c.name.to_lowercase() } else { c.exe.to_lowercase() };
                groups
                    .entry(gkey)
                    .or_insert_with(|| (c.name.clone(), c.exe.clone(), Vec::new()))
                    .2
                    .push(c);
            }
            let mut ordered: Vec<(String, String, String, Vec<&ConnView>)> = groups
                .into_iter()
                .map(|(k, (n, e, v))| (k, n, e, v))
                .collect();
            ordered.sort_by(|a, b| b.3.len().cmp(&a.3.len()).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
            let mut out = Vec::with_capacity(rows.len() + ordered.len());
            for (gkey, name, exe, list) in ordered {
                let collapsed = self.conn_collapsed.contains(&gkey);
                out.push(ConnItem::Group {
                    key: gkey,
                    name,
                    exe,
                    count: list.len(),
                    collapsed,
                });
                if !collapsed {
                    for c in list {
                        out.push(ConnItem::Row(c));
                    }
                }
            }
            out
        } else {
            rows.iter().copied().map(ConnItem::Row).collect()
        };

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
            ui.columns(4, |c| {
                kpi_card(&mut c[0], "TCP", &tcp.to_string(), tone("blue"), "reliable links: web, downloads, chat");
                kpi_card(&mut c[1], "UDP", &(all.len() - tcp).to_string(), tone("teal"), "fast, no-handshake: games, calls, DNS");
                kpi_card(&mut c[2], "Established", &est.to_string(), ok_text(), "open right now and talking");
                kpi_card(&mut c[3], "Listening", &lis.to_string(), pal().text, "waiting for others to connect in");
            });
            if !blocked_eps.is_empty() {
                ui.add_space(10.0);
                group(ui, &format!("Blocked endpoints ({})", blocked_eps.len()), |ui| {
                    for ep in &blocked_eps {
                        let sub = if ep.label.is_empty() {
                            "Blocked in Windows Firewall".to_string()
                        } else {
                            format!("Blocked in Windows Firewall \u{00b7} {}", ep.label)
                        };
                        setrow(ui, &ep.display(), &sub, |ui| {
                            if cbutton(ui, "Unblock", false, true).clicked() {
                                unblock_ep = Some(ep.clone());
                            }
                        });
                    }
                });
            }
            ui.add_space(12.0);
            let cols = [
                ("Application", 0.0),
                ("Protocol", 0.19),
                ("Local", 0.27),
                ("Remote host", 0.42),
                ("State", 0.72),
                ("PID", 0.82),
                ("Endpoint", 0.89),
            ];
            let h = (ui.available_height() - 64.0).max(160.0);
            table(ui, "conn-table", &cols, items.len(), 32.0, h, "No connection matches the filter.", |ui, i, rect, x| {
                match &items[i] {
                    ConnItem::Group { key, name, exe, count, collapsed } => {
                        ui.painter().rect_filled(rect, 0.0, pal().card_inner);
                        let resp = ui.interact(rect, ui.id().with(("conn-grp", key)), egui::Sense::click());
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            toggle_group = Some(key.clone());
                        }
                        let c = egui::pos2(x(0) + 5.0, rect.center().y);
                        let pts = if *collapsed {
                            vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x + 2.0, c.y), egui::pos2(c.x - 2.0, c.y + 4.0)]
                        } else {
                            vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 4.0, c.y - 2.0)]
                        };
                        ui.painter().add(egui::Shape::line(pts, Stroke::new(1.6_f32, pal().muted)));
                        let tile = egui::Rect::from_center_size(egui::pos2(x(0) + 24.0, rect.center().y), Vec2::splat(16.0));
                        match icons_.get(exe).cloned().flatten() {
                            Some(t) => {
                                ui.painter().image(t.id(), tile, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            None => icons::paint(ui.painter(), "sys", tile, pal().muted, 2.0),
                        }
                        cell(ui, x(0) + 38.0, rect, x(2) - x(0) - 44.0, name.clone(), pal().text, 13.0);
                        let badge = format!("{} {}", count, if *count == 1 { "connection" } else { "connections" });
                        cell_pill(ui, x(2), rect, &badge, pal().bar_track, pal().muted);
                    }
                    ConnItem::Row(c) => {
                        let row_resp = ui.interact(
                            egui::Rect::from_min_max(rect.min, egui::pos2(x(6) - 4.0, rect.max.y)),
                            ui.id().with(("conn-row", i)),
                            egui::Sense::click(),
                        );
                        if row_resp.double_clicked() {
                            let target = if !c.exe.is_empty() {
                                c.exe.clone()
                            } else if c.name == "System" {
                                "System".to_string()
                            } else {
                                format!("name:{}", c.name)
                            };
                            jump_to_app = Some(target);
                        }
                        let indent = if self.conn_grouped { 16.0 } else { 0.0 };
                        let tile = egui::Rect::from_center_size(egui::pos2(x(0) + indent + 8.0, rect.center().y), Vec2::splat(16.0));
                        match icons_.get(&c.exe).cloned().flatten() {
                            Some(t) => {
                                ui.painter().image(t.id(), tile, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            None => icons::paint(ui.painter(), "sys", tile, pal().muted, 2.0),
                        }
                        cell(ui, x(0) + indent + 24.0, rect, x(1) - x(0) - indent - 30.0, c.name.clone(), pal().text, 12.5);
                        let proto_txt = if c.row.tcp { "TCP" } else { "UDP" };
                        cell(ui, x(1), rect, 32.0, proto_txt, if c.row.tcp { tone("blue") } else { tone("teal") }, 12.5);
                        let is_v6 = c.row.local.0.is_ipv6() || c.row.remote.map(|r| r.0.is_ipv6()).unwrap_or(false);
                        if is_v6 {
                            cell_pill(ui, x(1) + 34.0, rect, "v6", pal().bar_track, pal().muted);
                        }
                        cell(ui, x(2), rect, x(3) - x(2) - 8.0, endpoint(&c.row.local), pal().text, 12.0);
                        super::apps_page::remote_cell(ui.painter(), egui::pos2(x(3), rect.center().y), c.row.remote.as_ref(), x(4) - x(3) - 8.0);
                        let st_col = match c.row.state {
                            "Established" => ok_text(),
                            "" | "Listen" => pal().muted,
                            _ => warn_text(),
                        };
                        cell(ui, x(4), rect, x(5) - x(4) - 8.0, conn_state_label(c.row.state), st_col, 12.5);
                        cell(ui, x(5), rect, x(6) - x(5) - 6.0, c.row.pid.to_string(), pal().muted, 12.0);
                        if let Some((ip, port)) = c.row.remote {
                            if !ip.is_unspecified() {
                                let ip_s = ip.to_string();
                                let is_blk = self.rules.is_endpoint_blocked(&ip_s, Some(port), Some(c.row.tcp));
                                let btn_rect = egui::Rect::from_min_size(
                                    egui::pos2(x(6), rect.center().y - 11.0),
                                    Vec2::new((rect.max.x - x(6) - 6.0).max(68.0), 22.0),
                                );
                                let resp = ui.put(
                                    btn_rect,
                                    egui::Button::new(
                                        RichText::new(if is_blk { "Unblock" } else { "Block" })
                                            .size(11.5)
                                            .color(if is_blk { danger_text() } else { pal().text }),
                                    )
                                    .fill(if is_blk { danger_bg() } else { pal().card_inner })
                                    .stroke(Stroke::new(1.0_f32, pal().border))
                                    .rounding(4.0),
                                );
                                if resp.clicked() {
                                    let ep = fluxlimiter::rules::EndpointRule {
                                        remote_ip: ip_s,
                                        remote_port: Some(port),
                                        tcp: Some(c.row.tcp),
                                        label: c.name.clone(),
                                    };
                                    if is_blk {
                                        unblock_ep = Some(ep);
                                    } else {
                                        block_ep = Some(ep);
                                    }
                                }
                            }
                        }
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} connections shown", rows.len())).size(11.5).color(pal().muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new("Double-click a connection to show its app").size(11.5).color(muted2()));
                });
            });
        });
        if let Some(gkey) = toggle_group {
            if !self.conn_collapsed.remove(&gkey) {
                self.conn_collapsed.insert(gkey);
            }
        }
        if let Some(target) = jump_to_app {
            self.search.clear();
            self.selected_app = Some(target);
            self.detail_open = true;
            let now = ui.ctx().input(|i| i.time);
            self.navigate(NavTarget::Page(Page::Applications), now);
        }
        if let Some(ep) = block_ep {
            self.rules.add_endpoint_block(ep.clone());
            self.queue_endpoint_firewall(ep.remote_ip, ep.remote_port, ep.tcp, true);
        }
        if let Some(ep) = unblock_ep {
            self.rules.remove_endpoint_block(&ep.key());
            self.queue_endpoint_firewall(ep.remote_ip, ep.remote_port, ep.tcp, false);
        }
        self.conn_cache = Some((stamp, all));
    }

    // -----------------------------------------------------------
}
