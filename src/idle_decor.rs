//! Layout and timing for the idle background decor: demo
//! numbers, arrows, words and toolbar icons that fade in and out
//! on a faint grid in the empty parts of the window (the sidebar
//! under Options, the toolbar gap). The numbers are decoration,
//! not measurements. Painting lives in the app (`decor.rs`);
//! this part is plain logic so it is tested on every platform.

/// Small xorshift32 generator: the decor needs no real
/// randomness, only variety without a dependency.
#[derive(Clone, Debug)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x6d2b_79f5 } else { seed })
    }
    /// The next value in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        let mut s = self.0;
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        self.0 = s;
        (s >> 8) as f32 / (1u32 << 24) as f32
    }
    pub fn pick(&mut self, n: usize) -> usize {
        ((self.next_f32() * n as f32) as usize).min(n.saturating_sub(1))
    }
}

/// Which colour token an element takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Down,
    Up,
    Red,
    Text2,
    Violet,
}

/// Words from the app itself.
pub const WORDS: [(&str, Tone); 8] = [
    ("DOWNLOAD", Tone::Down),
    ("UPLOAD", Tone::Up),
    ("LIMIT", Tone::Up),
    ("BLOCK", Tone::Red),
    ("ALLOW", Tone::Text2),
    ("RULES", Tone::Violet),
    ("FIREWALL", Tone::Down),
    ("STATISTICS", Tone::Up),
];

/// The toolbar's icons (names in `icons.rs`).
pub const ICONS: [(&str, Tone); 6] = [
    ("limit", Tone::Up),
    ("block", Tone::Red),
    ("allow", Tone::Text2),
    ("rules", Tone::Violet),
    ("stats", Tone::Up),
    ("fw", Tone::Down),
];

/// Demo numbers: no units, never real measurements.
pub const NUMS: [&str; 11] = ["0.6", "1.8", "2.4", "4.2", "8.7", "12.4", "39.3", "0.9", "5.1", "640", "128"];

const ALPHA: [f32; 5] = [0.16, 0.22, 0.28, 0.34, 0.40];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Arrow and number.
    Pair,
    Num,
    Arrow,
    Word,
    Icon,
}

/// A rectangle in zone coordinates (origin: the grid's top-left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl R {
    pub fn center(&self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }
    fn hits(&self, o: &R, gap: f32) -> bool {
        self.x0 < o.x1 + gap && self.x1 > o.x0 - gap && self.y0 < o.y1 + gap && self.y1 > o.y0 - gap
    }
}

#[derive(Clone, Debug)]
pub struct Elem {
    pub kind: Kind,
    /// Down (green) or up (orange) arrow.
    pub down: bool,
    pub word: usize,
    pub icon: usize,
    pub num: usize,
    /// Size factor picked at spawn (before the fade's scale).
    pub scale: f32,
    /// Font size for text, fitted to the cell for numbers.
    pub fs: f32,
    /// Where it shows; None while waiting to spawn.
    pub rect: Option<R>,
    prev: Option<(f32, f32)>,
    /// Seconds (the UI clock).
    pub start: f64,
    pub dur: f64,
    pub alpha: f32,
}

/// Measures text width at a font size: (text, size) -> px.
pub type Measure<'a> = &'a dyn Fn(&str, f32) -> f32;

/// Space an arrow takes before its number, in font sizes.
pub const ARROW_EM: f32 = 0.75;
/// Gap between an arrow and its number, px.
pub const PAIR_GAP: f32 = 4.0;

/// One decorated area.
#[derive(Clone, Debug)]
pub struct Zone {
    pub cell: f32,
    pub cols: usize,
    pub rows: usize,
    /// Rows at the top that never get an element (next to the
    /// last sidebar row).
    pub skip_top: usize,
    /// Where words may go.
    pub word_box: R,
    /// Largest number size.
    pub base: f32,
    pub word_fs: f32,
    pub elems: Vec<Elem>,
}

impl Zone {
    #[allow(clippy::too_many_arguments)]
    pub fn new(cell: f32, cols: usize, rows: usize, skip_top: usize, word_box: R, max: usize, base: f32, word_fs: f32, now: f64, rng: &mut Rng) -> Self {
        let elems = (0..max)
            .map(|_| Elem {
                kind: Kind::Num,
                down: true,
                word: 0,
                icon: 0,
                num: 0,
                scale: 1.0,
                fs: base,
                rect: None,
                prev: None,
                start: now + rng.next_f32() as f64 * 3.0,
                dur: 0.0,
                alpha: 0.0,
            })
            .collect();
        Self { cell, cols, rows, skip_top, word_box, base, word_fs, elems }
    }

    fn clear_of_others(&self, i: usize, rc: &R, gap: f32) -> bool {
        !self.elems.iter().enumerate().any(|(j, o)| j != i && o.rect.is_some_and(|or| rc.hits(&or, gap)))
    }

    /// At least two cells from where this element last showed.
    fn far(&self, i: usize, x: f32, y: f32) -> bool {
        self.elems[i].prev.map_or(true, |(px, py)| (px - x).abs().max((py - y).abs()) >= 2.0 * self.cell)
    }

    /// A free cell; numbers, arrows and icons sit dead centre
    /// in one cell.
    fn pick_cell(&self, i: usize, rng: &mut Rng) -> Option<R> {
        let c = self.cell;
        let mut out = Vec::new();
        for k in 0..self.cols {
            for r in self.skip_top..self.rows {
                let rc = R { x0: k as f32 * c, y0: r as f32 * c, x1: (k + 1) as f32 * c, y1: (r + 1) as f32 * c };
                let (x, y) = rc.center();
                if self.clear_of_others(i, &rc, 0.0) && self.far(i, x, y) {
                    out.push(rc);
                }
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out[rng.pick(out.len())])
        }
    }

    /// Words are free: any clear spot inside the word box.
    fn pick_free(&self, i: usize, w: f32, h: f32, rng: &mut Rng) -> Option<R> {
        let b = self.word_box;
        if b.x1 - b.x0 < w || b.y1 - b.y0 < h {
            return None;
        }
        for _ in 0..40 {
            let x = b.x0 + w / 2.0 + rng.next_f32() * (b.x1 - b.x0 - w);
            let y = b.y0 + h / 2.0 + rng.next_f32() * (b.y1 - b.y0 - h);
            let rc = R { x0: x - w / 2.0, y0: y - h / 2.0, x1: x + w / 2.0, y1: y + h / 2.0 };
            if self.clear_of_others(i, &rc, 8.0) && self.far(i, x, y) {
                return Some(rc);
            }
        }
        None
    }

    /// Width of an element's content at font size `fs`.
    pub fn content_width(e: &Elem, fs: f32, measure: Measure) -> f32 {
        match e.kind {
            Kind::Pair => ARROW_EM * fs + PAIR_GAP + measure(NUMS[e.num], fs),
            Kind::Num => measure(NUMS[e.num], fs),
            Kind::Arrow => ARROW_EM * fs,
            Kind::Word => measure(WORDS[e.word].0, fs) + 0.12 * fs * WORDS[e.word].0.len() as f32,
            Kind::Icon => 0.0,
        }
    }

    fn spawn(&mut self, i: usize, now: f64, rng: &mut Rng, measure: Measure) {
        let roll = rng.next_f32();
        let kind = if roll < 0.35 {
            Kind::Pair
        } else if roll < 0.5 {
            Kind::Num
        } else if roll < 0.6 {
            Kind::Arrow
        } else if roll < 0.8 {
            Kind::Word
        } else {
            Kind::Icon
        };
        let e = &mut self.elems[i];
        e.rect = None;
        e.kind = kind;
        e.down = rng.next_f32() < 0.6;
        e.word = rng.pick(WORDS.len());
        e.icon = rng.pick(ICONS.len());
        e.num = rng.pick(NUMS.len());
        e.scale = 0.85
            + rng.next_f32()
                * match kind {
                    Kind::Word => 0.2,
                    Kind::Icon => 0.3,
                    _ => 0.45,
                };
        let rect = if kind == Kind::Word {
            let fs = self.word_fs * self.elems[i].scale;
            self.elems[i].fs = fs;
            let w = Self::content_width(&self.elems[i], fs, measure);
            self.pick_free(i, w, fs * 1.4, rng)
        } else {
            // Shrink until it fits its cell with 5 px either side.
            let room = self.cell - 10.0;
            let fs0 = self.base * self.elems[i].scale;
            let w = Self::content_width(&self.elems[i], fs0, measure);
            // The arrow-to-number gap stays fixed; only the rest
            // shrinks with the font. Real fonts are not exactly
            // linear, so nudge down until it fits.
            let fixed = if kind == Kind::Pair { PAIR_GAP } else { 0.0 };
            let mut fs = if w > room && w > fixed { fs0 * (room - fixed) / (w - fixed) } else { fs0 };
            for _ in 0..12 {
                if Self::content_width(&self.elems[i], fs, measure) <= room {
                    break;
                }
                fs *= 0.95;
            }
            self.elems[i].fs = fs;
            self.pick_cell(i, rng)
        };
        let e = &mut self.elems[i];
        match rect {
            None => e.start = now + 1.5,
            Some(rc) => {
                e.rect = Some(rc);
                e.prev = Some(rc.center());
                e.alpha = ALPHA[rng.pick(ALPHA.len())];
                e.dur = 5.5 + rng.next_f32() as f64 * 5.0;
                e.start = now;
            }
        }
    }

    /// Advance the cycle: spawn waiting elements, respawn
    /// finished ones elsewhere.
    pub fn step(&mut self, now: f64, rng: &mut Rng, measure: Measure) {
        for i in 0..self.elems.len() {
            let e = &self.elems[i];
            let due = match e.rect {
                None => now >= e.start,
                Some(_) => (now - e.start) / e.dur >= 1.0,
            };
            if due {
                self.elems[i].rect = None;
                self.spawn(i, now, rng, measure);
            }
        }
    }
}

/// An element's look at `now`: (opacity, y offset px, scale).
/// Rises 8 px and grows from 0.94 in the first 12%, holds to
/// 55%, drifts up 4 px and fades out by 68%, then rests.
pub fn envelope(e: &Elem, now: f64) -> (f32, f32, f32) {
    if e.rect.is_none() || e.dur <= 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let p = ((now - e.start) / e.dur) as f32;
    if p < 0.0 {
        (0.0, 8.0, 0.94)
    } else if p < 0.12 {
        let q = 1.0 - (1.0 - p / 0.12).powi(3);
        (e.alpha * q, 8.0 * (1.0 - q), 0.94 + 0.06 * q)
    } else if p < 0.55 {
        (e.alpha, 0.0, 1.0)
    } else if p < 0.68 {
        let q = ((p - 0.55) / 0.13).powi(3);
        (e.alpha * (1.0 - q), -4.0 * q, 1.0)
    } else {
        (0.0, 0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(t: &str, fs: f32) -> f32 {
        t.len() as f32 * 0.6 * fs
    }

    #[test]
    fn elements_sit_in_cells_apart_and_inside() {
        let mut rng = Rng::new(7);
        let cell = 32.0;
        let word_box = R { x0: 4.0, y0: 4.0, x1: 6.0 * cell - 4.0, y1: 5.0 * cell - 4.0 };
        let mut z = Zone::new(cell, 6, 5, 1, word_box, 6, 11.0, 9.0, 0.0, &mut rng);
        let mut t = 0.0;
        let mut last: Vec<Option<(f32, f32)>> = vec![None; z.elems.len()];
        for _ in 0..4000 {
            t += 0.05;
            z.step(t, &mut rng, &measure);
            let shown: Vec<R> = z.elems.iter().filter_map(|e| e.rect).collect();
            for (a, ra) in shown.iter().enumerate() {
                for rb in shown.iter().skip(a + 1) {
                    assert!(!ra.hits(rb, 0.0), "overlap {ra:?} {rb:?}");
                }
            }
            for (i, e) in z.elems.iter().enumerate() {
                let Some(rc) = e.rect else { continue };
                let c = rc.center();
                if e.kind == Kind::Word {
                    assert!(rc.x0 >= word_box.x0 - 0.01 && rc.x1 <= word_box.x1 + 0.01);
                    assert!(rc.y0 >= word_box.y0 - 0.01 && rc.y1 <= word_box.y1 + 0.01);
                } else {
                    // Dead centre of one cell, never in the skipped row.
                    assert_eq!(rc.x1 - rc.x0, cell);
                    assert_eq!((c.0 - cell / 2.0) % cell, 0.0);
                    assert!(rc.y0 >= cell);
                    assert!(Zone::content_width(e, e.fs, &measure) <= cell - 10.0 + 0.01);
                }
                if last[i] != Some(c) {
                    if let Some(p) = last[i] {
                        assert!((p.0 - c.0).abs().max((p.1 - c.1).abs()) >= 2.0 * cell);
                    }
                    last[i] = Some(c);
                }
            }
        }
    }

    #[test]
    fn envelope_fades_in_holds_and_out() {
        let e = Elem {
            kind: Kind::Num,
            down: true,
            word: 0,
            icon: 0,
            num: 0,
            scale: 1.0,
            fs: 10.0,
            rect: Some(R { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 }),
            prev: None,
            start: 0.0,
            dur: 10.0,
            alpha: 0.4,
        };
        assert_eq!(envelope(&e, 0.0).0, 0.0);
        assert_eq!(envelope(&e, 3.0), (0.4, 0.0, 1.0));
        assert!(envelope(&e, 6.0).0 < 0.4 && envelope(&e, 6.0).0 > 0.0);
        assert_eq!(envelope(&e, 7.0).0, 0.0);
    }
}
