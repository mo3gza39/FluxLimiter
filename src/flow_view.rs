//! Pure layout, scaling, normalization, and spring math for the Flow ("Riverbed") view.
//! Contains no egui types so all logic is unit-testable in isolation.

/// Maximum snap value in binary KB/s (1 GiB/s = 1_048_576 KB/s).
pub const MAX_LIMIT_KBPS: u32 = 1_048_576;

/// Minimum snap value in binary KB/s.
pub const MIN_LIMIT_KBPS: u32 = 1;

/// Ordering mode for lanes on the Flow canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderBy {
    TodayBytes,
    LiveRate,
}

/// Minimal input summary of an app used for lane ordering and aggregation.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneInput {
    pub key: String,
    pub name: String,
    pub exe_path: String,
    pub pid: u32,
    pub down_bps: f64,
    pub up_bps: f64,
    pub down_today: u64,
    pub up_today: u64,
    pub connections: u32,
}

impl LaneInput {
    #[inline]
    pub fn total_today(&self) -> u64 {
        self.down_today.saturating_add(self.up_today)
    }

    #[inline]
    pub fn total_live_bps(&self) -> f64 {
        let d = if self.down_bps.is_finite() && self.down_bps > 0.0 {
            self.down_bps
        } else {
            0.0
        };
        let u = if self.up_bps.is_finite() && self.up_bps > 0.0 {
            self.up_bps
        } else {
            0.0
        };
        d + u
    }
}

/// Identifier and aggregated metrics for a single rendered lane.
#[derive(Debug, Clone, PartialEq)]
pub enum LaneId {
    App(LaneInput),
    Other {
        count: usize,
        down_bps: f64,
        up_bps: f64,
        down_today: u64,
        up_today: u64,
        connections: u32,
    },
}

impl LaneId {
    pub fn key(&self) -> &str {
        match self {
            LaneId::App(a) => &a.key,
            LaneId::Other { .. } => "__other__",
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            LaneId::App(a) => a.name.clone(),
            LaneId::Other { count, .. } => format!("Other ({count} apps)"),
        }
    }

    pub fn down_bps(&self) -> f64 {
        match self {
            LaneId::App(a) => a.down_bps,
            LaneId::Other { down_bps, .. } => *down_bps,
        }
    }

    pub fn up_bps(&self) -> f64 {
        match self {
            LaneId::App(a) => a.up_bps,
            LaneId::Other { up_bps, .. } => *up_bps,
        }
    }

    pub fn down_today(&self) -> u64 {
        match self {
            LaneId::App(a) => a.down_today,
            LaneId::Other { down_today, .. } => *down_today,
        }
    }

    pub fn up_today(&self) -> u64 {
        match self {
            LaneId::App(a) => a.up_today,
            LaneId::Other { up_today, .. } => *up_today,
        }
    }

    pub fn connections(&self) -> u32 {
        match self {
            LaneId::App(a) => a.connections,
            LaneId::Other { connections, .. } => *connections,
        }
    }
}

/// Orders apps by `by` (descending) with a stable case-insensitive name tiebreak,
/// keeping at most `max` individual app lanes and folding any remaining apps into
/// a single `LaneId::Other` entry.
pub fn order_lanes(apps: &[LaneInput], by: OrderBy, max: usize) -> Vec<LaneId> {
    if apps.is_empty() || max == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<LaneInput> = apps.to_vec();
    sorted.sort_by(|a, b| {
        let primary = match by {
            OrderBy::TodayBytes => b
                .total_today()
                .cmp(&a.total_today())
                .then_with(|| {
                    b.total_live_bps()
                        .partial_cmp(&a.total_live_bps())
                        .unwrap_or(std::cmp::Ordering::Equal)
                }),
            OrderBy::LiveRate => b
                .total_live_bps()
                .partial_cmp(&a.total_live_bps())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.total_today().cmp(&a.total_today())),
        };
        primary
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.key.cmp(&b.key))
    });

    if sorted.len() <= max {
        return sorted.into_iter().map(LaneId::App).collect();
    }

    let mut out: Vec<LaneId> = sorted.iter().take(max).cloned().map(LaneId::App).collect();
    let rest = &sorted[max..];
    let mut down_bps = 0.0f64;
    let mut up_bps = 0.0f64;
    let mut down_today = 0u64;
    let mut up_today = 0u64;
    let mut connections = 0u32;
    for item in rest {
        if item.down_bps.is_finite() && item.down_bps > 0.0 {
            down_bps += item.down_bps;
        }
        if item.up_bps.is_finite() && item.up_bps > 0.0 {
            up_bps += item.up_bps;
        }
        down_today = down_today.saturating_add(item.down_today);
        up_today = up_today.saturating_add(item.up_today);
        connections = connections.saturating_add(item.connections);
    }
    out.push(LaneId::Other {
        count: rest.len(),
        down_bps,
        up_bps,
        down_today,
        up_today,
        connections,
    });
    out
}

/// Computes the visual band width in pixels using sqrt scaling:
/// `sqrt(rate_bps / max_bps) * slot_px`.
/// Returns `0.0` when `rate_bps <= 0.0` or inputs are non-finite, and at least
/// `2.0` px (clamped to `slot_px`) when `rate_bps > 0.0`.
pub fn lane_width(rate_bps: f64, max_bps: f64, slot_px: f32) -> f32 {
    if !rate_bps.is_finite() || rate_bps <= 0.0 || !slot_px.is_finite() || slot_px <= 0.0 {
        return 0.0;
    }
    let denom = if max_bps.is_finite() && max_bps > 0.0 {
        max_bps
    } else {
        rate_bps
    };
    let ratio = (rate_bps / denom).clamp(0.0, 1.0);
    let raw = (ratio.sqrt() as f32) * slot_px;
    let min_px = 2.0f32.min(slot_px);
    raw.clamp(min_px, slot_px)
}

/// Slowly decaying peak normalizer whose peak never drops below the current value.
#[derive(Debug, Clone, Copy)]
pub struct PeakNorm {
    pub peak: f32,
    pub decay_per_s: f32,
}

impl PeakNorm {
    pub fn new(decay_per_s: f32) -> Self {
        Self {
            peak: 1.0,
            decay_per_s: if decay_per_s.is_finite() && decay_per_s > 0.0 {
                decay_per_s
            } else {
                0.25
            },
        }
    }

    /// Updates the decaying peak with `value` over `dt` seconds and returns a normalized
    /// ratio in `0.0..=1.0`.
    pub fn update(&mut self, value: f32, dt: f32) -> f32 {
        let clean_val = if value.is_finite() && value > 0.0 {
            value
        } else {
            0.0
        };
        let clean_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(1.0)
        } else {
            0.0
        };
        let decayed = self.peak * (1.0 - self.decay_per_s * clean_dt).max(0.0);
        self.peak = decayed.max(clean_val).max(1.0);
        if clean_val <= 0.0 {
            0.0
        } else {
            (clean_val / self.peak).clamp(0.0, 1.0)
        }
    }
}

/// Computes the packet drop delta since the previous sample.
/// Returns `0` on the very first sample (`prev == None`) or if the counter reset (`now < prev`).
#[inline]
pub fn drop_delta(prev: Option<u64>, now: u64) -> u64 {
    match prev {
        None => 0,
        Some(p) if now < p => 0,
        Some(p) => now.saturating_sub(p),
    }
}

/// Caps the number of droplets spawned for a drop delta in a single tick.
#[inline]
pub fn particles_for(delta: u64, cap: u32) -> u32 {
    if delta == 0 || cap == 0 {
        return 0;
    }
    (delta.min(cap as u64)) as u32
}

/// Snaps a raw KB/s value onto the 1-2-5 ladder within `1..=1_048_576` KB/s.
/// Rejects `NaN` and infinite values by clamping to safe bounds (`1` for `NaN`/negative,
/// `MAX_LIMIT_KBPS` for `+inf`).
pub fn snap_kbps(raw: f64) -> u32 {
    if raw.is_nan() || raw <= 1.0 {
        return MIN_LIMIT_KBPS;
    }
    if raw >= MAX_LIMIT_KBPS as f64 {
        return MAX_LIMIT_KBPS;
    }

    // Generate the 1-2-5 ladder from 1 up to 1_048_576.
    const MANTISSAS: [u32; 3] = [1, 2, 5];
    let mut best = MIN_LIMIT_KBPS;
    let mut best_dist = f64::INFINITY;
    let log_raw = raw.ln();

    let mut scale = 1u32;
    loop {
        for &m in &MANTISSAS {
            let candidate = scale.saturating_mul(m).min(MAX_LIMIT_KBPS);
            let dist = ((candidate as f64).ln() - log_raw).abs();
            if dist < best_dist {
                best_dist = dist;
                best = candidate;
            }
            if candidate == MAX_LIMIT_KBPS {
                return best;
            }
        }
        if scale >= 1_000_000 {
            break;
        }
        scale *= 10;
    }
    best
}

/// Inverse of `lane_width`: converts a gate opening in pixels (`0..=slot_px`) back into
/// a snapped binary KB/s limit (`1..=1_048_576`).
pub fn kbps_from_gate(opening_px: f32, slot_px: f32, max_bps: f64) -> u32 {
    if !opening_px.is_finite() || !slot_px.is_finite() || slot_px <= 0.0 {
        return MIN_LIMIT_KBPS;
    }
    let clean_max_bps = if max_bps.is_finite() && max_bps >= 1024.0 {
        max_bps
    } else {
        1024.0
    };
    let ratio = (opening_px / slot_px).clamp(0.0, 1.0) as f64;
    let bps = ratio * ratio * clean_max_bps;
    let raw_kbps = bps / 1024.0;
    snap_kbps(raw_kbps)
}

/// Critically damped spring (`zeta = 1.0`) for smooth ~180 ms width and gate transitions.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub omega: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl Spring {
    /// Creates a critically damped spring with natural frequency `omega = 22.0` rad/s
    /// (settles within ~180 ms).
    pub fn new(initial: f32) -> Self {
        Self {
            pos: if initial.is_finite() { initial } else { 0.0 },
            vel: 0.0,
            omega: 22.0,
        }
    }

    /// Advances the spring toward `target` by `dt` seconds (`dt` is clamped to `0.0..=0.1`).
    pub fn step(&mut self, target: f32, dt: f32) -> f32 {
        let tgt = if target.is_finite() { target } else { self.pos };
        if !dt.is_finite() || dt <= 0.0 {
            return self.pos;
        }
        let h = dt.min(0.1);
        let w = self.omega;
        // Exact analytical solution for a critically damped harmonic oscillator:
        // x(t) = target + (x0 + (v0 + w * x0) * t) * exp(-w * t)
        let x0 = self.pos - tgt;
        let v0 = self.vel;
        let exp = (-w * h).exp();
        let c1 = v0 + w * x0;
        let x1 = (x0 + c1 * h) * exp;
        let v1 = (v0 - c1 * w * h) * exp;
        self.pos = tgt + x1;
        self.vel = v1;
        self.pos
    }
}

/// Default fixed capacity for the Flow particle pool (400 dashes + 400 droplets).
pub const PARTICLE_POOL_CAPACITY: usize = 800;

/// Visual particle category on the Flow canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleKind {
    /// Elongated dash moving horizontally along a stream band.
    Dash { is_down: bool },
    /// Amber droplet arcing off a gate when packets are dropped.
    Droplet,
}

/// Single particle state stored in the fixed-capacity pool.
#[derive(Debug, Clone, Copy)]
pub struct Particle {
    pub alive: bool,
    pub kind: ParticleKind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub age: f32,
    pub max_age: f32,
    pub lane_idx: u16,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            alive: false,
            kind: ParticleKind::Droplet,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            age: 0.0,
            max_age: 0.7,
            lane_idx: 0,
        }
    }
}

impl Particle {
    /// Normalized life progress in `0.0..=1.0`.
    #[inline]
    pub fn progress(&self) -> f32 {
        if self.max_age <= 0.0 {
            1.0
        } else {
            (self.age / self.max_age).clamp(0.0, 1.0)
        }
    }
}

/// Fixed-capacity particle pool that never allocates after construction.
#[derive(Debug, Clone)]
pub struct ParticlePool {
    slots: Vec<Particle>,
    cursor: usize,
    alive_count: usize,
}

impl Default for ParticlePool {
    fn default() -> Self {
        Self::with_capacity(PARTICLE_POOL_CAPACITY)
    }
}

impl ParticlePool {
    pub fn with_capacity(cap: usize) -> Self {
        let mut slots = Vec::with_capacity(cap);
        slots.resize(cap, Particle::default());
        Self {
            slots,
            cursor: 0,
            alive_count: 0,
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    pub fn alive_count(&self) -> usize {
        self.alive_count
    }

    /// Clears all active particles immediately (used when switching to Calm mode).
    pub fn clear(&mut self) {
        for p in &mut self.slots {
            p.alive = false;
        }
        self.alive_count = 0;
    }

    /// Spawns a particle if a free slot is available. Never grows the underlying buffer.
    /// Returns `true` if spawned, `false` if the pool is at full capacity.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &mut self,
        kind: ParticleKind,
        x: f32,
        y: f32,
        vx: f32,
        vy: f32,
        max_age: f32,
        lane_idx: u16,
    ) -> bool {
        let cap = self.slots.len();
        if cap == 0 || self.alive_count >= cap || !max_age.is_finite() || max_age <= 0.0 {
            return false;
        }
        for offset in 0..cap {
            let idx = (self.cursor + offset) % cap;
            if !self.slots[idx].alive {
                self.slots[idx] = Particle {
                    alive: true,
                    kind,
                    x: if x.is_finite() { x } else { 0.0 },
                    y: if y.is_finite() { y } else { 0.0 },
                    vx: if vx.is_finite() { vx } else { 0.0 },
                    vy: if vy.is_finite() { vy } else { 0.0 },
                    age: 0.0,
                    max_age,
                    lane_idx,
                };
                self.cursor = (idx + 1) % cap;
                self.alive_count += 1;
                return true;
            }
        }
        false
    }

    /// Advances all alive particles by `dt` seconds and expires any that reach `max_age`.
    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let step_dt = dt.min(10.0);
        let mut remaining = 0usize;
        for p in &mut self.slots {
            if !p.alive {
                continue;
            }
            p.age += dt;
            if p.age >= p.max_age || !p.x.is_finite() || !p.y.is_finite() {
                p.alive = false;
                continue;
            }
            p.x += p.vx * step_dt;
            p.y += p.vy * step_dt;
            if matches!(p.kind, ParticleKind::Droplet) {
                // Downward gravity arc for spill droplets (140 px/s^2)
                p.vy += 140.0 * step_dt;
            }
            remaining += 1;
        }
        self.alive_count = remaining;
    }

    /// Iterates over all currently alive particles.
    pub fn iter_alive(&self) -> impl Iterator<Item = &Particle> {
        self.slots.iter().filter(|p| p.alive)
    }
}

/// Converts a pointer Y coordinate during a vertical gate drag into a snapped KB/s limit.
/// Clamps pointer positions outside the slot bounds (`slot_top..=slot_bottom`) so releasing
/// outside the canvas always produces a valid clamped limit in `1..=1_048_576` KB/s.
pub fn drag_y_to_kbps(
    pointer_y: f32,
    slot_top: f32,
    slot_bottom: f32,
    max_bps: f64,
) -> u32 {
    if !pointer_y.is_finite() || !slot_top.is_finite() || !slot_bottom.is_finite() {
        return MIN_LIMIT_KBPS;
    }
    let slot_px = (slot_bottom - slot_top).max(1.0);
    let slot_center = slot_top + slot_px * 0.5;
    let clamped_y = pointer_y.clamp(slot_top, slot_bottom);
    let half_opening = (clamped_y - slot_center).abs();
    let opening_px = (half_opening * 2.0).clamp(0.0, slot_px);
    kbps_from_gate(opening_px, slot_px, max_bps)
}

/// Computes the taskbar dock pressure indicator level:
/// - `0`: hidden (engine inactive, or no queued packets and no recent drops)
/// - `1`: steady amber (packets are queued right now: `max_queued > 0`)
/// - `2`: pulsing red-amber (packets were dropped within the last 2 seconds)
#[inline]
pub fn dock_pressure_level(engine_active: bool, max_queued: u64, recent_drop: bool) -> u8 {
    if !engine_active {
        return 0;
    }
    if recent_drop {
        2
    } else if max_queued > 0 {
        1
    } else {
        0
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(name: &str, down_bps: f64, down_today: u64) -> LaneInput {
        LaneInput {
            key: name.to_lowercase(),
            name: name.to_string(),
            exe_path: format!("C:\\Apps\\{name}.exe"),
            pid: 100,
            down_bps,
            up_bps: 0.0,
            down_today,
            up_today: 0,
            connections: 2,
        }
    }

    #[test]
    fn order_lanes_sorts_with_tiebreak_and_folds_into_other() {
        let apps = vec![
            sample_app("Bravo", 1000.0, 500),
            sample_app("alpha", 1000.0, 500),
            sample_app("Charlie", 5000.0, 100),
            sample_app("Delta", 200.0, 50),
        ];

        let by_today = order_lanes(&apps, OrderBy::TodayBytes, 2);
        assert_eq!(by_today.len(), 3);
        assert_eq!(by_today[0].display_name(), "alpha");
        assert_eq!(by_today[1].display_name(), "Bravo");
        match &by_today[2] {
            LaneId::Other {
                count,
                down_today,
                connections,
                ..
            } => {
                assert_eq!(*count, 2);
                assert_eq!(*down_today, 150);
                assert_eq!(*connections, 4);
            }
            _ => panic!("expected Other lane"),
        }

        let by_rate = order_lanes(&apps, OrderBy::LiveRate, 2);
        assert_eq!(by_rate[0].display_name(), "Charlie");
    }

    #[test]
    fn lane_width_handles_zero_nan_and_huge_inputs() {
        assert_eq!(lane_width(0.0, 100_000.0, 40.0), 0.0);
        assert_eq!(lane_width(-50.0, 100_000.0, 40.0), 0.0);
        assert_eq!(lane_width(f64::NAN, 100_000.0, 40.0), 0.0);
        assert_eq!(lane_width(100.0, f64::NAN, 40.0), 40.0);
        assert_eq!(lane_width(100.0, 0.0, 40.0), 40.0);
        // Tiny non-zero rate gets at least 2 px
        let tiny = lane_width(1.0, 10_000_000.0, 40.0);
        assert!((tiny - 2.0).abs() < 1e-4);
        // Quarter of max rate -> sqrt(0.25) = 0.5 of slot
        let quarter = lane_width(25_000.0, 100_000.0, 40.0);
        assert!((quarter - 20.0).abs() < 1e-4);
        // Huge rate exceeding max_bps clamps to slot_px
        assert_eq!(lane_width(1e18, 100_000.0, 40.0), 40.0);
    }

    #[test]
    fn peak_norm_decays_but_never_below_current_value() {
        let mut pn = PeakNorm::new(0.5);
        let r1 = pn.update(100.0, 0.1);
        assert!((r1 - 1.0).abs() < 1e-5);
        assert_eq!(pn.peak, 100.0);

        // Lower value: peak decays slightly from 100 to 95, ratio = 50 / 95
        let r2 = pn.update(50.0, 0.1);
        assert!((pn.peak - 95.0).abs() < 1e-4);
        assert!((r2 - (50.0 / 95.0)).abs() < 1e-4);

        // Higher value: peak immediately jumps to 120
        let r3 = pn.update(120.0, 0.1);
        assert_eq!(pn.peak, 120.0);
        assert!((r3 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn drop_delta_handles_first_sample_and_counter_reset() {
        assert_eq!(drop_delta(None, 500), 0);
        assert_eq!(drop_delta(Some(500), 500), 0);
        assert_eq!(drop_delta(Some(500), 512), 12);
        // Engine restart resets cumulative dropped counter to a smaller number
        assert_eq!(drop_delta(Some(500), 3), 0);
        assert_eq!(particles_for(12, 6), 6);
        assert_eq!(particles_for(0, 6), 0);
    }

    #[test]
    fn snap_kbps_edges_and_nan_inf() {
        assert_eq!(snap_kbps(f64::NAN), 1);
        assert_eq!(snap_kbps(f64::NEG_INFINITY), 1);
        assert_eq!(snap_kbps(0.4), 1);
        assert_eq!(snap_kbps(1.0), 1);
        assert_eq!(snap_kbps(2.1), 2);
        let s3 = snap_kbps(3.0);
        assert!(s3 == 2 || s3 == 5);
        assert_eq!(snap_kbps(48.0), 50);
        assert_eq!(snap_kbps(512.0), 500);
        assert_eq!(snap_kbps(f64::INFINITY), MAX_LIMIT_KBPS);
        assert_eq!(snap_kbps(9_999_999.0), MAX_LIMIT_KBPS);
    }

    #[test]
    fn spring_converges_within_half_second() {
        let mut s = Spring::new(0.0);
        for _ in 0..30 {
            s.step(100.0, 1.0 / 60.0);
        }
        assert!(
            (s.pos - 100.0).abs() < 0.5,
            "spring did not converge within 0.5s: pos={}",
            s.pos
        );
        // Clamping huge dt does not explode
        let after_huge = s.step(50.0, 100.0);
        assert!(after_huge.is_finite() && (0.0..=100.0).contains(&after_huge));
    }

    #[test]
    fn lane_width_and_kbps_from_gate_round_trip_within_one_snap_step() {
        let max_bps = 10_000.0 * 1024.0; // 10,000 KB/s
        let slot_px = 60.0;
        let ladder = [10u32, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000];
        for &k in &ladder {
            let w = lane_width((k as f64) * 1024.0, max_bps, slot_px);
            let recovered = kbps_from_gate(w, slot_px, max_bps);
            assert_eq!(recovered, k, "failed round-trip for {k} KB/s");
        }
    }
    #[test]
    fn particle_pool_never_exceeds_capacity_and_never_reallocates() {
        let mut pool = ParticlePool::with_capacity(16);
        let ptr_before = pool.slots.as_ptr();
        for i in 0..32 {
            let ok = pool.spawn(
                ParticleKind::Droplet,
                i as f32,
                0.0,
                10.0,
                -5.0,
                0.7,
                0,
            );
            if i < 16 {
                assert!(ok);
            } else {
                assert!(!ok);
            }
        }
        assert_eq!(pool.capacity(), 16);
        assert_eq!(pool.alive_count(), 16);
        assert_eq!(pool.iter_alive().count(), 16);
        assert_eq!(pool.slots.as_ptr(), ptr_before);
    }

    #[test]
    fn particle_pool_expires_and_survives_huge_dt() {
        let mut pool = ParticlePool::with_capacity(8);
        pool.spawn(ParticleKind::Dash { is_down: true }, 0.0, 0.0, 50.0, 0.0, 0.5, 0);
        pool.spawn(ParticleKind::Droplet, 10.0, 10.0, 15.0, -20.0, 0.7, 1);
        assert_eq!(pool.alive_count(), 2);

        pool.step(0.55);
        assert_eq!(pool.alive_count(), 1);

        // Huge dt kills remaining particles cleanly without panicking
        pool.step(1_000_000.0);
        assert_eq!(pool.alive_count(), 0);
        assert_eq!(pool.iter_alive().count(), 0);
    }

    #[test]
    fn drag_y_to_kbps_clamps_outside_canvas_and_maps_opening() {
        let max_bps = 1000.0 * 1024.0; // 1000 KB/s
        // Dragging right to the slot center -> minimum opening -> 1 KB/s
        assert_eq!(drag_y_to_kbps(150.0, 100.0, 200.0, max_bps), 1);
        // Dragging far above or below the canvas clamps to full slot height -> 1000 KB/s
        assert_eq!(drag_y_to_kbps(-5000.0, 100.0, 200.0, max_bps), 1000);
        assert_eq!(drag_y_to_kbps(9000.0, 100.0, 200.0, max_bps), 1000);
        // Half opening (25 px from center in a 100 px slot -> 50 px opening -> 0.5^2 * 1000 = 250 -> snaps to 200 KB/s)
        assert_eq!(drag_y_to_kbps(125.0, 100.0, 200.0, max_bps), 200);
    }

    #[test]
    fn dock_pressure_level_states() {
        assert_eq!(dock_pressure_level(false, 100, true), 0);
        assert_eq!(dock_pressure_level(true, 0, false), 0);
        assert_eq!(dock_pressure_level(true, 15, false), 1);
        assert_eq!(dock_pressure_level(true, 0, true), 2);
        assert_eq!(dock_pressure_level(true, 40, true), 2);
    }


}
