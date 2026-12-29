//! Shared UI widgets and page submodules (every page except Applications).

mod chrome;
mod connections;
mod dialogs;
mod firewall;
pub(crate) mod issues;
mod profiles;
mod quick_panel;
mod rules;
mod settings;
mod statistics;

use crate::apps_page::page_bar;
use crate::*;

// ---------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------

/// The page head bar: tone icon, 18 px title, then `extra`
/// (muted text, segmented controls, buttons) to the right.
pub(crate) fn page_head(ui: &mut egui::Ui, icon: &str, tone_name: &str, title: &str, extra: impl FnOnce(&mut egui::Ui)) {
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
pub(crate) fn kpi_card(ui: &mut egui::Ui, label: &str, value: &str, value_col: Color32, sub: &str) {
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
pub(crate) fn segmented(ui: &mut egui::Ui, items: &[&str], current: usize, solid: bool) -> Option<usize> {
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
pub(crate) fn cbutton(ui: &mut egui::Ui, text: &str, primary: bool, danger: bool) -> egui::Response {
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
pub(crate) fn pill(ui: &mut egui::Ui, text: &str, fill: Color32, fg: Color32) {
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
pub(crate) fn side_item(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let mut frame = egui::Frame::none()
        .fill(if selected { pal().nav_sel } else { pal().card })
        .stroke(Stroke::new(1.0_f32, if selected { sel_border() } else { pal().border }))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .begin(ui);
    frame.content_ui.set_width(frame.content_ui.available_width());
    add(&mut frame.content_ui);
    let rect = frame.content_ui.min_rect().expand2(Vec2::new(12.0, 10.0));
    let id = frame.content_ui.id().with("side");
    let resp = ui.interact(rect, id, egui::Sense::click());
    if !selected && resp.hovered() {
        frame.frame.fill = pal().nav_hov;
    }
    frame.end(ui);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The split layout: a side panel of `side_w` (side tone,
/// right line) and the main column.
pub(crate) fn split(ui: &mut egui::Ui, side_w: f32, side: impl FnOnce(&mut egui::Ui), main: impl FnOnce(&mut egui::Ui)) {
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
pub(crate) fn group(ui: &mut egui::Ui, caption: &str, add: impl FnOnce(&mut egui::Ui)) {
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
pub(crate) fn setrow(ui: &mut egui::Ui, title: &str, hint: &str, control: impl FnOnce(&mut egui::Ui)) {
    let r = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                control(ui);
                ui.add_space(16.0);
                let left_w = ui.available_width().max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.set_max_width(left_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(title).strong().color(pal().text).size(13.5));
                        if !hint.is_empty() {
                            ui.add(egui::Label::new(RichText::new(hint).color(pal().muted).size(12.0)).wrap());
                        }
                    },
                );
            });
        });
    });
    ui.painter().hline(r.response.rect.x_range(), r.response.rect.max.y, Stroke::new(1.0_f32, pal().row_line));
}

/// One setting row with an 18x18 leading icon, bold title + wrapped muted hint, and right-aligned control.
pub(crate) fn setrow_icon(
    ui: &mut egui::Ui,
    icon: &str,
    tone_name: &str,
    title: &str,
    hint: &str,
    control: impl FnOnce(&mut egui::Ui),
) {
    let r = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                control(ui);
                ui.add_space(16.0);
                let left_w = ui.available_width().max(140.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                        icons::paint(ui.painter(), icon, ir, tone(tone_name), 1.8);
                        ui.add_space(10.0);
                        let text_w = (left_w - 30.0).max(100.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_w, 0.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_max_width(text_w);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(RichText::new(title).strong().color(pal().text).size(13.5));
                                if !hint.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(hint).color(pal().muted).size(12.0)).wrap());
                                }
                            },
                        );
                    },
                );
            });
        });
    });
    ui.painter().hline(r.response.rect.x_range(), r.response.rect.max.y, Stroke::new(1.0_f32, pal().row_line));
}

/// The concept's info box.
pub(crate) fn info_box(ui: &mut egui::Ui, text: &str) {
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
pub(crate) fn table(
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
pub(crate) fn cell(ui: &egui::Ui, x: f32, rect: egui::Rect, w: f32, text: impl Into<String>, col: Color32, size: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), egui::FontId::proportional(size), col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w.max(8.0));
    let g = ui.ctx().fonts(|f| f.layout_job(job));
    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, col);
}

/// A pill painted inside a table cell.
pub(crate) fn cell_pill(ui: &egui::Ui, x: f32, rect: egui::Rect, text: &str, fill: Color32, fg: Color32) -> egui::Rect {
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

/// The concept's interactive daily stacked bar chart: upload (cup) on top of
/// download (cdown), a 4-step grid, y labels, date labels, hover read-out,
/// and clickable day selection (`Statistics.dc.html`).
pub(crate) fn daily_chart(
    ui: &mut egui::Ui,
    days: &[(String, u64, u64)],
    height: f32,
    selected: Option<usize>,
) -> Option<usize> {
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
        return None;
    }
    let n = days.len();
    let slot = plot.width() / n as f32;
    let gap = if n > 14 { 4.0 } else { 10.0 };
    let bw = (slot - gap).clamp(2.0, 30.0);
    let hover = ui.input(|i| i.pointer.hover_pos());
    let step = if n > 14 { 5 } else { 1 };
    let mut tip: Option<(egui::Pos2, String)> = None;
    let mut clicked_day: Option<usize> = None;
    for (i, (date, down, up)) in days.iter().enumerate() {
        let x0 = plot.min.x + i as f32 * slot + (slot - bw) / 2.0;
        let col = egui::Rect::from_min_max(
            egui::pos2(plot.min.x + i as f32 * slot, plot.min.y),
            egui::pos2(plot.min.x + (i + 1) as f32 * slot, plot.max.y + 20.0),
        );
        let resp = ui
            .interact(col, ui.id().with(("daily-bar", i)), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            clicked_day = Some(i);
        }
        let is_sel = selected == Some(i);
        if is_sel {
            let halo = egui::Rect::from_min_max(
                egui::pos2(plot.min.x + i as f32 * slot + 1.0, plot.min.y),
                egui::pos2(plot.min.x + (i + 1) as f32 * slot - 1.0, plot.max.y),
            );
            p.rect_filled(halo, 4.0, pal().nav_hov);
        }
        let hd = plot.height() * (*down as f64 / top) as f32;
        let hu = plot.height() * (*up as f64 / top) as f32;
        let hovered = hover.map(|h| col.contains(h)).unwrap_or(false);
        let dim = if let Some(sel) = selected {
            sel != i && !hovered
        } else {
            hover.map(|h| plot.contains(h)).unwrap_or(false) && !hovered
        };
        let a = if dim { 0.42 } else { 1.0 };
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
        if i % step == 0 || is_sel {
            let short = date.get(5..).unwrap_or(date);
            p.text(
                egui::pos2(x0 + bw / 2.0, plot.max.y + 12.0),
                egui::Align2::CENTER_CENTER,
                short,
                egui::FontId::proportional(11.0),
                if is_sel { pal().text } else { muted2() },
            );
        }
        if hovered {
            tip = Some((
                egui::pos2(x0 + bw / 2.0, plot.max.y - hd - hu - 8.0),
                format!("{date}  \u{00b7}  Download {}  \u{00b7}  Upload {}  (click to filter)", format_bytes(*down), format_bytes(*up)),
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
    clicked_day
}

/// Chart legend chips (Download / Upload).
pub(crate) fn chart_legend(ui: &mut egui::Ui) {
    for (c, l) in [(chart_down(), "Download"), (chart_up(), "Upload")] {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, c);
        ui.label(RichText::new(l).size(12.0).color(text2()));
        ui.add_space(6.0);
    }
}

pub(super) fn titled_card(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui), add: impl FnOnce(&mut egui::Ui)) {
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
/// A round "glass" close button: a translucent disc with a
/// soft top highlight and a hairline rim; the X turns red on
/// hover.
pub(crate) fn glass_close(ui: &mut egui::Ui) -> egui::Response {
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
pub(crate) const DEV_NAME: &str = "mo3gza39";
pub(crate) const DEV_URL: &str = "https://github.com/mo3gza39";

/// A concept menu item: a 14 px marker column (check / dot),
/// the label, and a muted shortcut on the right.
pub(crate) fn menu_row_k(ui: &mut egui::Ui, mark: &str, text: &str, key: &str, danger: bool, enabled: bool) -> bool {
    menu_row_inner(ui, mark, None, text, key, danger, enabled)
}

/// A menu item led by a concept icon in its tone (the
/// right-click menu's look).
pub(crate) fn menu_row_i(ui: &mut egui::Ui, icon: &str, tone_name: &str, text: &str, key: &str, danger: bool, enabled: bool) -> bool {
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

/// Paint a smooth gradient area sparkline (`Mesh` + anti-aliased line) inside `rect`.
pub(crate) fn paint_sparkline_mesh(
    painter: &egui::Painter,
    rect: egui::Rect,
    samples: &[f32],
    color: Color32,
    stroke_width: f32,
) {
    if samples.len() < 2 {
        return;
    }
    let peak = samples.iter().copied().fold(1.0_f32, f32::max);
    let n = samples.len();
    let w = rect.width().max(1.0);
    let h = rect.height().max(4.0);
    let step = w / (n - 1) as f32;
    let base_y = rect.max.y;
    let top_col = color.gamma_multiply(0.24);
    let bot_col = Color32::TRANSPARENT;
    let mut pts = Vec::with_capacity(n);
    let mut mesh = egui::Mesh::default();
    for (i, &v) in samples.iter().enumerate() {
        let x = rect.min.x + step * i as f32;
        let frac = (v / peak).clamp(0.0, 1.0);
        let y = base_y - 2.0 - frac * (h - 4.0);
        pts.push(egui::pos2(x, y));
        mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(x, y),
            uv: egui::epaint::WHITE_UV,
            color: top_col,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(x, base_y),
            uv: egui::epaint::WHITE_UV,
            color: bot_col,
        });
        if i > 0 {
            let prev = ((i - 1) * 2) as u32;
            let curr = (i * 2) as u32;
            mesh.add_triangle(prev, prev + 1, curr);
            mesh.add_triangle(curr, prev + 1, curr + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(pts, Stroke::new(stroke_width, color)));
}
