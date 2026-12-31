//! Phosphor Icons (Regular weight, MIT License — https://github.com/phosphor-icons/core),
//! drawn as crisp 256x256 vector stroke icons with the egui painter so they stay sharp at
//! every size and in both themes. Each icon's SVG path data is flattened once into polylines
//! (cached), and painting scales those into the target rect.

use eframe::egui::{self, Color32, Pos2, Stroke};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Icon name -> Phosphor Regular SVG path data (256x256 viewBox).
const PATHS: &[(&str, &str)] = &[
    // phosphor: gauge
    ("limit", "M24,176V153.13C24,95.65,70.15,48.2,127.63,48A104,104,0,0,1,232,152v24a8,8,0,0,1-8,8H32A8,8,0,0,1,24,176ZM128 48L128 80M104 184L168 96M200 136L230.78 136M25.39 136L56 136"),
    // phosphor: prohibit
    ("block", "M195.88 195.88L60.12 60.12M32 128A96 96 0 1 0 224 128A96 96 0 1 0 32 128Z"),
    // custom: shield with check + bottom-right check-circle badge (Phosphor stroke style)
    ("allow", "M138 202C129 211 121 218 112 224C64 200 36 168 36 118L36 62C62 58 86 50 112 28C138 50 162 58 188 62L188 133M78 122L102 146L146 98M224 178A46 46 0 1 0 132 178A46 46 0 1 0 224 178ZM158 178L172 192L199 164"),
    // phosphor: list-bullets
    ("rules", "M88 64L216 64M88 128L216 128M88 192L216 192M44 64h0.01M44 128h0.01M44 192h0.01"),
    // phosphor: chart-pie-slice
    ("quota", "M33.6,145.5A96,96,0,0,1,96,37.5v72ZM128,128.42V32A96,96,0,1,1,45.22,176.64Z"),
    // phosphor: chart-bar
    ("stats", "M48 208L48 136L96 136M224 208L32 208M96 208L96 88L152 88M152 208L152 40L208 40L208 208"),
    // custom: pointed shield with circle-check (Phosphor stroke style)
    ("fw", "M128 24C156 48 180 56 208 60L208 120C208 176 176 208 128 232C80 208 48 176 48 120L48 60C76 56 100 48 128 24ZM164 128A36 36 0 1 0 92 128A36 36 0 1 0 164 128ZM111 128L123 140L146 116"),
    // phosphor: gear-six
    ("opts", "M88 128A40 40 0 1 0 168 128A40 40 0 1 0 88 128ZM130.05,206.11c-1.34,0-2.69,0-4,0L94,224a104.61,104.61,0,0,1-34.11-19.2l-.12-36c-.71-1.12-1.38-2.25-2-3.41L25.9,147.24a99.15,99.15,0,0,1,0-38.46l31.84-18.1c.65-1.15,1.32-2.29,2-3.41l.16-36A104.58,104.58,0,0,1,94,32l32,17.89c1.34,0,2.69,0,4,0L162,32a104.61,104.61,0,0,1,34.11,19.2l.12,36c.71,1.12,1.38,2.25,2,3.41l31.85,18.14a99.15,99.15,0,0,1,0,38.46l-31.84,18.1c-.65,1.15-1.32,2.29-2,3.41l-.16,36A104.58,104.58,0,0,1,162,224Z"),
    // phosphor: share-network
    ("conn", "M32 128A32 32 0 1 0 96 128A32 32 0 1 0 32 128ZM144 200A32 32 0 1 0 208 200A32 32 0 1 0 144 200ZM144 56A32 32 0 1 0 208 56A32 32 0 1 0 144 56ZM149.09 73.3L90.91 110.7M90.91 145.3L149.09 182.7"),
    // phosphor: user-circle
    ("prof", "M32 128A96 96 0 1 0 224 128A96 96 0 1 0 32 128ZM88 120A40 40 0 1 0 168 120A40 40 0 1 0 88 120ZM63.8,199.37a72,72,0,0,1,128.4,0"),
    // phosphor: squares-four
    ("all", "M56 48H104A8 8 0 0 1 112 56V104A8 8 0 0 1 104 112H56A8 8 0 0 1 48 104V56A8 8 0 0 1 56 48ZM152 48H200A8 8 0 0 1 208 56V104A8 8 0 0 1 200 112H152A8 8 0 0 1 144 104V56A8 8 0 0 1 152 48ZM56 144H104A8 8 0 0 1 112 152V200A8 8 0 0 1 104 208H56A8 8 0 0 1 48 200V152A8 8 0 0 1 56 144ZM152 144H200A8 8 0 0 1 208 152V200A8 8 0 0 1 200 208H152A8 8 0 0 1 144 200V152A8 8 0 0 1 152 144Z"),
    // phosphor: cpu
    ("sys", "M104 104H152V152H104ZM56 48H200A8 8 0 0 1 208 56V200A8 8 0 0 1 200 208H56A8 8 0 0 1 48 200V56A8 8 0 0 1 56 48ZM208 104L232 104M208 152L232 152M24 104L48 104M24 152L48 152M152 208L152 232M104 208L104 232M152 24L152 48M104 24L104 48"),
    // phosphor: moon
    ("idle", "M108.11,28.11A96.09,96.09,0,0,0,227.89,147.89,96,96,0,1,1,108.11,28.11Z"),
    // phosphor: magnifying-glass
    ("search", "M32 112A80 80 0 1 0 192 112A80 80 0 1 0 32 112ZM168.57 168.57L224 224"),
    // phosphor: sun
    ("sun", "M128 40L128 16M72 128A56 56 0 1 0 184 128A56 56 0 1 0 72 128ZM64 64L48 48M64 192L48 208M192 64L208 48M192 192L208 208M40 128L16 128M128 216L128 240M216 128L240 128"),
    // phosphor: moon
    ("moon", "M108.11,28.11A96.09,96.09,0,0,0,227.89,147.89,96,96,0,1,1,108.11,28.11Z"),
    // phosphor: info
    ("info", "M32 128A96 96 0 1 0 224 128A96 96 0 1 0 32 128ZM120,120a8,8,0,0,1,8,8v40a8,8,0,0,0,8,8M124 84h0.01"),
    // phosphor: wifi-high
    ("wifi", "M128 204h0.01M232,93.19a164,164,0,0,0-208,0M200,129a116,116,0,0,0-144,0M168,165a68,68,0,0,0-80,0"),
    // phosphor: calendar-blank
    ("cal", "M48 40H208A8 8 0 0 1 216 48V208A8 8 0 0 1 208 216H48A8 8 0 0 1 40 208V48A8 8 0 0 1 48 40ZM176 24L176 56M80 24L80 56M40 88L216 88"),
    // phosphor: pencil-simple
    ("edit", "M92.69,216H48a8,8,0,0,1-8-8V163.31a8,8,0,0,1,2.34-5.65L165.66,34.34a8,8,0,0,1,11.31,0L221.66,79a8,8,0,0,1,0,11.31L98.34,213.66A8,8,0,0,1,92.69,216ZM136 64L192 120"),
    // phosphor: user
    ("user", "M64 96A64 64 0 1 0 192 96A64 64 0 1 0 64 96ZM32,216c19.37-33.47,54.55-56,96-56s76.63,22.53,96,56"),
    // phosphor: game-controller
    ("game", "M152 104L176 104M72 104L104 104M88 88L88 120M105.91,152,63.8,199.8a28,28,0,0,1-47.37-24.66L32.79,91a52,52,0,0,1,51.1-43H172a52,52,0,1,1,0,104ZM150.09,152l42.11,47.8a28,28,0,0,0,47.37-24.66L223.21,91"),
    // phosphor: briefcase
    ("work", "M40 64H216A8 8 0 0 1 224 72V200A8 8 0 0 1 216 208H40A8 8 0 0 1 32 200V72A8 8 0 0 1 40 64ZM168,64V48a16,16,0,0,0-16-16H104A16,16,0,0,0,88,48V64M224,118.31A191.09,191.09,0,0,1,128,144a191.14,191.14,0,0,1-96-25.68M112 112L144 112"),
    // phosphor: scales
    ("bal", "M128 40L128 216M104 216L152 216M56 88L200 56M24,168c0,17.67,20,24,32,24s32-6.33,32-24L56,88ZM168,136c0,17.67,20,24,32,24s32-6.33,32-24L200,56Z"),
    // phosphor: infinity
    ("free", "M106.63,152.13l-8.69,9.81a48,48,0,1,1,0-67.88l60.12,67.88a48,48,0,1,0,0-67.88l-8.69,9.81"),
    // phosphor: sliders-horizontal
    ("manage", "M80 80A24 24 0 1 0 128 80A24 24 0 1 0 80 80ZM144 176A24 24 0 1 0 192 176A24 24 0 1 0 144 176ZM128 80L216 80M40 80L80 80M192 176L216 176M40 176L144 176"),
    // phosphor: desktop
    ("pc", "M48 48H208A16 16 0 0 1 224 64V176A16 16 0 0 1 208 192H48A16 16 0 0 1 32 176V64A16 16 0 0 1 48 48ZM160 224L96 224M32 152L224 152M128 192L128 224"),
    // phosphor: download-simple
    ("update", "M128 144L128 32M216 144L216 208L40 208L40 144M168 104L128 144L88 104"),
    // phosphor: x
    ("close", "M200 56L56 200M200 200L56 56"),
    // phosphor: check
    ("check", "M40 144L96 200L224 72"),
    // phosphor: folder
    ("folder", "M216.89,208H39.38A7.4,7.4,0,0,1,32,200.62V80H216a8,8,0,0,1,8,8V200.89A7.11,7.11,0,0,1,216.89,208ZM32,80V56a8,8,0,0,1,8-8H92.69a8,8,0,0,1,5.65,2.34L128,80"),
    // phosphor: warning
    ("issue", "M142.41,40.22l87.46,151.87C236,202.79,228.08,216,215.46,216H40.54C27.92,216,20,202.79,26.13,192.09L113.59,40.22C119.89,29.26,136.11,29.26,142.41,40.22ZM128 144L128 104M128 180h0.01"),
    // phosphor: text-aa
    ("font", "M144 192L80 56L16 192M168 164A32 28 0 1 0 232 164A32 28 0 1 0 168 164ZM232,192V132c0-15.46-14.33-28-32-28-9.56,0-18.14,2.18-24,8M125.18 152L34.82 152"),
    // phosphor: text-t
    ("text_size", "M128 56L128 200M56 88L56 56L200 56L200 88M96 200L160 200"),
    // phosphor: text-b
    ("text_style", "M80,120h80a40,40,0,0,1,0,80H80V48h68a36,36,0,0,1,0,72"),
    // phosphor: grid-four
    ("grid", "M56 48H200A8 8 0 0 1 208 56V200A8 8 0 0 1 200 208H56A8 8 0 0 1 48 200V56A8 8 0 0 1 56 48ZM128 48L128 208M48 128L208 128"),
    // phosphor: bell
    ("bell", "M96,192a32,32,0,0,0,64,0M56,104a72,72,0,0,1,144,0c0,35.82,8.3,64.6,14.9,76A8,8,0,0,1,208,192H48a8,8,0,0,1-6.88-12C47.71,168.6,56,139.81,56,104Z"),
    // phosphor: sign-out
    ("exit", "M112 40L48 40L48 216L112 216M112 128L224 128M184 88L224 128L184 168"),
];

type Poly = Vec<Pos2>;

fn cache() -> &'static HashMap<&'static str, Vec<Poly>> {
    static C: OnceLock<HashMap<&'static str, Vec<Poly>>> = OnceLock::new();
    C.get_or_init(|| PATHS.iter().map(|(n, d)| (*n, parse(d))).collect())
}

/// Paint icon `name` centred in `rect` (its 256-unit box fills
/// the rect's smaller side), stroked at `width` in 24-unit
/// space (the concept uses 2). Unknown names draw nothing.
pub fn paint(p: &egui::Painter, name: &str, rect: egui::Rect, color: Color32, width: f32) {
    let Some(polys) = cache().get(name) else { return };
    let side = rect.width().min(rect.height());
    let k = side / 256.0;
    let o = rect.center() - egui::vec2(128.0 * k, 128.0 * k);
    let w = (width * (side / 24.0)).max(1.0);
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
                    assert!(q.x > -2.0 && q.x < 258.0 && q.y > -2.0 && q.y < 258.0, "{n} leaves its box: {q:?}");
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

