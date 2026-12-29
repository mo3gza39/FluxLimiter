use crate::apps_page::content_frame;
use crate::*;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagStatus {
    Ok,
    Warn,
    Fail,
}

#[derive(Clone)]
pub(crate) struct DiagCheck {
    pub name: &'static str,
    pub status: DiagStatus,
    pub detail: String,
    pub fix: String,
}

impl FluxApp {
    /// Collect all known network / SSID names so the report sanitizer
    /// can redact them before anything is copied for a public GitHub issue.
    fn known_network_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(guard) = self.net_info.lock() {
            if let Some((ref name, _)) = *guard {
                if !name.is_empty() {
                    names.push(name.clone());
                }
            }
        }
        if !self.quota_net.is_empty() {
            names.push(self.quota_net.clone());
        }
        for (n, _) in self.net_usage.totals_since("0000-00-00") {
            if !names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                names.push(n);
            }
        }
        for n in self.rules.auto_profiles().network_rules.keys() {
            if !n.is_empty() && !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                names.push(n.clone());
            }
        }
        names
    }

    fn service_status_summary(&self) -> String {
        #[cfg(windows)]
        {
            match self.svc_state {
                winsvc::SvcState::Running => match &self.svc_version {
                    Some(v) => format!("running (v{v})"),
                    None => "running".to_string(),
                },
                winsvc::SvcState::Starting => "starting".to_string(),
                winsvc::SvcState::Stopped => "installed, stopped".to_string(),
                winsvc::SvcState::NotInstalled => "not installed".to_string(),
            }
        }
        #[cfg(not(windows))]
        {
            "n/a".to_string()
        }
    }

    fn engine_status_summary(&self) -> String {
        #[cfg(windows)]
        {
            let v = self
                .engine_view
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let mode = if v.local { "in-process" } else { "service" };
            let state = if v.running {
                "active"
            } else if v.connected {
                "idle (no active limits)"
            } else {
                "disconnected"
            };
            match v.error {
                Some(e) => format!("{state} ({mode}); error: {e}"),
                None => format!("{state} ({mode})"),
            }
        }
        #[cfg(not(windows))]
        {
            "n/a".to_string()
        }
    }

    /// Run live local diagnostics (service, version match, WinDivert driver,
    /// and data folder write access) with concrete suggested fixes.
    pub(crate) fn run_diagnostics(&mut self) {
        let mut checks = Vec::new();

        // 1. Background service
        #[cfg(windows)]
        {
            let own_ver = env!("CARGO_PKG_VERSION");
            self.svc_state = winsvc::query();
            match self.svc_state {
                winsvc::SvcState::Running => checks.push(DiagCheck {
                    name: "Background service",
                    status: DiagStatus::Ok,
                    detail: "FluxLimiter Windows service is installed and running.".into(),
                    fix: String::new(),
                }),
                winsvc::SvcState::Starting => checks.push(DiagCheck {
                    name: "Background service",
                    status: DiagStatus::Warn,
                    detail: "FluxLimiter service is currently starting.".into(),
                    fix: "Wait a few seconds and run diagnostics again.".into(),
                }),
                winsvc::SvcState::Stopped => checks.push(DiagCheck {
                    name: "Background service",
                    status: DiagStatus::Fail,
                    detail: "FluxLimiter service is installed but stopped.".into(),
                    fix: "Open Options > General and press Reinstall to restart the service.".into(),
                }),
                winsvc::SvcState::NotInstalled => checks.push(DiagCheck {
                    name: "Background service",
                    status: DiagStatus::Warn,
                    detail: "Service is not installed (standalone mode).".into(),
                    fix: "Open Options > General and press Install service so limits and ETW work without running as Administrator.".into(),
                }),
            }

            // 2. Service version match
            match (&self.svc_state, &self.svc_version) {
                (winsvc::SvcState::Running, Some(v)) if v == own_ver => checks.push(DiagCheck {
                    name: "Service version",
                    status: DiagStatus::Ok,
                    detail: format!("Service v{v} matches this window (v{own_ver})."),
                    fix: String::new(),
                }),
                (winsvc::SvcState::Running, Some(v)) => checks.push(DiagCheck {
                    name: "Service version",
                    status: DiagStatus::Fail,
                    detail: format!("Version mismatch: service is v{v}, window is v{own_ver}."),
                    fix: "Open Options > General and press Update service so both versions match.".into(),
                }),
                (winsvc::SvcState::Running, None) => checks.push(DiagCheck {
                    name: "Service version",
                    status: DiagStatus::Warn,
                    detail: "Service is running, but its version has not answered on the pipe yet.".into(),
                    fix: "Wait a moment and re-run diagnostics, or reinstall the service in Options > General.".into(),
                }),
                _ => checks.push(DiagCheck {
                    name: "Service version",
                    status: DiagStatus::Warn,
                    detail: "Skipped (service is not running).".into(),
                    fix: String::new(),
                }),
            }

            // 3. WinDivert driver & engine
            let svc_wd = winsvc::install_dir().join("FluxLimiter").join("windivert");
            let user_wd = fluxlimiter::rules::user_data_dir().join("windivert");
            let has_files = |d: &std::path::Path| {
                d.join("WinDivert.dll").exists() && d.join("WinDivert64.sys").exists()
            };
            let files_ok = has_files(&svc_wd) || has_files(&user_wd);
            let ev = self
                .engine_view
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            if let Some(err) = ev.error {
                checks.push(DiagCheck {
                    name: "WinDivert driver & engine",
                    status: DiagStatus::Fail,
                    detail: format!("Engine reported an error: {err}"),
                    fix: "Check that antivirus has not quarantined WinDivert64.sys, and ensure the service is running (or run as Administrator).".into(),
                });
            } else if files_ok {
                checks.push(DiagCheck {
                    name: "WinDivert driver & engine",
                    status: DiagStatus::Ok,
                    detail: if ev.running {
                        "WinDivert files present and packet shaping is active.".into()
                    } else {
                        "WinDivert files present (driver loads on demand when a limit is active).".into()
                    },
                    fix: String::new(),
                });
            } else {
                checks.push(DiagCheck {
                    name: "WinDivert driver & engine",
                    status: DiagStatus::Warn,
                    detail: "WinDivert driver files have not been extracted yet.".into(),
                    fix: "Files extract automatically when you set your first speed limit (or install the service).".into(),
                });
            }
        }

        // 4. Data folder write access
        let data_dir = fluxlimiter::rules::user_data_dir();
        let probe = data_dir.join(format!(".fluxlimiter-diag-{}", std::process::id()));
        match std::fs::write(&probe, b"ok") {
            Ok(()) => {
                let _ = std::fs::remove_file(&probe);
                checks.push(DiagCheck {
                    name: "Data folder write access",
                    status: DiagStatus::Ok,
                    detail: "Data folder is writable.".into(),
                    fix: String::new(),
                });
            }
            Err(e) => checks.push(DiagCheck {
                name: "Data folder write access",
                status: DiagStatus::Fail,
                detail: format!("Cannot write to data folder: {e}"),
                fix: "Check folder permissions on %APPDATA%\\FluxLimiter or Windows Controlled Folder Access.".into(),
            }),
        }

        self.diag_checks = checks;
    }

    /// Build the privacy-sanitized diagnostic report for clipboard copy.
    fn build_sanitized_report(&self) -> String {
        let ver = env!("CARGO_PKG_VERSION");
        let build = option_env!("FLUX_BUILD_HASH")
            .map(|h| format!(" ({h})"))
            .unwrap_or_default();
        let os = fluxlimiter::error_log::os_version_string();
        let svc = self.service_status_summary();
        let eng = self.engine_status_summary();

        let mut report = String::new();
        report.push_str("### FluxLimiter Diagnostic Report\n");
        report.push_str(&format!("- Version: {ver}{build}\n"));
        report.push_str(&format!("- OS: {os}\n"));
        report.push_str(&format!("- Service: {svc}\n"));
        report.push_str(&format!("- Engine: {eng}\n"));

        if !self.diag_checks.is_empty() {
            report.push_str("\n### Diagnostics\n");
            for c in &self.diag_checks {
                let tag = match c.status {
                    DiagStatus::Ok => "OK",
                    DiagStatus::Warn => "WARN",
                    DiagStatus::Fail => "FAIL",
                };
                report.push_str(&format!("- [{tag}] {}: {}\n", c.name, c.detail));
            }
        }

        let lines = fluxlimiter::error_log::tail_lines(50);
        report.push_str("\n### Recent errors (last 50 lines)\n```text\n");
        if lines.is_empty() {
            report.push_str("(no errors logged)\n");
        } else {
            for line in lines {
                report.push_str(&line);
                report.push('\n');
            }
        }
        report.push_str("```\n");

        let nets = self.known_network_names();
        fluxlimiter::error_log::sanitize_text(&report, &nets)
    }

    /// "Have an issue?" sidebar page: diagnostics, recent errors,
    /// sanitized report copy, and manual GitHub issue link.
    pub(crate) fn issues_page(&mut self, ui: &mut egui::Ui) {
        // Opening this page marks all currently recorded errors as seen.
        self.issues_seen_seq = fluxlimiter::error_log::sequence();

        let mut do_diag = false;
        let mut do_copy = false;
        let mut do_github = false;
        let mut do_open_dir = false;
        let mut do_clear = false;

        page_head(ui, "issue", "orange", "Have an issue?", |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if cbutton(ui, "Clear", false, true).clicked() {
                    do_clear = true;
                }
                if cbutton(ui, "Open log folder", false, false).clicked() {
                    do_open_dir = true;
                }
                if cbutton(ui, "Report on GitHub", false, false).clicked() {
                    do_github = true;
                }
                if cbutton(ui, "Copy report", false, false).clicked() {
                    do_copy = true;
                }
                if cbutton(ui, "Run diagnostics", true, false).clicked() {
                    do_diag = true;
                }
            });
        });

        if do_diag {
            self.run_diagnostics();
        }
        if do_copy {
            let report = self.build_sanitized_report();
            ui.ctx().copy_text(report);
            self.issues_copied_at = Some(Instant::now());
        }
        if do_github {
            let ver = env!("CARGO_PKG_VERSION");
            let os = fluxlimiter::error_log::os_version_string();
            let svc = self.service_status_summary();
            let eng = self.engine_status_summary();
            let nets = self.known_network_names();
            let svc_clean = fluxlimiter::error_log::sanitize_text(&svc, &nets);
            let eng_clean = fluxlimiter::error_log::sanitize_text(&eng, &nets);
            let url = fluxlimiter::error_log::github_issue_url(ver, &os, &svc_clean, &eng_clean);
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        if do_open_dir {
            let _ = fluxlimiter::shell_actions::open_folder(&fluxlimiter::rules::user_data_dir());
        }
        if do_clear {
            fluxlimiter::error_log::clear();
            self.issues_seen_seq = fluxlimiter::error_log::sequence();
        }

        content_frame(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("issues-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    info_box(
                        ui,
                        "Nothing is ever sent automatically. Copy report removes your Windows username from file paths and strips network names so you can safely paste it into a public GitHub issue.",
                    );
                    if let Some(at) = self.issues_copied_at {
                        if at.elapsed() < Duration::from_secs(4) {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Diagnostic report copied to clipboard (usernames and network names removed).")
                                    .size(12.5)
                                    .color(tone("green")),
                            );
                        }
                    }

                    // Diagnostics results card
                    if !self.diag_checks.is_empty() {
                        ui.add_space(12.0);
                        group(ui, "Diagnostics", |ui| {
                            for (i, c) in self.diag_checks.iter().enumerate() {
                                if i > 0 {
                                    let r = ui.available_rect_before_wrap();
                                    ui.painter().hline(r.x_range(), ui.cursor().min.y, Stroke::new(1.0_f32, pal().row_line));
                                }
                                egui::Frame::none()
                                    .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let ok_fill = Color32::from_rgba_unmultiplied(63, 185, 107, 36);
                                            let (lbl, bg, fg) = match c.status {
                                                DiagStatus::Ok => ("OK", ok_fill, ok_text()),
                                                DiagStatus::Warn => ("WARN", warn_bg(), warn_text()),
                                                DiagStatus::Fail => ("FAIL", danger_bg(), danger_text()),
                                            };
                                            pill(ui, lbl, bg, fg);
                                            ui.add_space(6.0);
                                            ui.label(RichText::new(c.name).size(13.5).strong().color(pal().text));
                                        });
                                        ui.add_space(3.0);
                                        ui.label(RichText::new(&c.detail).size(12.5).color(pal().muted));
                                        if !c.fix.is_empty() {
                                            ui.add_space(2.0);
                                            ui.label(RichText::new(format!("Suggested fix: {}", c.fix)).size(12.0).color(tone("blue")));
                                        }
                                    });
                            }
                        });
                    }

                    // Recent errors list
                    ui.add_space(12.0);
                    let entries = fluxlimiter::error_log::recent_entries();
                    group(ui, &format!("Recent errors ({})", entries.len()), |ui| {
                        if entries.is_empty() {
                            egui::Frame::none()
                                .inner_margin(egui::Margin::symmetric(16.0, 18.0))
                                .show(ui, |ui| {
                                    ui.label(RichText::new("No errors recorded in errors.log.").size(13.0).color(pal().muted));
                                });
                        } else {
                            for (i, e) in entries.iter().rev().enumerate() {
                                if i > 0 {
                                    let r = ui.available_rect_before_wrap();
                                    ui.painter().hline(r.x_range(), ui.cursor().min.y, Stroke::new(1.0_f32, pal().row_line));
                                }
                                egui::Frame::none()
                                    .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let (bg, fg) = match e.category.as_str() {
                                                "panic" | "firewall" => (danger_bg(), danger_text()),
                                                "engine" | "pipe" => (warn_bg(), warn_text()),
                                                _ => (pal().tile, pal().muted),
                                            };
                                            pill(ui, &e.category, bg, fg);
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(&e.timestamp).size(11.5).monospace().color(muted2()));
                                            if e.count > 1 {
                                                ui.add_space(4.0);
                                                pill(ui, &format!("x{}", e.count), pal().tile, pal().text);
                                            }
                                        });
                                        ui.add_space(3.0);
                                        ui.label(RichText::new(&e.message).size(12.5).color(pal().text));
                                    });
                            }
                        }
                    });
                });
        });
    }
}
