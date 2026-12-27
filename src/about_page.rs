//! Options > About, the start-up / tray / service / update
//! settings in Options > General, and the per-frame upkeep
//! behind them (tray clicks, close-to-tray, service state).

use super::pages::{cbutton, group, setrow, DEV_NAME, DEV_URL};
use super::*;

const REPO_URL: &str = "https://github.com/mo3gza39/FluxLimiter";

fn is_elevated() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

/// A toggle with its "On" / "Off" word on the left (for a
/// right-to-left row). Returns true when it flipped.
pub(super) fn onoff(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let changed = FluxApp::toggle_switch(ui, on).changed();
    ui.label(RichText::new(if *on { "On" } else { "Off" }).color(pal().muted).size(12.5));
    changed
}

/// A small link with an icon, for the bottom row of a link card.
fn icon_link(ui: &mut egui::Ui, icon: &str, text: &str, url: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), pal().text);
    let size = Vec2::new(16.0 + 7.0 + galley.size().x + 12.0, 30.0);
    let (r, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, pal().nav_hov);
    }
    let ir = egui::Rect::from_center_size(egui::pos2(r.min.x + 6.0 + 8.0, r.center().y), Vec2::splat(16.0));
    icons::paint(ui.painter(), icon, ir, text2(), 1.8);
    ui.painter().galley(egui::pos2(ir.max.x + 7.0, r.center().y - galley.size().y / 2.0), galley, pal().text);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// A link card: a tile (picture or icon), a title and a
/// subtitle link on top; a row of icon links underneath.
fn link_card(
    ui: &mut egui::Ui,
    tile: impl FnOnce(&mut egui::Ui, egui::Rect),
    title: &str,
    subtitle: &str,
    url: &str,
    accent: Color32,
    links: &[(&str, &str, &str)],
) {
    egui::Frame::none()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            // A short accent bar on the top edge, like a tab.
            let top = ui.max_rect();
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(top.min.x + 18.0, top.min.y), Vec2::new(36.0, 2.5)),
                1.0,
                accent,
            );
            let head = egui::Frame::none().inner_margin(egui::Margin::symmetric(18.0, 16.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (tr, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
                    tile(ui, tr);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(3.0);
                        ui.label(RichText::new(title).strong().size(15.0).color(pal().text));
                        ui.label(RichText::new(subtitle).size(12.5).color(link_col()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("\u{2197}").size(15.0).color(pal().muted));
                    });
                });
            });
            let head_resp = ui.interact(head.response.rect, ui.id().with(("link-card", title)), egui::Sense::click());
            if head_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            let hr = head.response.rect;
            ui.painter().hline(hr.x_range(), hr.max.y, Stroke::new(1.0_f32, pal().row_line));
            egui::Frame::none().inner_margin(egui::Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (icon, text, link) in links {
                        icon_link(ui, icon, text, link);
                    }
                });
            });
        });
}

impl FluxApp {
    /// The app logo as a texture (loaded once).
    fn logo_tex(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.logo.is_none() {
            let rgba = include_bytes!("../assets/icon.rgba");
            if rgba.len() == 64 * 64 * 4 {
                let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], rgba);
                self.logo = Some(ctx.load_texture("fluxlimiter-logo", image, egui::TextureOptions::LINEAR));
            }
        }
        self.logo.clone()
    }

    /// Save the usage counted since the last periodic save.
    pub(super) fn save_usage(&mut self) {
        self.stats.flush();
        self.net_usage.flush(true);
    }

    /// Leave at once, for a new instance that is taking over:
    /// `process::exit` runs no destructors, so do by hand what
    /// must not be left behind.
    pub(super) fn exit_now(&mut self) -> ! {
        self.save_usage();
        self.monitor.stop();
        tray::remove();
        std::process::exit(0);
    }

    /// Quit for real: no close-to-tray, and no icon left behind.
    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        self.really_quit = true;
        tray::remove();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Every frame: the tray icon, its requests, the close
    /// button (to the tray), and hiding at a --minimized start.
    pub(super) fn tray_tick(&mut self, ctx: &egui::Context) {
        if !self.tray_started {
            self.tray_started = true;
            tray::spawn(ctx.clone(), self.tray_action.clone());
        }
        // Wait a few frames: eframe shows the window after its
        // first paint, which would bring the taskbar button back.
        if self.hide_pending && ctx.cumulative_pass_nr() > 3 && tray::hide_main() {
            self.hide_pending = false;
        }
        if let Some(action) = self.tray_action.lock().ok().and_then(|mut a| a.take()) {
            match action {
                tray::TrayAction::Opened => {
                    self.quick_panel_open = false;
                }
                tray::TrayAction::CheckUpdates => {
                    self.quick_panel_open = false;
                    self.check_updates_now();
                }
                tray::TrayAction::OpenStats => {
                    self.quick_panel_open = false;
                    self.page = Page::Statistics;
                }
                tray::TrayAction::ToggleQuickPanel => {
                    self.quick_panel_open = !self.quick_panel_open;
                    self.quick_panel_seen_focus = false;
                }
                tray::TrayAction::Exit => self.quit(ctx),
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.close_to_tray && !self.really_quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                tray::hide_main();
            } else {
                tray::remove();
            }
        }
    }

    /// Hover text of the tray icon: the live speeds.
    pub(super) fn tray_tip(&self) {
        tray::set_tip(&format!(
            "FluxLimiter\n\u{2193} {}   \u{2191} {}",
            format_speed(self.snap.down_bps, self.use_bits),
            format_speed(self.snap.up_bps, self.use_bits)
        ));
    }

    /// Keep the service's state fresh (every 3 s) and pick up
    /// a finished install / remove.
    pub(super) fn service_tick(&mut self) {
        if let Some(res) = self.svc_job.lock().ok().and_then(|mut j| j.take()) {
            self.svc_busy = false;
            self.svc_checked = None;
            self.svc_version = None;
            self.svc_note = Some(match res {
                Ok(0) => ("Done.".to_string(), false),
                Ok(code) => (winsvc::describe_exit(code).to_string(), true),
                Err(e) => (e, true),
            });
        }
        if let Some((st, ver)) = self.svc_probe_res.lock().ok().and_then(|mut r| r.take()) {
            self.svc_state = st;
            if st != winsvc::SvcState::Running {
                self.svc_version = None;
            } else if ver.is_some() {
                self.svc_version = ver;
            }
        }
        if self.svc_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
            && !self
                .svc_probe_busy
                .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            self.svc_checked = Some(Instant::now());
            let need_ver = self.svc_version.is_none();
            let busy = self.svc_probe_busy.clone();
            let slot = self.svc_probe_res.clone();
            let ctx = self.ctx_handle.clone();
            std::thread::spawn(move || {
                let st = winsvc::query();
                let ver = if st == winsvc::SvcState::Running && need_ver {
                    fluxlimiter::svc_link::call("Version", serde_json::json!({}))
                        .filter(|r| r.ok)
                        .and_then(|r| {
                            r.body
                                .get("version")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                        })
                } else {
                    None
                };
                if let Ok(mut g) = slot.lock() {
                    *g = Some((st, ver));
                }
                busy.store(false, std::sync::atomic::Ordering::Release);
                ctx.request_repaint();
            });
        }
    }

    pub(super) fn run_svc_job(&mut self, arg: &'static str) {
        self.svc_busy = true;
        self.svc_note = None;
        let slot = self.svc_job.clone();
        let ctx = self.ctx_handle.clone();
        std::thread::spawn(move || {
            let r = winsvc::run_elevated(arg);
            if let Ok(mut s) = slot.lock() {
                *s = Some(r);
            }
            ctx.request_repaint();
        });
    }

    /// Options > General: start-up, tray, service and updates.
    pub(super) fn general_startup_groups(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        group(ui, "Start-up and tray", |ui| {
            setrow(ui, "Start with Windows", "Open FluxLimiter when you sign in", |ui| {
                let mut on = self.autostart;
                if onoff(ui, &mut on) {
                    if tray::set_autostart(on, self.start_minimized) {
                        self.autostart = on;
                        self.autostart_error = None;
                    } else {
                        self.autostart_error = Some(
                            "Could not update Windows start-up registry key (access denied)."
                                .to_string(),
                        );
                    }
                }
            });
            setrow(ui, "Start hidden in the tray", "At sign-in, keep the window closed and show only the tray icon", |ui| {
                let mut hidden = self.start_minimized;
                if onoff(ui, &mut hidden) {
                    if !self.autostart || tray::set_autostart(true, hidden) {
                        self.start_minimized = hidden;
                        self.autostart_error = None;
                        changed = true;
                    } else {
                        self.autostart_error = Some(
                            "Could not update Windows start-up registry key (access denied)."
                                .to_string(),
                        );
                    }
                }
            });
            setrow(ui, "Close to the tray", "The close button keeps FluxLimiter running behind its tray icon. Exit from the tray menu.", |ui| {
                changed |= onoff(ui, &mut self.close_to_tray);
            });
            if let Some(ref err) = self.autostart_error {
                egui::Frame::none()
                    .inner_margin(egui::Margin::symmetric(16.0, 8.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(err).color(danger_text()).size(12.0));
                    });
            }
        });
        group(ui, "Background service", |ui| {
            let own = env!("CARGO_PKG_VERSION");
            let (title, hint) = match self.svc_state {
                winsvc::SvcState::Running => match &self.svc_version {
                    Some(v) if v != own => (
                        "Service: needs an update".to_string(),
                        format!("The service is version {v}; this window is {own}. Update it so both match."),
                    ),
                    _ => (
                        "Service: running".to_string(),
                        "Limits, blocks and per-app speeds work from start-up, without administrator rights.".to_string(),
                    ),
                },
                winsvc::SvcState::Starting => ("Service: starting\u{2026}".to_string(), String::new()),
                winsvc::SvcState::Stopped => (
                    "Service: stopped".to_string(),
                    "Installed but not running. Reinstall it to start it again.".to_string(),
                ),
                winsvc::SvcState::NotInstalled => (
                    "Service: not installed".to_string(),
                    "Install it once (one administrator approval) so limits work from start-up and this window never needs administrator rights."
                        .to_string(),
                ),
            };
            setrow(ui, &title, &hint, |ui| {
                if self.svc_busy {
                    ui.add(egui::Spinner::new().size(16.0));
                    ui.label(RichText::new("Waiting for approval\u{2026}").color(pal().muted).size(12.5));
                    return;
                }
                let installed = self.svc_state != winsvc::SvcState::NotInstalled;
                if installed && cbutton(ui, "Remove", false, true).clicked() {
                    self.run_svc_job("--uninstall-service");
                }
                let outdated = matches!(&self.svc_version, Some(v) if v != own);
                let label = if !installed {
                    "Install service"
                } else if outdated {
                    "Update service"
                } else if self.svc_state == winsvc::SvcState::Running {
                    ""
                } else {
                    "Reinstall"
                };
                if !label.is_empty() && cbutton(ui, label, true, false).clicked() {
                    self.run_svc_job("--install-service");
                }
            });
            if let Some((note, bad)) = &self.svc_note {
                egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                    ui.label(RichText::new(note).size(12.5).color(if *bad { warn_text() } else { pal().muted }));
                });
            }
        });
        group(ui, "Updates", |ui| {
            setrow(ui, "Check for updates automatically", "About a minute after start, then once a day.", |ui| {
                changed |= onoff(ui, &mut self.auto_update);
            });
            setrow(ui, "Notify me when an update is available", "Uses Windows notifications while FluxLimiter is in the tray.", |ui| {
                changed |= onoff(ui, &mut self.notify_update);
            });
            setrow(ui, "Check now", &format!("This is FluxLimiter {}.", env!("CARGO_PKG_VERSION")), |ui| {
                if cbutton(ui, "Check for updates", false, false).clicked() {
                    self.check_updates_now();
                }
            });
        });
        if changed {
            self.persist_settings();
        }
    }

    /// Options > About: the app card and the two link cards.
    pub(super) fn about_section(&mut self, ui: &mut egui::Ui) {
        let ver = env!("CARGO_PKG_VERSION");
        let logo = self.logo_tex(ui.ctx());
        let mut exit = false;
        egui::Frame::none()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().border))
            .rounding(10.0)
            .inner_margin(egui::Margin::symmetric(24.0, 22.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (lr, _) = ui.allocate_exact_size(Vec2::splat(80.0), egui::Sense::hover());
                    if let Some(t) = &logo {
                        egui::Image::new((t.id(), lr.size())).paint_at(ui, lr);
                    }
                    ui.add_space(14.0);
                    // The text column stops short of the buttons
                    // and wraps, so a long line never runs under
                    // them (the window can be narrow).
                    let buttons_w = 280.0;
                    let text_w = (ui.available_width() - buttons_w).max(220.0);
                    ui.allocate_ui_with_layout(Vec2::new(text_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_max_width(text_w);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("FluxLimiter").size(23.0).strong().color(pal().text));
                            ui.add_space(2.0);
                            let channel = if ver.contains('-') { "Pre-release" } else { "Stable" };
                            ui.label(RichText::new(format!("{ver} \u{00b7} {channel}")).size(13.5).color(pal().muted));
                        });
                        ui.add(egui::Label::new(RichText::new("See and limit what every app does with your connection.").size(13.5).color(pal().text)).wrap());
                        let mode = if self.svc_state == winsvc::SvcState::Running {
                            if is_elevated() {
                                "Running as administrator. The FluxLimiter service is running and applies limits and blocks."
                            } else {
                                "Running as a standard user. The FluxLimiter service is running and carries out everything that needs administrator rights."
                            }
                        } else if is_elevated() {
                            "Running as administrator: limits and per-app speeds work while this window is open."
                        } else {
                            "Running as a standard user. Install the service in Options \u{203a} General so limits work without administrator rights."
                        };
                        ui.add(egui::Label::new(RichText::new(mode).size(12.5).color(pal().muted)).wrap());
                        ui.label(RichText::new("\u{00a9} 2026 FluxLimiter contributors \u{00b7} MIT License").size(12.0).color(pal().muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if cbutton(ui, "Exit FluxLimiter", false, false).clicked() {
                            exit = true;
                        }
                        if cbutton(ui, "What's new", false, false).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{REPO_URL}/releases/tag/v{ver}")));
                        }
                    });
                });
            });
        if exit {
            let ctx = ui.ctx().clone();
            self.quit(&ctx);
        }
        let avatar = self.dev_avatar_tex(ui.ctx());
        ui.columns(2, |cols| {
            link_card(
                &mut cols[0],
                |ui, r| {
                    ui.painter().rect_filled(r, 10.0, pal().tile_blue.0);
                    if let Some(t) = &logo {
                        egui::Image::new((t.id(), Vec2::splat(30.0))).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(30.0)));
                    }
                },
                "GitHub repository",
                "github.com/mo3gza39/FluxLimiter",
                REPO_URL,
                tone("blue"),
                &[
                    ("info", "Issues", "https://github.com/mo3gza39/FluxLimiter/issues"),
                    ("update", "Releases", "https://github.com/mo3gza39/FluxLimiter/releases"),
                    ("rules", "Changelog", "https://github.com/mo3gza39/FluxLimiter/blob/main/CHANGELOG.md"),
                ],
            );
            link_card(
                &mut cols[1],
                |ui, r| match &avatar {
                    Some(t) => {
                        egui::Image::new((t.id(), r.size())).rounding(22.0).paint_at(ui, r);
                        ui.painter().circle_stroke(r.center(), 22.0, Stroke::new(1.0_f32, ctrlb()));
                    }
                    None => {
                        ui.painter().rect_filled(r, 10.0, pal().tile_blue.0);
                        icons::paint(ui.painter(), "user", r.shrink(11.0), tone("teal"), 2.0);
                    }
                },
                "Developer",
                DEV_NAME,
                DEV_URL,
                tone("teal"),
                &[
                    ("user", "GitHub profile", DEV_URL),
                    ("fw", "Code signing policy", "https://github.com/mo3gza39/FluxLimiter/blob/main/CODE_SIGNING_POLICY.md"),
                ],
            );
        });
    }
}
