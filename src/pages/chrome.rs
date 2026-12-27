use crate::*;
use super::*;

impl FluxApp {
    /// The menu bar: File / Rules / Profiles / View / Tools /
    /// Help, and the theme switch on the right.
    pub(crate) fn menubar(&mut self, ctx: &egui::Context) {
        // 40 px bar: the labels sit on its vertical centre, with
        // a hairline above (against the title bar) and below
        // (against the page).
        egui::TopBottomPanel::top("menubar")
            .exact_height(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(bar_col()))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let line = Stroke::new(1.0_f32, pal().row_line);
                let now = ctx.input(|i| i.time);
                let sel = self.selected_row_app().filter(|a| !a.exe_path.is_empty());
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // This PC's name, in a block as wide as the
                    // sidebar and as tall as the bar (the bar
                    // itself keeps its height).
                    let (pc, _) = ui.allocate_exact_size(Vec2::new(236.0, r.height()), egui::Sense::hover());
                    ui.painter().rect_filled(pc, 0.0, pal().sidebar);
                    ui.painter().vline(pc.max.x - 0.5, pc.y_range(), line);
                    icons::paint(ui.painter(), "pc", egui::Rect::from_center_size(egui::pos2(pc.min.x + 22.0, pc.center().y), Vec2::splat(16.0)), tone("blue"), 2.0);
                    let name = computer_name();
                    let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), egui::FontId::proportional(13.5), pal().text);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(pc.width() - 52.0);
                    let g = ui.ctx().fonts(|f| f.layout_job(job));
                    let gp = egui::pos2(pc.min.x + 40.0, pc.center().y - g.size().y / 2.0);
                    ui.painter().galley(gp + Vec2::new(0.4, 0.0), g.clone(), pal().text);
                    ui.painter().galley(gp, g, pal().text);
                    ui.interact(pc, ui.id().with("pc-name"), egui::Sense::hover()).on_hover_text(format!("This PC: {name}"));
                    ui.add_space(10.0);
                egui::menu::bar(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().button_padding = Vec2::new(11.0, 5.0);
                    ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
                    {
                        let v = ui.visuals_mut();
                        // Framed buttons so hover / open show a soft
                        // rounded box; idle ones stay bare.
                        v.button_frame = true;
                        v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        v.widgets.inactive.bg_stroke = Stroke::NONE;
                        v.widgets.inactive.fg_stroke.color = text2();
                        v.widgets.hovered.fg_stroke.color = pal().text;
                        v.widgets.hovered.weak_bg_fill = pal().nav_hov;
                        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ctrlb());
                        v.widgets.open.weak_bg_fill = pal().nav_sel;
                        v.widgets.open.bg_stroke = Stroke::new(1.0_f32, sel_border());
                        for w in [&mut v.widgets.hovered, &mut v.widgets.open, &mut v.widgets.active] {
                            w.rounding = egui::Rounding::same(6.0);
                        }
                    }
                    ui.menu_button("File", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(240.0);
                        if menu_row_k(ui, "", "Open data folder", "", false, true) {
                            fluxlimiter::shell_actions::open_folder(&self.data_dir);
                            ui.close_menu();
                        }
                        if self.snap.etw_error == Some(5) && menu_row_k(ui, "", "Restart as administrator", "", false, true) && fluxlimiter::shell_actions::relaunch_elevated() {
                            self.exit_now();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "Exit", "", false, true) {
                            self.quit(ctx);
                        }
                    });
                    ui.menu_button("Rules", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(240.0);
                        let ok = sel.is_some();
                        if menu_row_k(ui, "", "Limit selected app\u{2026}", "", false, ok) {
                            self.act_limit_selected();
                            ui.close_menu();
                        }
                        if menu_row_k(ui, "", "Block selected app", "", false, ok) {
                            self.act_block_selected();
                            ui.close_menu();
                        }
                        if menu_row_k(ui, "", "Allow selected app", "", false, ok) {
                            self.act_allow_selected();
                            ui.close_menu();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "Rule editor\u{2026}", "", false, true) {
                            self.navigate(NavTarget::Page(Page::Rules), now);
                            ui.close_menu();
                        }
                        if menu_row_k(ui, "", "Firewall\u{2026}", "", false, true) {
                            self.navigate(NavTarget::Page(Page::Firewall), now);
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Profiles", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(240.0);
                        let active = self.rules.active_profile();
                        for id in ProfileId::ALL {
                            let (pic, ptone) = profile_icon(id);
                            if menu_row_i(ui, pic, ptone, id.label(), if id == active { "Active" } else { "" }, false, true) {
                                if id != active {
                                    self.activate_profile(id);
                                }
                                ui.close_menu();
                            }
                        }
                        menu_divider(ui);
                        if menu_row_i(ui, "manage", "muted", "Manage profiles\u{2026}", "", false, true) {
                            self.navigate(NavTarget::Page(Page::Profiles), now);
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("View", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(240.0);
                        for (p, label) in [
                            (Page::Applications, "Applications"),
                            (Page::Connections, "Connections"),
                            (Page::Statistics, "Statistics and quota"),
                        ] {
                            if menu_row_k(ui, "", label, "", false, true) {
                                self.navigate(NavTarget::Page(p), now);
                                ui.close_menu();
                            }
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, if !self.light_mode { "\u{25cf}" } else { "" }, "Dark theme", "", false, true) {
                            self.light_mode = false;
                            self.theme_dirty = true;
                            ui.close_menu();
                        }
                        if menu_row_k(ui, if self.light_mode { "\u{25cf}" } else { "" }, "Light theme", "", false, true) {
                            self.light_mode = true;
                            self.theme_dirty = true;
                            ui.close_menu();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, if self.use_bits { "\u{2713}" } else { "" }, "Speeds in bits", "", false, true) {
                            self.use_bits = !self.use_bits;
                            ui.close_menu();
                        }
                        if menu_row_k(ui, if self.show_strip { "\u{2713}" } else { "" }, "Taskbar speed strip", "", false, true) {
                            self.show_strip = !self.show_strip;
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Tools", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(240.0);
                        if menu_row_k(ui, "", "Firewall\u{2026}", "", false, true) {
                            self.navigate(NavTarget::Page(Page::Firewall), now);
                            ui.close_menu();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "Options\u{2026}", "", false, true) {
                            self.navigate(NavTarget::Page(Page::Settings), now);
                            ui.close_menu();
                        }
                    });
                    let help_dot = self.update_ready_version().is_some();
                    let help = ui.menu_button("Help", |ui| {
                        menu_item_style(ui);
                        ui.set_min_width(260.0);
                        let (label, key) = match self.update_ready_version() {
                            Some(v) => (format!("Update to {v}"), "\u{25cf}".to_string()),
                            None => ("Check for updates".to_string(), format!("v{}", env!("CARGO_PKG_VERSION"))),
                        };
                        if menu_row_i(ui, "update", "blue", &label, &key, false, true) {
                            self.check_updates_now();
                            ui.close_menu();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "GitHub repository", "", false, true) {
                            ctx.open_url(egui::OpenUrl::new_tab("https://github.com/mo3gza39/FluxLimiter"));
                            ui.close_menu();
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "About FluxLimiter", "", false, true) {
                            self.page = Page::Settings;
                            self.opt_tab = 3;
                            ui.close_menu();
                        }
                    });
                    if help_dot {
                        let hr = help.response.rect;
                        ui.painter().circle_filled(egui::pos2(hr.max.x - 5.0, hr.min.y + 6.0), 3.0, tone("blue"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        let (icon, label) = if self.light_mode { ("moon", "Dark mode") } else { ("sun", "Light mode") };
                        let font = egui::FontId::proportional(12.5);
                        let tw = ui.ctx().fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE).size().x);
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(tw + 40.0, 26.0), egui::Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(r, 6.0, if resp.hovered() { pal().tile } else { Color32::TRANSPARENT });
                        ui.painter().rect_stroke(r, 6.0, Stroke::new(1.0_f32, ctrlb()));
                        icons::paint(ui.painter(), icon, egui::Rect::from_center_size(egui::pos2(r.min.x + 16.0, r.center().y), Vec2::splat(15.0)), pal().text, 2.0);
                        ui.painter().text(egui::pos2(r.min.x + 30.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, pal().text);
                        if resp.clicked() {
                            self.light_mode = !self.light_mode;
                            self.theme_dirty = true;
                        }
                    });
                });
                });
                ui.painter().hline(r.x_range(), r.min.y + 0.5, line);
                ui.painter().hline(r.x_range(), r.max.y - 0.5, line);
            });
    }

    /// The status bar: what is being monitored on the left,
    /// the limiting engine's real state on the right.
    pub(crate) fn statusbar(&mut self, ctx: &egui::Context) {
        // The network name comes from a short-lived background
        // query, refreshed at most every 20 s.
        if self.net_info_at.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(20)) {
            self.net_info_at = Some(Instant::now());
            spawn_net_info_refresh(&self.net_info, &self.net_metered, &self.net_info_busy);
        }
        let net = self.net_info.lock().ok().and_then(|g| g.clone());
        let metered = self.net_metered.load(std::sync::atomic::Ordering::Relaxed);
        let (connected, local, running, held, err) = self
            .engine_view
            .lock()
            .map(|v| (v.connected, v.local, v.running, !v.apps.is_empty(), v.error.clone()))
            .unwrap_or((false, false, false, false, None));
        egui::TopBottomPanel::bottom("statusbar")
            .exact_height(26.0)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(bar_col()).inner_margin(egui::Margin::symmetric(12.0, 4.0)))
            .show(ctx, |ui| {
                let r = ui.max_rect().expand2(Vec2::new(12.0, 4.0));
                ui.painter().hline(r.x_range(), r.min.y + 0.5, Stroke::new(1.0_f32, pal().border));
                ui.horizontal_centered(|ui| {
                    let mut parts = vec![
                        if self.snap.etw_active { "Monitoring".to_string() } else { "Monitoring (totals only)".to_string() },
                        format!("{} apps", self.snap.apps.len()),
                    ];
                    if let Some((name, is_conn)) = &net {
                        if *is_conn && metered {
                            parts.push(format!("{name} (Metered)"));
                        } else {
                            parts.push(name.clone());
                        }
                    }
                    ui.label(RichText::new(format!("{}  \u{00b7}  Profile:", parts.join("  \u{00b7}  "))).size(12.0).color(pal().muted));
                    let ap = self.rules.active_profile();
                    let (pic, ptone) = profile_icon(ap);
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                    icons::paint(ui.painter(), pic, ir, tone(ptone), 1.8);
                    ui.label(RichText::new(ap.label()).size(12.0).color(pal().muted));
                    if let Some((note, is_err)) = &self.fw_note {
                        ui.add_space(10.0);
                        ui.label(RichText::new(note).size(12.0).color(if *is_err { danger_text() } else { ok_text() }));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (text, col) = if connected && running {
                            (if local { "Limits enforced \u{00b7} built-in engine" } else { "Limits enforced \u{00b7} service engine" }, ok_text())
                        } else if connected && !held {
                            ("Engine ready \u{00b7} no limits set", pal().muted)
                        } else {
                            ("Limits saved, not enforced", warn_text())
                        };
                        let resp = ui.label(RichText::new(text).size(12.0).color(col));
                        if let Some(e) = &err {
                            resp.on_hover_text(e);
                        }
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, col);
                    });
                });
            });
    }

    /// The developer's picture (from their GitHub profile),
    /// loaded once.
    pub(crate) fn dev_avatar_tex(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.dev_avatar.is_none() {
            let rgba = include_bytes!("../../assets/dev_avatar.rgba");
            if rgba.len() == 96 * 96 * 4 {
                let image = egui::ColorImage::from_rgba_unmultiplied([96, 96], rgba);
                self.dev_avatar = Some(ctx.load_texture("dev-avatar", image, egui::TextureOptions::LINEAR));
            }
        }
        self.dev_avatar.clone()
    }
}

impl FluxApp {
    /// The newer version found by the last check, if any.
    pub(crate) fn update_ready_version(&self) -> Option<String> {
        match &*self.upd.lock().unwrap() {
            updater::Phase::Available(r) | updater::Phase::Downloading(r, ..) | updater::Phase::Ready(r) => Some(r.version.clone()),
            _ => None,
        }
    }

    /// Help > Check for updates (or "Update to X"): open the
    /// window, checking first unless an update is already known.
    pub(crate) fn check_updates_now(&mut self) {
        self.upd_popup = true;
        self.upd_manual = true;
        if self.update_ready_version().is_none() {
            let ctx = self.ctx_handle.clone();
            updater::check(&self.upd, move || ctx.request_repaint());
        }
    }

    /// The daily background check; the window opens by itself
    /// only for a version the user hasn't skipped.
    pub(crate) fn update_tick(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // Automatic checks (Options > General): about a minute
        // after start, then once a day.
        // A staged update that couldn't be installed at start-up.
        if let Some(e) = updater::take_startup_error() {
            *self.upd.lock().unwrap() = updater::Phase::Failed(e);
            self.upd_popup = true;
            self.upd_manual = true;
        }
        // A failed check (offline, GitHub down) is retried after
        // an hour; only a check that got an answer counts for
        // the day.
        if self.auto_update
            && self.app_started.elapsed() >= Duration::from_secs(60)
            && now.saturating_sub(self.last_update_check) >= 24 * 3600
            && self.upd_try.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600))
        {
            self.upd_try = Some(Instant::now());
            self.upd_auto_pending = true;
            self.upd_manual = false;
            let ctx = self.ctx_handle.clone();
            updater::check(&self.upd, move || ctx.request_repaint());
        }
        if self.upd_auto_pending {
            let phase = self.upd.lock().unwrap().clone();
            match phase {
                updater::Phase::Checking => {}
                updater::Phase::Failed(_) => self.upd_auto_pending = false,
                _ => {
                    self.upd_auto_pending = false;
                    self.last_update_check = now;
                    self.persist_settings();
                }
            }
        }
        if !self.upd_popup && !self.upd_manual {
            if let updater::Phase::Available(r) = &*self.upd.lock().unwrap() {
                if r.version != self.skip_version && !self.upd_seen {
                    self.upd_popup = true;
                    // Hidden in the tray: say so with a Windows
                    // notification (once per version).
                    if self.notify_update && self.upd_notified != r.version && tray::main_minimized() {
                        self.upd_notified = r.version.clone();
                        tray::notify(
                            &format!("FluxLimiter {} is available", r.version),
                            "Click to see what's new and update.",
                        );
                    }
                }
            }
        }
    }

    /// Read Windows' per-network record in the background: 31
    /// days at startup, then today and yesterday every hour.
    pub(crate) fn net_import_tick(&mut self) {
        if let Some(rows) = self.net_import.lock().ok().and_then(|mut j| j.take()) {
            self.net_usage.merge_windows(rows);
        }
        let due = self.net_import_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600));
        if !due {
            return;
        }
        let days = if self.net_import_at.is_none() { 31 } else { 2 };
        self.net_import_at = Some(Instant::now());
        let slot = self.net_import.clone();
        let ctx = self.ctx_handle.clone();
        std::thread::spawn(move || {
            let rows = net_usage::read_windows(&net_usage::last_dates(days));
            if let Ok(mut j) = slot.lock() {
                *j = Some(rows);
            }
            ctx.request_repaint();
        });
    }

    pub(crate) fn update_window(&mut self, ctx: &egui::Context) {
        if !self.upd_popup {
            return;
        }
        let phase = self.upd.lock().unwrap().clone();
        let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut act: Option<&'static str> = None;
        egui::Window::new("Update")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::none()
                    .fill(menu_col())
                    .stroke(Stroke::new(1.0_f32, ctrlb()))
                    .rounding(10.0)
                    .shadow(card_shadow())
                    .inner_margin(egui::Margin::same(20.0)),
            )
            .show(ctx, |ui| {
                ui.set_width(360.0);
                let title = match &phase {
                    updater::Phase::Available(_) => "Update available",
                    updater::Phase::Downloading(..) => "Downloading update",
                    updater::Phase::Ready(_) => "Update ready",
                    _ => "Check for updates",
                };
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                    icons::paint(ui.painter(), "update", ir, tone("blue"), 1.6);
                    ui.label(RichText::new(title).size(14.0).color(pal().text).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if glass_close(ui).clicked() {
                            open = false;
                        }
                    });
                });
                ui.add_space(6.0);
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0_f32, pal().row_line));
                ui.add_space(12.0);
                let cur = updater::current();
                match &phase {
                    updater::Phase::Idle | updater::Phase::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Looking for a newer version…").color(text2()));
                        });
                        ui.label(RichText::new(format!("You have version {cur}")).size(11.5).color(pal().muted));
                    }
                    updater::Phase::UpToDate => {
                        ui.label(RichText::new("You're up to date").size(16.0).color(pal().text));
                        ui.label(RichText::new(format!("Version {cur} is the latest release.")).color(text2()));
                        ui.add_space(12.0);
                        if cbutton(ui, "OK", true, false).clicked() {
                            open = false;
                        }
                    }
                    updater::Phase::Failed(e) => {
                        ui.label(RichText::new("Update didn't finish").size(16.0).color(pal().text));
                        ui.label(RichText::new(e).size(12.0).color(text2()));
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if cbutton(ui, "Try again", true, false).clicked() {
                                act = Some("retry");
                            }
                            if cbutton(ui, "Open GitHub", false, false).clicked() {
                                act = Some("page");
                            }
                            if cbutton(ui, "Close", false, false).clicked() {
                                open = false;
                            }
                        });
                    }
                    updater::Phase::Available(rel) | updater::Phase::Downloading(rel, ..) | updater::Phase::Ready(rel) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Version {}", rel.version)).size(18.0).strong().color(pal().text));
                            pill(ui, "New", tone("blue").gamma_multiply(0.18), tone("blue"));
                        });
                        ui.label(RichText::new(format!("You have version {cur}")).size(11.5).color(pal().muted));
                        if !rel.notes.is_empty() {
                            ui.add_space(10.0);
                            ui.label(RichText::new("What's new").size(12.0).color(pal().muted));
                            for n in &rel.notes {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("•").color(tone("blue")));
                                    ui.label(RichText::new(n).size(12.5).color(text2()));
                                });
                            }
                        }
                        ui.add_space(14.0);
                        match &phase {
                            updater::Phase::Downloading(_, got, total) => {
                                let f = if *total > 0 { *got as f32 / *total as f32 } else { 0.0 };
                                let (br, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
                                ui.painter().rect_filled(br, 4.0, pal().row_line);
                                let mut fr = br;
                                fr.max.x = br.min.x + br.width() * f.clamp(0.0, 1.0);
                                ui.painter().rect_filled(fr, 4.0, tone("blue"));
                                ui.add_space(4.0);
                                let txt = if *total > 0 {
                                    format!("{} of {}", format_bytes(*got), format_bytes(*total))
                                } else {
                                    format_bytes(*got)
                                };
                                ui.label(RichText::new(txt).size(11.5).color(pal().muted));
                            }
                            updater::Phase::Ready(_) => {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                                    icons::paint(ui.painter(), "check", ir, tone("green"), 1.8);
                                    ui.label(RichText::new("Downloaded and verified").color(text2()));
                                });
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if cbutton(ui, "Restart now", true, false).clicked() {
                                        act = Some("restart");
                                    }
                                    if cbutton(ui, "On next start", false, false).clicked() {
                                        open = false;
                                    }
                                });
                            }
                            _ => {
                                ui.horizontal(|ui| {
                                    if cbutton(ui, "Download", true, false).clicked() {
                                        act = Some("download");
                                    }
                                    if cbutton(ui, "Later", false, false).clicked() {
                                        open = false;
                                    }
                                    if cbutton(ui, "Skip this version", false, false).clicked() {
                                        act = Some("skip");
                                    }
                                });
                            }
                        }
                    }
                }
            });
        let repaint = {
            let c = ctx.clone();
            move || c.request_repaint()
        };
        match (act, &phase) {
            (Some("download"), updater::Phase::Available(r)) => {
                if updater::can_replace_exe() {
                    updater::download(&self.upd, r.clone(), repaint)
                } else {
                    *self.upd.lock().unwrap() = updater::Phase::Failed(
                        "FluxLimiter can't replace itself here: your account can't write to its folder (for example Program Files). Download the new version from GitHub, or move fluxlimiter.exe to a folder of yours.".to_string(),
                    );
                }
            }
            (Some("page"), _) => {
                ctx.open_url(egui::OpenUrl::new_tab(updater::RELEASES_PAGE));
            }
            (Some("retry"), _) => updater::check(&self.upd, repaint),
            (Some("skip"), updater::Phase::Available(r)) => {
                self.skip_version = r.version.clone();
                self.persist_settings();
                open = false;
            }
            (Some("restart"), _) => match updater::restart_now() {
                Ok(()) => self.quit(ctx),
                Err(e) => *self.upd.lock().unwrap() = updater::Phase::Failed(format!("Couldn't install the update ({e})")),
            },
            _ => {}
        }
        if !open {
            self.upd_popup = false;
            self.upd_seen = true;
        }
    }
}
