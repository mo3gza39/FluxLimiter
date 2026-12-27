use crate::apps_page::{content_frame, search_box};
use crate::*;
use super::*;

impl FluxApp {
    // Firewall
    // -----------------------------------------------------------
    pub(crate) fn firewall_page(&mut self, ui: &mut egui::Ui) {
        page_head(ui, "fw", "green", "Firewall", |ui| {
            ui.label(RichText::new("Apps blocked through Windows Firewall rules.").color(pal().muted));
        });
        let mut blocked: Vec<Rule> = self.rules.all().into_iter().filter(|r| r.blocked).collect();
        blocked.sort_by_key(|a| a.name.to_lowercase());
        let states = self.fw_states.lock().map(|m| m.clone()).unwrap_or_default();
        let count = |s: FwState| blocked.iter().filter(|r| states.get(&r.exe_path) == Some(&s)).count();
        let (applied, pending, failed) = (count(FwState::Applied), count(FwState::Pending), count(FwState::Failed));
        let mut unblock: Option<Rule> = None;
        let mut icons_: Vec<Option<egui::TextureHandle>> = Vec::new();
        for r in &blocked {
            icons_.push(self.app_icon(ui.ctx(), &r.exe_path));
        }
        content_frame(ui, |ui| {
            ui.columns(4, |c| {
                kpi_card(&mut c[0], "Blocked apps", &blocked.len().to_string(), pal().text, "apps cut off from the internet");
                kpi_card(&mut c[1], "Rules applied", &applied.to_string(), ok_text(), "blocks Windows accepted this session");
                kpi_card(&mut c[2], "Applying", &pending.to_string(), pal().text, "blocks waiting for Windows");
                kpi_card(&mut c[3], "Failed", &failed.to_string(), if failed > 0 { danger_text() } else { pal().text }, "saved, but Windows didn't apply them");
            });
            ui.add_space(12.0);
            let cols = [("Application", 0.0), ("Path", 0.26), ("Firewall rule", 0.70), ("", 0.86)];
            let h = ui.available_height() - 8.0;
            table(ui, "fw-table", &cols, blocked.len(), 44.0, h, "No applications are blocked. Use Block on the Applications page.", |ui, i, rect, x| {
                let r = &blocked[i];
                let tile = egui::Rect::from_center_size(egui::pos2(x(0) + 9.0, rect.center().y), Vec2::splat(18.0));
                if let Some(t) = &icons_[i] {
                    ui.painter().image(t.id(), tile, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                cell(ui, x(0) + 26.0, rect, x(1) - x(0) - 34.0, r.name.clone(), pal().text, 13.0);
                cell(ui, x(1), rect, x(2) - x(1) - 8.0, private_path(&r.exe_path), pal().muted, 12.0);
                let (t, f, c) = match states.get(&r.exe_path) {
                    Some(FwState::Applied) => ("Rule active", pal().tile_green.0, ok_text()),
                    Some(FwState::Pending) => ("Applying\u{2026}", warn_bg(), warn_text()),
                    Some(FwState::Failed) => ("Failed", danger_bg(), danger_text()),
                    None => ("Blocked", danger_bg(), danger_text()),
                };
                cell_pill(ui, x(2), rect, t, f, c);
                let br = egui::Rect::from_min_size(egui::pos2(x(3), rect.center().y - 15.0), Vec2::new(84.0, 30.0));
                if ui.put(br, egui::Button::new("Unblock").rounding(6.0)).clicked() {
                    unblock = Some(r.clone());
                }
            });
        });
        if let Some(r) = unblock {
            let mut n = r.clone();
            n.blocked = false;
            self.commit_rule(n, true);
        }
    }

    // -----------------------------------------------------------
}
