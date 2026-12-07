//! Every page except Applications, plus the window chrome
//! (menu bar, status bar, About window), laid out like the
//! concept design: a full-width head bar (icon, title, tools)
//! over padded content built from KPI cards, bordered tables,
//! side lists and setting rows. Data and actions are the app's
//! own: rules go through `RulesStore` / `queue_firewall`,
//! profiles through `activate_profile`, numbers come from the
//! stats store, the monitor and the socket tables.

use super::apps_page::{content_frame, page_bar, search_box};
use super::*;

// ---------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------

/// The page head bar: tone icon, 18 px title, then `extra`
/// (muted text, segmented controls, buttons) to the right.
pub(super) fn page_head(ui: &mut egui::Ui, icon: &str, tone_name: &str, title: &str, extra: impl FnOnce(&mut egui::Ui)) {
    page_bar(ui, |ui| {
        ui.add_space(4.0);
        let (ir, _) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover());
        icons::paint(ui.painter(), icon, ir, tone(tone_name), 2.0);
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(18.0).strong().color(pal().text));
        ui.add_space(10.0);
        extra(ui);
    });
}

/// KPI card (label, big value, optional sub line).
pub(super) fn kpi_card(ui: &mut egui::Ui, label: &str, value: &str, value_col: Color32, sub: &str) {
    egui::Frame::none()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(label).size(12.0).color(pal().muted));
            ui.label(RichText::new(value).size(22.0).strong().color(value_col));
            // The description line is always there (blank when
            // empty), so cards in a row keep the same height. It
            // sits one shade dimmer than the card's title.
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 15.0), egui::Sense::hover());
            if !sub.is_empty() {
                let mut job = egui::text::LayoutJob::simple_singleline(sub.to_string(), egui::FontId::proportional(11.0), muted2());
                job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
                let g = ui.ctx().fonts(|f| f.layout_job(job));
                let tip = g.elided;
                ui.painter().galley(egui::pos2(r.min.x, r.center().y - g.size().y / 2.0), g, muted2());
                if tip {
                    ui.interact(r, ui.id().with(("kpi-sub", label)), egui::Sense::hover()).on_hover_text(sub);
                }
            }
        });
}

/// The concept's segmented control. Returns the clicked index.
pub(super) fn segmented(ui: &mut egui::Ui, items: &[&str], current: usize, solid: bool) -> Option<usize> {
    let mut out = None;
    egui::Frame::none()
        .fill(pal().card_inner)
        .stroke(Stroke::new(1.0_f32, ctrlb()))
        .rounding(6.0)
        .inner_margin(egui::Margin::same(3.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (i, it) in items.iter().enumerate() {
                    let font = egui::FontId::proportional(13.0);
                    let w = ui.ctx().fonts(|f| f.layout_no_wrap(it.to_string(), font.clone(), Color32::WHITE).size().x) + 26.0;
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), egui::Sense::click());
                    let on = i == current;
                    let (fill, fg) = if on {
                        if solid {
                            (MID_BLUE, Color32::WHITE)
                        } else {
                            (pal().nav_sel, pal().text)
                        }
                    } else if resp.hovered() {
                        (pal().nav_hov, pal().text)
                    } else {
                        (Color32::TRANSPARENT, pal().muted)
                    };
                    ui.painter().rect_filled(r, 4.0, fill);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *it, font, fg);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
                        out = Some(i);
                    }
                }
            });
        });
    out
}

/// A concept button: `primary` = filled blue, `danger` = red
/// outline, otherwise the neutral bordered button.
pub(super) fn cbutton(ui: &mut egui::Ui, text: &str, primary: bool, danger: bool) -> egui::Response {
    let (fill, line, fg) = if primary {
        (MID_BLUE, MID_BLUE, Color32::WHITE)
    } else if danger {
        (Color32::TRANSPARENT, danger_line(), danger_text())
    } else {
        (pal().tile, ctrlb(), pal().text)
    };
    let b = egui::Button::new(RichText::new(text).color(fg).size(13.0).strong())
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, line))
        .rounding(6.0)
        .min_size(Vec2::new(0.0, 34.0));
    ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A state pill (fill, text).
pub(super) fn pill(ui: &mut egui::Ui, text: &str, fill: Color32, fg: Color32) {
    egui::Frame::none()
        .fill(fill)
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(9.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).strong().size(11.5));
        });
}

/// One entry of a side list (the concept's `.side.wide .cat`):
/// bordered box, selected = sel fill + selb line.
pub(super) fn side_item(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let r = egui::Frame::none()
        .fill(if selected { pal().nav_sel } else { pal().card })
        .stroke(Stroke::new(1.0_f32, if selected { sel_border() } else { pal().border }))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    let resp = ui.interact(r.response.rect, r.response.id.with("side"), egui::Sense::click());
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The split layout: a side panel of `side_w` (side tone,
/// right line) and the main column.
pub(super) fn split(ui: &mut egui::Ui, side_w: f32, side: impl FnOnce(&mut egui::Ui), main: impl FnOnce(&mut egui::Ui)) {
    let full = ui.available_rect_before_wrap();
    let side_rect = egui::Rect::from_min_size(full.min, Vec2::new(side_w, full.height()));
    ui.painter().rect_filled(side_rect, 0.0, pal().sidebar);
    ui.painter().vline(side_rect.max.x, side_rect.y_range(), Stroke::new(1.0_f32, pal().border));
    let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(side_rect.shrink(12.0)));
    egui::ScrollArea::vertical().id_salt("split-side").show(&mut side_ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        side(ui)
    });
    let main_rect = egui::Rect::from_min_max(egui::pos2(side_rect.max.x + 1.0, full.min.y), full.max);
    let mut main_ui = ui.new_child(egui::UiBuilder::new().max_rect(main_rect));
    egui::ScrollArea::vertical().id_salt("split-main").show(&mut main_ui, |ui| {
        egui::Frame::none().inner_margin(egui::Margin::symmetric(24.0, 18.0)).show(ui, |ui| {
            ui.set_max_width(960.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            main(ui)
        });
    });
    ui.allocate_rect(full, egui::Sense::hover());
}

/// A settings group card: an uppercase caption bar, then rows.
pub(super) fn group(ui: &mut egui::Ui, caption: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let r = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(caption.to_uppercase()).size(12.0).strong().color(pal().muted));
            });
            ui.painter().hline(r.response.rect.x_range(), r.response.rect.max.y, Stroke::new(1.0_f32, pal().border));
            add(ui);
        });
}

/// One setting row: bold title + muted hint, control right.
pub(super) fn setrow(ui: &mut egui::Ui, title: &str, hint: &str, control: impl FnOnce(&mut egui::Ui)) {
    let r = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).strong().color(pal().text).size(13.5));
                if !hint.is_empty() {
                    ui.label(RichText::new(hint).color(pal().muted).size(12.0));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        });
    });
    ui.painter().hline(r.response.rect.x_range(), r.response.rect.max.y, Stroke::new(1.0_f32, pal().row_line));
}

/// The concept's info box.
pub(super) fn info_box(ui: &mut egui::Ui, text: &str) {
    egui::Frame::none()
        .fill(pal().tile_blue.0)
        .stroke(Stroke::new(1.0_f32, sel_border()))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(14.0, 11.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(link_col()).size(13.0));
        });
}

/// A bordered table: header row on the panel tone, then
/// `rows` rows of `row_h` painted by `row` (index, row rect,
/// column x positions). The body scrolls when it overflows.
pub(super) fn table(
    ui: &mut egui::Ui,
    id: &str,
    cols: &[(&str, f32)],
    rows: usize,
    row_h: f32,
    max_h: f32,
    empty: &str,
    mut row: impl FnMut(&mut egui::Ui, usize, egui::Rect, &dyn Fn(usize) -> f32),
) {
    egui::Frame::none()
        .fill(table_col())
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let w = ui.available_width();
            let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, 36.0), egui::Sense::hover());
            ui.painter().rect_filled(hdr, egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 }, th_col());
            ui.painter().hline(hdr.x_range(), hdr.max.y - 0.5, Stroke::new(1.0_f32, pal().border));
            let outer_w = w;
            for (n, x) in cols {
                ui.painter().text(
                    egui::pos2(hdr.min.x + 14.0 + x * (w - 28.0), hdr.center().y),
                    egui::Align2::LEFT_CENTER,
                    *n,
                    egui::FontId::proportional(12.5),
                    text2(),
                );
            }
            if rows == 0 {
                egui::Frame::none().inner_margin(egui::Margin::symmetric(14.0, 14.0)).show(ui, |ui| {
                    ui.label(RichText::new(empty).color(pal().muted));
                });
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(max_h)
                .auto_shrink([false, true])
                .show_rows(ui, row_h, rows, |ui, range| {
                    // The header's grid, so values sit under
                    // their headings.
                    let w = outer_w;
                    for i in range {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), egui::Sense::hover());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 0.0, pal().nav_hov);
                        }
                        ui.painter().hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0_f32, pal().row_line));
                        let xs: Vec<f32> = cols.iter().map(|c| rect.min.x + 14.0 + c.1 * (w - 28.0)).collect();
                        let col_x = |k: usize| xs[k];
                        row(ui, i, rect, &col_x);
                    }
                });
        });
}

/// Paint text left-aligned at (x, row centre), truncated to `w`.
pub(super) fn cell(ui: &egui::Ui, x: f32, rect: egui::Rect, w: f32, text: impl Into<String>, col: Color32, size: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(size), col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w.max(8.0));
    let g = ui.ctx().fonts(|f| f.layout_job(job));
    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, col);
}

/// A pill painted inside a table cell.
pub(super) fn cell_pill(ui: &egui::Ui, x: f32, rect: egui::Rect, text: &str, fill: Color32, fg: Color32) -> egui::Rect {
    let font = egui::FontId::proportional(11.5);
    let tw = ui.ctx().fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), fg).size().x);
    let r = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 10.0), Vec2::new(tw + 18.0, 20.0));
    ui.painter().rect_filled(r, 10.0, fill);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    r
}

/// "1.2 GB"-style axis label for a byte value.
fn axis_label(v: f64) -> String {
    format_bytes(v.max(0.0) as u64)
}

/// The concept's daily stacked bar chart: upload (cup) on top of
/// download (cdown), a 4-step grid, y labels, date labels, and a
/// hover read-out of the day's exact numbers.
pub(super) fn daily_chart(ui: &mut egui::Ui, days: &[(String, u64, u64)], height: f32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, height + 22.0), egui::Sense::hover());
    let p = ui.painter().clone();
    let max = days.iter().map(|d| d.1 + d.2).max().unwrap_or(0).max(1) as f64;
    // A "nice" top: 1, 2 or 5 times a power of 1024-scaled unit.
    let unit = if max >= 1024f64.powi(3) { 1024f64.powi(3) } else if max >= 1024f64.powi(2) { 1024f64.powi(2) } else { 1024.0 };
    let m = max / unit;
    let mag = 10f64.powf(m.log10().floor());
    let nice = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|k| k * mag).find(|v| *v >= m).unwrap_or(10.0 * mag);
    let top = nice * unit;
    let plot = egui::Rect::from_min_max(egui::pos2(rect.min.x + 58.0, rect.min.y + 4.0), egui::pos2(rect.max.x, rect.max.y - 22.0));
    for k in 0..=4 {
        let f = k as f32 / 4.0;
        let y = plot.max.y - plot.height() * f;
        let line = if k == 0 { ctrlb() } else { pal().row_line };
        p.hline(plot.x_range(), y, Stroke::new(1.0_f32, line));
        p.text(egui::pos2(plot.min.x - 8.0, y), egui::Align2::RIGHT_CENTER, axis_label(top * f as f64), egui::FontId::proportional(11.0), muted2());
    }
    if days.is_empty() {
        p.text(plot.center(), egui::Align2::CENTER_CENTER, "No usage recorded yet", egui::FontId::proportional(13.0), pal().muted);
        return;
    }
    let n = days.len();
    // Each day gets an equal slot; the bar is centred in it
    // and never wider than 30 pt, so a short period does not
    // turn into a few giant blocks.
    let slot = plot.width() / n as f32;
    let gap = if n > 14 { 4.0 } else { 10.0 };
    let bw = (slot - gap).clamp(2.0, 30.0);
    let hover = ui.input(|i| i.pointer.hover_pos());
    let step = if n > 14 { 5 } else { 1 };
    let mut tip: Option<(egui::Pos2, String)> = None;
    for (i, (date, down, up)) in days.iter().enumerate() {
        let x0 = plot.min.x + i as f32 * slot + (slot - bw) / 2.0;
        let col = egui::Rect::from_min_max(
            egui::pos2(plot.min.x + i as f32 * slot, plot.min.y),
            egui::pos2(plot.min.x + (i + 1) as f32 * slot, plot.max.y),
        );
        let hd = plot.height() * (*down as f64 / top) as f32;
        let hu = plot.height() * (*up as f64 / top) as f32;
        let hovered = hover.map(|h| col.contains(h)).unwrap_or(false);
        let dim = hover.map(|h| plot.contains(h)).unwrap_or(false) && !hovered;
        let a = if dim { 0.45 } else { 1.0 };
        if hd > 0.0 {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, plot.max.y - hd), egui::pos2(x0 + bw, plot.max.y)), 0.0, chart_down().gamma_multiply(a));
        }
        if hu > 0.0 {
            let top_y = plot.max.y - hd - 2.0;
            p.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x0, top_y - hu), egui::pos2(x0 + bw, top_y)),
                egui::Rounding { nw: 4.0_f32.min(bw / 2.0), ne: 4.0_f32.min(bw / 2.0), sw: 0.0, se: 0.0 },
                chart_up().gamma_multiply(a),
            );
        }
        if i % step == 0 {
            let short = date.get(5..).unwrap_or(date);
            p.text(egui::pos2(x0 + bw / 2.0, plot.max.y + 12.0), egui::Align2::CENTER_CENTER, short, egui::FontId::proportional(11.0), muted2());
        }
        if hovered {
            tip = Some((
                egui::pos2(x0 + bw / 2.0, plot.max.y - hd - hu - 8.0),
                format!("{date}  \u{00b7}  Download {}  \u{00b7}  Upload {}", format_bytes(*down), format_bytes(*up)),
            ));
        }
    }
    if let Some((at, text)) = tip {
        let g = ui.ctx().fonts(|f| f.layout_no_wrap(text, egui::FontId::proportional(12.0), pal().text));
        let mut r = egui::Rect::from_center_size(egui::pos2(at.x, at.y - 14.0), g.size() + Vec2::new(16.0, 10.0));
        let dx = (rect.min.x - r.min.x).max(0.0) - (r.max.x - rect.max.x).max(0.0);
        r = r.translate(Vec2::new(dx, (rect.min.y - r.min.y).max(0.0)));
        p.rect_filled(r, 6.0, menu_col());
        p.rect_stroke(r, 6.0, Stroke::new(1.0_f32, ctrlb()));
        p.galley(r.min + Vec2::new(8.0, 5.0), g, pal().text);
    }
}

/// Chart legend chips (Download / Upload).
pub(super) fn chart_legend(ui: &mut egui::Ui) {
    for (c, l) in [(chart_down(), "Download"), (chart_up(), "Upload")] {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, c);
        ui.label(RichText::new(l).size(12.0).color(text2()));
        ui.add_space(6.0);
    }
}

/// Ranked apps with horizontal bars, totals and shares.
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

/// A plain card with a bold 14 px title.
fn titled_card(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui), add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(16.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(14.0).strong().color(pal().text));
                ui.add_space(12.0);
                right(ui);
            });
            ui.add_space(8.0);
            add(ui);
        });
}

impl FluxApp {
    // -----------------------------------------------------------
    // Statistics
    // -----------------------------------------------------------
    pub(super) fn statistics_page(&mut self, ui: &mut egui::Ui) {
        // Period: the whole calendar month (default, every day
        // of it on the chart, future days empty), or the last
        // 7 / 30 days.
        let cur = match self.stats_days {
            7 => 1,
            30 => 2,
            _ => 0,
        };
        page_head(ui, "stats", "yellow", "Statistics", |ui| {
            ui.label(RichText::new("Traffic history and the apps behind it.").color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(i) = segmented(ui, &["This month", "7 days", "30 days"], cur, false) {
                    self.stats_days = [0, 7, 30][i];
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
        let sd: u64 = days.iter().map(|d| d.1).sum();
        let su: u64 = days.iter().map(|d| d.2).sum();
        let peak = days.iter().max_by_key(|d| d.1 + d.2).cloned();
        let (md, mu) = self.stats.current_month();
        let apps = if cur == 0 { self.stats.apps_current_month() } else { self.stats.apps_last_days(n as i64) };
        // The monthly quota (what the Monthly Usage page used to
        // show): used / left / cap of the current cycle.
        // Which network the quota card counts: the connected
        // one by default, any network the user picks, or all.
        let cycle_from = self.cycle_start().unwrap_or_default();
        let per_net = self.net_usage.totals_since(&cycle_from);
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
                let (st, fill, fg) = if frac >= 1.0 {
                    ("Reached", danger_bg(), danger_text())
                } else if frac >= 0.8 {
                    ("Close", warn_bg(), warn_text())
                } else {
                    ("OK", pal().tile_green.0, ok_text())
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
                titled_card(ui, "Daily usage", chart_legend, |ui| daily_chart(ui, &days, 220.0));
                ui.add_space(12.0);
                titled_card(ui, &format!("Top applications \u{00b7} {pn}"), |_| {}, |ui| top_apps(ui, &apps, 8));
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
    // Rules
    // -----------------------------------------------------------
    pub(super) fn rules_page(&mut self, ui: &mut egui::Ui) {
        let mut rules = self.rules.all();
        rules.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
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
                            } else {
                                pill(ui, "Limit", warn_bg(), warn_text());
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(egui::Label::new(RichText::new(&r.name).strong().color(pal().text)).truncate());
                                let what = if r.blocked {
                                    "All traffic blocked".to_string()
                                } else {
                                    format!("In {} \u{00b7} Out {}", limit_label(r.limit_down_kbps), limit_label(r.limit_up_kbps))
                                };
                                ui.label(RichText::new(what).size(12.0).color(pal().muted));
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
                            ui.label(RichText::new("Profile").color(pal().muted));
                            ui.label(RichText::new(profile).color(pal().text));
                            ui.end_row();
                        });
                    });
                let plain = if cur.blocked {
                    format!("In plain words: {} cannot connect; Windows Firewall blocks it.", cur.name)
                } else {
                    let d = cur.limit_down_kbps.map(|v| format!("download to {}", limit_label(Some(v))));
                    let u = cur.limit_up_kbps.map(|v| format!("upload to {}", limit_label(Some(v))));
                    let parts: Vec<String> = [d, u].into_iter().flatten().collect();
                    if parts.is_empty() {
                        format!("In plain words: {} has no limit.", cur.name)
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
            self.commit_rule(r, cur.blocked);
            self.rules_sel = None;
        }
    }

    // -----------------------------------------------------------
    // Profiles
    // -----------------------------------------------------------
    pub(super) fn profiles_page(&mut self, ui: &mut egui::Ui) {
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
                ui.columns(3, |c| {
                    kpi_card(&mut c[0], "Limits", &n_lim.to_string(), pal().text, "apps with a speed limit");
                    kpi_card(&mut c[1], "Blocks", &n_blk.to_string(), pal().text, "apps blocked in the firewall");
                    kpi_card(&mut c[2], "Switching", "Manual", pal().text, "from here, the sidebar or the Profiles menu");
                });
                if cur == ProfileId::Unrestricted {
                    info_box(ui, "Unrestricted is the no-limits mode: activating it clears its own set, so it never holds rules.");
                }
                let cols = [("Application", 0.0), ("Limit In", 0.45), ("Limit Out", 0.62), ("Access", 0.80)];
                ui.label(RichText::new(format!("Rules in this profile \u{00b7} {}", rules.len())).strong().color(pal().text));
                let rules_c = rules.clone();
                table(ui, "prof-rules", &cols, rules_c.len(), 40.0, 360.0, "No rules in this profile.", |ui, i, rect, x| {
                    let r = &rules_c[i];
                    cell(ui, x(0), rect, x(1) - x(0) - 8.0, r.name.clone(), pal().text, 13.0);
                    for (k, v) in [(1usize, r.limit_down_kbps), (2usize, r.limit_up_kbps)] {
                        let (t, c) = match v {
                            Some(_) => (limit_label(v), warn_text()),
                            None => ("\u{2014}".to_string(), muted2()),
                        };
                        cell(ui, x(k), rect, 120.0, t, c, 13.0);
                    }
                    if r.blocked {
                        cell_pill(ui, x(3), rect, "Block", danger_bg(), danger_text());
                    } else {
                        cell_pill(ui, x(3), rect, "Allow", pal().tile_green.0, ok_text());
                    }
                });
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
    // Firewall
    // -----------------------------------------------------------
    pub(super) fn firewall_page(&mut self, ui: &mut egui::Ui) {
        page_head(ui, "fw", "green", "Firewall", |ui| {
            ui.label(RichText::new("Apps blocked through Windows Firewall rules.").color(pal().muted));
        });
        let mut blocked: Vec<Rule> = self.rules.all().into_iter().filter(|r| r.blocked).collect();
        blocked.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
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
                cell(ui, x(1), rect, x(2) - x(1) - 8.0, r.exe_path.clone(), pal().muted, 12.0);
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
    // Connections
    // -----------------------------------------------------------
    pub(super) fn connections_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_connections(&ctx);
        page_head(ui, "conn", "teal", "Connections", |ui| {
            ui.label(RichText::new("Every open TCP and UDP socket, by process.").color(pal().muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                search_box(ui, &mut self.conn_search, "Filter by app, address, port or state", 280.0);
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
        content_frame(ui, |ui| {
            ui.columns(4, |c| {
                kpi_card(&mut c[0], "TCP", &tcp.to_string(), tone("blue"), "reliable links: web, downloads, chat");
                kpi_card(&mut c[1], "UDP", &(all.len() - tcp).to_string(), tone("teal"), "fast, no-handshake: games, calls, DNS");
                kpi_card(&mut c[2], "Established", &est.to_string(), ok_text(), "open right now and talking");
                kpi_card(&mut c[3], "Listening", &lis.to_string(), pal().text, "waiting for others to connect in");
            });
            ui.add_space(12.0);
            let cols = [("Application", 0.0), ("Protocol", 0.22), ("Local", 0.30), ("Remote host", 0.47), ("State", 0.82), ("PID", 0.93)];
            let h = ui.available_height() - 8.0;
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
                cell(ui, x(1), rect, 60.0, if c.row.tcp { "TCP" } else { "UDP" }, if c.row.tcp { tone("blue") } else { tone("teal") }, 12.5);
                cell(ui, x(2), rect, x(3) - x(2) - 8.0, endpoint(&c.row.local), pal().text, 12.5);
                super::apps_page::remote_cell(ui.painter(), egui::pos2(x(3), rect.center().y), c.row.remote.as_ref(), x(4) - x(3) - 8.0);
                let st_col = match c.row.state {
                    "Established" => ok_text(),
                    "" | "Listen" => pal().muted,
                    _ => warn_text(),
                };
                cell(ui, x(4), rect, x(5) - x(4) - 8.0, conn_state_label(c.row.state), st_col, 12.5);
                cell(ui, x(5), rect, 80.0, c.row.pid.to_string(), pal().muted, 12.5);
            });
        });
        self.conn_cache = Some((stamp, all));
    }

    // -----------------------------------------------------------
    // Options
    // -----------------------------------------------------------
    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        page_head(ui, "opts", "muted", "Options", |_| {});
        const TABS: [(&str, &str, &str); 4] = [
            ("General", "opts", "blue"),
            ("Monthly quota", "quota", "orange"),
            ("Appearance", "sun", "purple"),
            ("Data & about", "info", "teal"),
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
                match tab {
                    0 => {
                        group(ui, "Taskbar", |ui| {
                            setrow(ui, "Taskbar speed strip", "Live download and upload speeds docked next to the tray clock", |ui| {
                                Self::toggle_switch(ui, &mut self.show_strip);
                            });
                            setrow(ui, "Font", "The typeface of the speed text", |ui| {
                                egui::ComboBox::from_id_salt("dock-face").width(200.0).selected_text(self.dock_font.face.as_str()).show_ui(ui, |ui| {
                                    for f in DOCK_FACES {
                                        ui.selectable_value(&mut self.dock_font.face, f.to_string(), f);
                                    }
                                });
                            });
                            setrow(ui, "Text size", "Relative to the taskbar's height", |ui| {
                                let opts = [("Small", 46u8), ("Medium", 56), ("Large", 66), ("Huge", 76)];
                                let cur = opts.iter().position(|o| o.1 == self.dock_font.size_pct).unwrap_or(1);
                                let names: Vec<&str> = opts.iter().map(|o| o.0).collect();
                                if let Some(i) = segmented(ui, &names, cur, true) {
                                    self.dock_font.size_pct = opts[i].1;
                                }
                            });
                            setrow(ui, "Style", "Bold and italic", |ui| {
                                // Right-to-left: reads "Bold [ ]  Italic [ ]".
                                Self::toggle_switch(ui, &mut self.dock_font.italic);
                                ui.label(RichText::new("Italic").color(text2()));
                                ui.add_space(14.0);
                                Self::toggle_switch(ui, &mut self.dock_font.bold);
                                ui.label(RichText::new("Bold").color(text2()));
                            });
                        });
                        group(ui, "Units", |ui| {
                            setrow(ui, "Speed units", "How rates are shown everywhere", |ui| {
                                if let Some(i) = segmented(ui, &["KB/s", "Kbit/s"], if self.use_bits { 1 } else { 0 }, true) {
                                    self.use_bits = i == 1;
                                }
                            });
                        });
                    }
                    1 => {
                        group(ui, "Monthly quota", |ui| {
                            setrow(ui, "Quota size", "Your data cap for one cycle", |ui| {
                                if cbutton(ui, "Edit\u{2026}", false, false).clicked() {
                                    edit_quota = true;
                                }
                                ui.label(RichText::new(quota_label(self.monthly_limit_gb)).strong().color(pal().text));
                            });
                            setrow(ui, "Cycle start", "The day of the month the counter resets", |ui| {
                                ui.label(RichText::new(format!("Day {}", self.cycle_day)).strong().color(pal().text));
                            });
                        });
                    }
                    2 => {
                        group(ui, "Theme", |ui| {
                            setrow(ui, "Theme", "Changes the whole app right away", |ui| {
                                if let Some(i) = segmented(ui, &["Light", "Dark"], if self.light_mode { 0 } else { 1 }, true) {
                                    self.light_mode = i == 0;
                                    self.theme_dirty = true;
                                }
                            });
                        });
                    }
                    _ => {
                        group(ui, "Data", |ui| {
                            setrow(ui, "Data folder", &format!("Rules and usage statistics: {}", self.data_dir.display()), |ui| {
                                if cbutton(ui, "Open folder", false, false).clicked() {
                                    fluxlimiter::shell_actions::open_folder(&self.data_dir);
                                }
                            });
                        });
                        let avatar = self.dev_avatar_tex(ui.ctx());
                        group(ui, "About", |ui| {
                            setrow(ui, &format!("FluxLimiter v{}", env!("CARGO_PKG_VERSION")), "A NetLimiter-like traffic monitor and limiter for Windows, written in Rust.", |ui| {
                                if cbutton(ui, "GitHub repository", false, false).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://github.com/mo3gza39/FluxLimiter"));
                                }
                            });
                            // The developer's signature: a 44 pt round
                            // picture, then who made it.
                            egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    if let Some(t) = &avatar {
                                        let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
                                        egui::Image::new((t.id(), r.size())).rounding(22.0).paint_at(ui, r);
                                        ui.painter().circle_stroke(r.center(), 22.0, Stroke::new(1.0_f32, ctrlb()));
                                        ui.add_space(6.0);
                                    }
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.label(RichText::new("Developed by").size(12.0).color(pal().muted));
                                        ui.label(RichText::new(DEV_NAME).strong().size(13.5).color(pal().text));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if cbutton(ui, "GitHub profile", false, false).clicked() {
                                            ui.ctx().open_url(egui::OpenUrl::new_tab(DEV_URL));
                                        }
                                    });
                                });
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

    /// The menu bar: File / Rules / Profiles / View / Tools /
    /// Help, and the theme switch on the right.
    pub(super) fn menubar(&mut self, ctx: &egui::Context) {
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
                            std::process::exit(0);
                        }
                        menu_divider(ui);
                        if menu_row_k(ui, "", "Exit", "Alt+F4", false, true) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
                            self.show_about = true;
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
    pub(super) fn statusbar(&mut self, ctx: &egui::Context) {
        // The network name comes from a short-lived background
        // query, refreshed at most every 20 s.
        if self.net_info_at.map_or(true, |t| t.elapsed() > std::time::Duration::from_secs(20)) {
            self.net_info_at = Some(Instant::now());
            spawn_net_info_refresh(&self.net_info);
        }
        let net = self.net_info.lock().ok().and_then(|g| g.clone());
        let (connected, local, running, err) = self
            .engine_view
            .lock()
            .map(|v| (v.connected, v.local, v.running, v.error.clone()))
            .unwrap_or((false, false, false, None));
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
                    if let Some((name, up)) = &net {
                        parts.push(if *up { name.clone() } else { format!("{name} (disconnected)") });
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
                        } else if connected {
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
    pub(super) fn dev_avatar_tex(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.dev_avatar.is_none() {
            let rgba = b85_decode(include_str!("../assets/dev_avatar_rgba.b85"));
            if rgba.len() == 96 * 96 * 4 {
                let image = egui::ColorImage::from_rgba_unmultiplied([96, 96], &rgba);
                self.dev_avatar = Some(ctx.load_texture("dev-avatar", image, egui::TextureOptions::LINEAR));
            }
        }
        self.dev_avatar.clone()
    }

    /// The About window (Help menu, sidebar).
    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        // The real app icon, loaded once as a texture (the same
        // RGBA bytes as the window icon).
        if self.logo.is_none() {
            let rgba = b85_decode(include_str!("../assets/icon_rgba.b85"));
            if rgba.len() == 64 * 64 * 4 {
                let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], &rgba);
                self.logo = Some(ctx.load_texture("fluxlimiter-logo", image, egui::TextureOptions::default()));
            }
        }
        let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new("About FluxLimiter")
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
                ui.set_width(340.0);
                // Header: the title, and a round glass close button.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("About FluxLimiter").size(14.0).color(pal().muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if glass_close(ui).clicked() {
                            open = false;
                        }
                    });
                });
                ui.add_space(6.0);
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0_f32, pal().row_line));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if let Some(t) = &self.logo {
                        ui.add(egui::Image::new((t.id(), Vec2::splat(40.0))));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("FluxLimiter").size(18.0).strong().color(pal().text));
                        ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(pal().muted));
                    });
                });
                ui.add_space(10.0);
                ui.label(RichText::new("A NetLimiter-like traffic monitor and limiter for Windows, written in Rust. Limits are enforced by the built-in WinDivert engine while FluxLimiter runs as administrator; blocking applies a Windows Firewall rule.").color(text2()).size(12.5));
                ui.add_space(12.0);
                if cbutton(ui, "GitHub repository", false, false).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://github.com/mo3gza39/FluxLimiter"));
                }
            });
        if !open {
            self.show_about = false;
        }
    }
}

impl FluxApp {
    /// The newer version found by the last check, if any.
    pub(super) fn update_ready_version(&self) -> Option<String> {
        match &*self.upd.lock().unwrap() {
            updater::Phase::Available(r) | updater::Phase::Downloading(r, ..) | updater::Phase::Ready(r) => Some(r.version.clone()),
            _ => None,
        }
    }

    /// Help > Check for updates (or "Update to X"): open the
    /// window, checking first unless an update is already known.
    pub(super) fn check_updates_now(&mut self) {
        self.upd_popup = true;
        self.upd_manual = true;
        if self.update_ready_version().is_none() {
            let ctx = self.ctx_handle.clone();
            updater::check(&self.upd, move || ctx.request_repaint());
        }
    }

    /// The daily background check; the window opens by itself
    /// only for a version the user hasn't skipped.
    pub(super) fn update_tick(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now.saturating_sub(self.last_update_check) >= 24 * 3600 {
            self.last_update_check = now;
            self.persist_settings();
            self.upd_manual = false;
            let ctx = self.ctx_handle.clone();
            updater::check(&self.upd, move || ctx.request_repaint());
        }
        if !self.upd_popup && !self.upd_manual {
            if let updater::Phase::Available(r) = &*self.upd.lock().unwrap() {
                if r.version != self.skip_version && !self.upd_seen {
                    self.upd_popup = true;
                }
            }
        }
    }

    /// Read Windows' per-network record in the background: 31
    /// days at startup, then today and yesterday every hour.
    pub(super) fn net_import_tick(&mut self) {
        if let Some(rows) = self.net_import.lock().ok().and_then(|mut j| j.take()) {
            self.net_usage.merge_windows(rows);
        }
        let due = self.net_import_at.map_or(true, |t| t.elapsed() >= Duration::from_secs(3600));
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

    pub(super) fn update_window(&mut self, ctx: &egui::Context) {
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
            (Some("download"), updater::Phase::Available(r)) => updater::download(&self.upd, r.clone(), repaint),
            (Some("retry"), _) => updater::check(&self.upd, repaint),
            (Some("skip"), updater::Phase::Available(r)) => {
                self.skip_version = r.version.clone();
                self.persist_settings();
                open = false;
            }
            (Some("restart"), _) => match updater::restart_now() {
                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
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

/// A round "glass" close button: a translucent disc with a
/// soft top highlight and a hairline rim; the X turns red on
/// hover.
pub(super) fn glass_close(ui: &mut egui::Ui) -> egui::Response {
    // Same look as the table's gear button: a 28 px rounded
    // square on the inner card tone with the control border.
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Close");
    let hov = resp.hovered();
    let p = ui.painter();
    p.rect_filled(r, 6.0, if hov { pal().tile } else { pal().card_inner });
    p.rect_stroke(r, 6.0, Stroke::new(1.0_f32, ctrlb()));
    icons::paint(p, "close", r.shrink(8.0), if hov { danger_text() } else { text2() }, 2.0);
    resp
}

/// The developer's signature (Options > Data & about).
pub(super) const DEV_NAME: &str = "mo3gza39";
pub(super) const DEV_URL: &str = "https://github.com/mo3gza39";

/// A concept menu item: a 14 px marker column (check / dot),
/// the label, and a muted shortcut on the right.
pub(super) fn menu_row_k(ui: &mut egui::Ui, mark: &str, text: &str, key: &str, danger: bool, enabled: bool) -> bool {
    menu_row_inner(ui, mark, None, text, key, danger, enabled)
}

/// A menu item led by a concept icon in its tone (the
/// right-click menu's look).
pub(super) fn menu_row_i(ui: &mut egui::Ui, icon: &str, tone_name: &str, text: &str, key: &str, danger: bool, enabled: bool) -> bool {
    menu_row_inner(ui, "", Some((icon, tone_name)), text, key, danger, enabled)
}

fn menu_row_inner(
    ui: &mut egui::Ui,
    mark: &str,
    icon: Option<(&str, &str)>,
    text: &str,
    key: &str,
    danger: bool,
    enabled: bool,
) -> bool {
    let w = ui.available_width().max(220.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, if danger { danger_bg() } else { pal().nav_sel });
    }
    let fg = if !enabled {
        pal().muted.gamma_multiply(0.55)
    } else if danger {
        danger_text()
    } else {
        pal().text
    };
    if !mark.is_empty() {
        ui.painter().text(egui::pos2(rect.min.x + 15.0, rect.center().y), egui::Align2::CENTER_CENTER, mark, egui::FontId::proportional(12.0), tone("blue"));
    }
    if let Some((name, t)) = icon {
        let col = if enabled { tone(t) } else { tone(t).gamma_multiply(0.45) };
        let ir = egui::Rect::from_center_size(egui::pos2(rect.min.x + 15.0, rect.center().y), Vec2::splat(15.0));
        icons::paint(ui.painter(), name, ir, col, 1.8);
    }
    ui.painter().text(egui::pos2(rect.min.x + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(13.0), fg);
    if !key.is_empty() {
        ui.painter().text(egui::pos2(rect.max.x - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, key, egui::FontId::proportional(11.0), muted2());
    }
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
