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
            ui.label(RichText::new("Every open TCP and UDP socket, by process.").color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                search_box(ui, &mut self.conn_search, "Filter by app, address, port or state", 260.0);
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
        let rows: Vec<&ConnView> = all
            .iter()
            .filter(|c| {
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
                ("Local", 0.26),
                ("Remote host", 0.41),
                ("State", 0.72),
                ("PID", 0.82),
                ("Endpoint", 0.89),
            ];
            let h = (ui.available_height() - 8.0).max(160.0);
            table(ui, "conn-table", &cols, rows.len(), 32.0, h, "No connection matches the filter.", |ui, i, rect, x| {
                let c = rows[i];
                let tile = egui::Rect::from_center_size(egui::pos2(x(0) + 8.0, rect.center().y), Vec2::splat(16.0));
                match icons_.get(&c.exe).cloned().flatten() {
                    Some(t) => {
                        ui.painter().image(t.id(), tile, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => icons::paint(ui.painter(), "sys", tile, pal().muted, 2.0),
                }
                cell(ui, x(0) + 24.0, rect, x(1) - x(0) - 32.0, c.name.clone(), pal().text, 13.0);
                cell(ui, x(1), rect, 56.0, if c.row.tcp { "TCP" } else { "UDP" }, if c.row.tcp { tone("blue") } else { tone("teal") }, 12.5);
                cell(ui, x(2), rect, x(3) - x(2) - 8.0, endpoint(&c.row.local), pal().text, 12.5);
                super::apps_page::remote_cell(ui.painter(), egui::pos2(x(3), rect.center().y), c.row.remote.as_ref(), x(4) - x(3) - 8.0);
                let st_col = match c.row.state {
                    "Established" => ok_text(),
                    "" | "Listen" => pal().muted,
                    _ => warn_text(),
                };
                cell(ui, x(4), rect, x(5) - x(4) - 8.0, conn_state_label(c.row.state), st_col, 12.5);
                cell(ui, x(5), rect, x(6) - x(5) - 6.0, c.row.pid.to_string(), pal().muted, 12.5);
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
            });
        });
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
