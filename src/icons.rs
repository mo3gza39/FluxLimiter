//! The concept icon set (24-unit stroke icons, round caps and
//! joins), drawn as vectors with the egui painter so they stay
//! sharp at every size and in both themes. Each icon is the
//! same SVG path data the design concept uses; a tiny parser
//! flattens it once into polylines (cached), and painting
//! scales those into the target rect.

use eframe::egui::{self, Color32, Pos2, Stroke};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Icon name -> SVG path data (24x24 viewBox).
const PATHS: &[(&str, &str)] = &[
    ("limit", "M4 16a8 8 0 1 1 16 0M12 16l4.5-4.5"),
    ("block", "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM6.5 6.5l11 11"),
    ("allow", "M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6zM9 12l2 2 4-4"),
    ("rules", "M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01"),
    ("quota", "M12 3a9 9 0 1 0 9 9h-9z"),
    ("stats", "M5 20V11M12 20V4M19 20v-7"),
    ("fw", "M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6z"),
    // A cog: eight teeth around a hub (the old "sun" rays
    // read as brightness, not settings).
    ("opts", "M19.02 9.99L21.9 10.61L21.9 13.39L19.02 14.01L18.38 15.54L19.99 18.02L18.02 19.99L15.54 18.38L14.01 19.02L13.39 21.9L10.61 21.9L9.99 19.02L8.46 18.38L5.98 19.99L4.01 18.02L5.62 15.54L4.98 14.01L2.1 13.39L2.1 10.61L4.98 9.99L5.62 8.46L4.01 5.98L5.98 4.01L8.46 5.62L9.99 4.98L10.61 2.1L13.39 2.1L14.01 4.98L15.54 5.62L18.02 4.01L19.99 5.98L18.38 8.46zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z"),
    ("conn", "M5 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM19 2.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM19 16.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM7.3 11l9.4-4.8M7.3 13l9.4 4.8"),
    ("prof", "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8zM4 20c1-4 4-6 8-6s7 2 8 6"),
    ("all", "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z"),
    ("sys", "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4"),
    ("idle", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"),
    ("search", "M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14zM20 20l-4-4"),
    ("sun", "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8zM12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"),
    ("moon", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"),
    ("info", "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18zM12 11v6M12 7.5h.01"),
    ("wifi", "M2 9c6-5.5 14-5.5 20 0M5 12.5c4-3.5 10-3.5 14 0M8.5 16c2-1.7 5-1.7 7 0M12 19.5h.01"),
    ("cal", "M4 6h16v14H4zM4 10h16M8 3v4M16 3v4"),
    ("edit", "M4 20h4L19 9l-4-4L4 16z"),
    ("user", "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8zM4 20c1-4 4-6 8-6s7 2 8 6"),
    // Profiles: gamepad, briefcase, balance scale, infinity,
    // and sliders for "Manage profiles".
    ("game", "M7 8h10a4 4 0 0 1 4 4v3a3 3 0 0 1-5.2 2L14 15h-4l-1.8 2A3 3 0 0 1 3 15v-3a4 4 0 0 1 4-4zM7.5 10.5v3M6 12h3M15.5 11.5h.01M17.5 13h.01"),
    ("work", "M4 8h16v11H4zM9 8V5h6v3M4 13h16"),
    ("bal", "M12 4v16M8 20h8M4 7h16M12 4h.01M4 7l-2.5 6M4 7l2.5 6M1.5 13a2.5 2.5 0 0 0 5 0zM20 7l-2.5 6M20 7l2.5 6M17.5 13a2.5 2.5 0 0 0 5 0z"),
    ("free", "M12 12c-2-2.7-3.6-4-5.5-4a4 4 0 0 0 0 8c1.9 0 3.5-1.3 5.5-4s3.6-4 5.5-4a4 4 0 0 1 0 8c-1.9 0-3.5-1.3-5.5-4z"),
    ("manage", "M4 7h9M17 7h3M15 5v4M4 12h3M11 12h9M9 10v4M4 17h11M19 17h1M17 15v4"),
    ("pc", "M3 5h18v11H3zM8 20h8M12 16v4"),
    ("update", "M12 4v11M7.5 10.5L12 15l4.5-4.5M5 20h14"),
    ("close", "M6 6l12 12M18 6L6 18"),
    ("check", "M5 12l5 5 9-10"),
    ("folder", "M3 6h6l2 2h10v11H3z"),
    ("issue", "M12 3L2 20h20L12 3zM12 9v5M12 17h.01"),
];

type Poly = Vec<Pos2>;

fn cache() -> &'static HashMap<&'static str, Vec<Poly>> {
    static C: OnceLock<HashMap<&'static str, Vec<Poly>>> = OnceLock::new();
    C.get_or_init(|| PATHS.iter().map(|(n, d)| (*n, parse(d))).collect())
}

/// Paint icon `name` centred in `rect` (its 24-unit box fills
/// the rect's smaller side), stroked at `width` in 24-unit
/// space (the concept uses 2). Unknown names draw nothing.
pub fn paint(p: &egui::Painter, name: &str, rect: egui::Rect, color: Color32, width: f32) {
    let Some(polys) = cache().get(name) else { return };
    let side = rect.width().min(rect.height());
    let k = side / 24.0;
    let o = rect.center() - egui::vec2(12.0 * k, 12.0 * k);
    let w = (width * k).max(1.0);
    let stroke = Stroke::new(w, color);
    for poly in polys {
        // Drop near-duplicate points: overlapping anti-aliased
        // edges of tiny segments are what made curves look
        // jagged at small sizes.
        let mut pts: Vec<Pos2> = Vec::with_capacity(poly.len());
        for q in poly {
            let v = o + egui::vec2(q.x * k, q.y * k);
            if pts.last().is_none_or(|l: &Pos2| l.distance(v) > 0.15) {
                pts.push(v);
            }
        }
        if pts.len() < 2 {
            if let Some(q) = poly.first() {
                // "h.01" style dot.
                p.circle_filled(o + egui::vec2(q.x * k, q.y * k), w * 0.6, color);
            }
            continue;
        }
        let first = pts[0];
        let last = *pts.last().unwrap();
        let closed = pts.len() > 2 && first.distance(last) < 0.3;
        if closed {
            pts.pop();
            p.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(pts.clone(), stroke)));
        } else {
            p.add(egui::Shape::Path(egui::epaint::PathShape::line(pts.clone(), stroke)));
            // Round caps at the two ends only.
            p.circle_filled(first, w * 0.5, color);
            p.circle_filled(last, w * 0.5, color);
        }
        // Round joins only where the path really turns (a
        // circle on every curve sample doubled the AA fringe).
        let n = pts.len();
        for i in 0..n {
            let (prev, next) = if closed {
                (pts[(i + n - 1) % n], pts[(i + 1) % n])
            } else if i == 0 || i == n - 1 {
                continue;
            } else {
                (pts[i - 1], pts[i + 1])
            };
            let a = (pts[i] - prev).normalized();
            let b = (next - pts[i]).normalized();
            if a.dot(b) < 0.8 {
                p.circle_filled(pts[i], w * 0.5, color);
            }
        }
    }
}

// ---------------------------------------------------------------
// Minimal SVG path flattener: M L H V C S A Z (abs + rel).
// ---------------------------------------------------------------

fn tokens(d: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            let mut seen_dot = c == '.';
            while i < b.len() {
                let ch = b[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(Tok::Num(d[start..i].parse().unwrap_or(0.0)));
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Tok {
    Cmd(char),
    Num(f32),
}

fn parse(d: &str) -> Vec<Poly> {
    let toks = tokens(d);
    let mut polys: Vec<Poly> = Vec::new();
    let mut cur: Poly = Vec::new();
    let mut pos = Pos2::ZERO;
    let mut start = Pos2::ZERO;
    let mut last_ctrl: Option<Pos2> = None;
    let mut cmd = 'M';
    let mut i = 0;
    let num = |i: &mut usize| -> f32 {
        if let Some(Tok::Num(v)) = toks.get(*i) {
            *i += 1;
            *v
        } else {
            0.0
        }
    };
    let has_num = |i: usize| matches!(toks.get(i), Some(Tok::Num(_)));
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pos.to_vec2() } else { egui::Vec2::ZERO };
        match cmd.to_ascii_uppercase() {
            'M' => {
                if cur.len() > 1 {
                    polys.push(std::mem::take(&mut cur));
                }
                cur.clear();
                let x = num(&mut i);
                let y = num(&mut i);
                pos = egui::pos2(x, y) + base;
                start = pos;
                cur.push(pos);
                last_ctrl = None;
                // Implicit lineto after moveto.
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let x = num(&mut i);
                let y = num(&mut i);
                pos = egui::pos2(x, y) + base;
                cur.push(pos);
                last_ctrl = None;
            }
            'H' => {
                let x = num(&mut i);
                pos.x = if rel { pos.x + x } else { x };
                cur.push(pos);
                last_ctrl = None;
            }
            'V' => {
                let y = num(&mut i);
                pos.y = if rel { pos.y + y } else { y };
                cur.push(pos);
                last_ctrl = None;
            }
            'C' | 'S' => {
                let smooth = cmd.eq_ignore_ascii_case(&'S');
                let c1 = if smooth {
                    match last_ctrl {
                        Some(lc) => pos + (pos - lc),
                        None => pos,
                    }
                } else {
                    let x = num(&mut i);
                    let y = num(&mut i);
                    egui::pos2(x, y) + base
                };
                let c2 = egui::pos2(num(&mut i), num(&mut i)) + base;
                let end = egui::pos2(num(&mut i), num(&mut i)) + base;
                for k in 1..=12 {
                    let t = k as f32 / 12.0;
                    let u = 1.0 - t;
                    let p = pos.to_vec2() * (u * u * u)
                        + c1.to_vec2() * (3.0 * u * u * t)
                        + c2.to_vec2() * (3.0 * u * t * t)
                        + end.to_vec2() * (t * t * t);
                    cur.push(p.to_pos2());
                }
                last_ctrl = Some(c2);
                pos = end;
            }
            'A' => {
                let rx = num(&mut i);
                let ry = num(&mut i);
                let rot = num(&mut i);
                let large = num(&mut i) != 0.0;
                let sweep = num(&mut i) != 0.0;
                let end = egui::pos2(num(&mut i), num(&mut i)) + base;
                arc(&mut cur, pos, end, rx, ry, rot, large, sweep);
                pos = end;
                last_ctrl = None;
            }
            'Z' => {
                cur.push(start);
                pos = start;
                polys.push(std::mem::take(&mut cur));
                cur.push(pos);
                last_ctrl = None;
                while has_num(i) {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    if cur.len() > 1 {
        polys.push(cur);
    }
    polys
}

/// SVG endpoint arc -> points appended to `out` (F.6.5 of the
/// SVG spec, with radius correction).
#[allow(clippy::too_many_arguments)]
fn arc(out: &mut Poly, p0: Pos2, p1: Pos2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-4 || ry < 1e-4 || p0.distance(p1) < 1e-5 {
        out.push(p1);
        return;
    }
    let phi = rot_deg.to_radians();
    let (sp, cp) = phi.sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cp * dx + sp * dy;
    let y1 = -sp * dx + cp * dy;
    let lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut co = if den > 0.0 { (num / den).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        co = -co;
    }
    let cx1 = co * rx * y1 / ry;
    let cy1 = -co * ry * x1 / rx;
    let cx = cp * cx1 - sp * cy1 + (p0.x + p1.x) / 2.0;
    let cy = sp * cx1 + cp * cy1 + (p0.y + p1.y) / 2.0;
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        (ux * vy - uy * vx).atan2(ux * vx + uy * vy)
    };
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    let tau = std::f32::consts::TAU;
    if !sweep && dt > 0.0 {
        dt -= tau;
    } else if sweep && dt < 0.0 {
        dt += tau;
    }
    let n = ((dt.abs() / tau) * 48.0).ceil().max(2.0) as usize;
    for k in 1..=n {
        let t = t1 + dt * k as f32 / n as f32;
        let (st, ct) = t.sin_cos();
        let x = cp * rx * ct - sp * ry * st + cx;
        let y = sp * rx * ct + cp * ry * st + cy;
        out.push(egui::pos2(x, y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses() {
        for (n, d) in PATHS {
            let polys = parse(d);
            assert!(!polys.is_empty(), "{n} produced no geometry");
            for poly in &polys {
                for q in poly {
                    assert!(q.x.is_finite() && q.y.is_finite(), "{n} has a non-finite point");
                    assert!(q.x > -2.0 && q.x < 26.0 && q.y > -2.0 && q.y < 26.0, "{n} leaves its box: {q:?}");
                }
            }
        }
    }

    #[test]
    fn full_circle_from_two_arcs() {
        let polys = parse("M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16z");
        let pts = &polys[0];
        for q in pts {
            let r = q.distance(egui::pos2(12.0, 12.0));
            assert!((r - 8.0).abs() < 0.05, "point off circle: r={r}");
        }
    }
}

