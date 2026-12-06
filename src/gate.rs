//! The limiter's queue state for the taskbar dock: whether any
//! limited app is queueing or has just dropped packets. (This
//! used to live with the Flow page, which the concept redesign
//! removed; the dock still needs it.)

use super::*;
use fluxlimiter::flow_view::drop_delta;
use std::collections::HashMap;

/// Remembers the engine's cumulative drop counters between
/// polls so the dock can tell "dropping right now" from
/// "dropped once, long ago".
#[derive(Default)]
pub(super) struct DropTracker {
    prev: HashMap<String, u64>,
    last_drop_at: Option<Instant>,
}

/// What the dock needs to know about the limiter's queue.
#[derive(Default)]
pub(super) struct GatePressure {
    pub active: bool,
    pub max_queued: u64,
    pub recent_drop: bool,
    /// (exe file name, queued, dropped) of the busiest gate.
    pub worst: Option<(String, u64, u64)>,
}

impl GatePressure {
    /// The extra balloon line, only when something is queued
    /// or has been dropped.
    pub(super) fn hover_line(&self) -> Option<String> {
        if !self.active {
            return None;
        }
        let (name, q, d) = self.worst.as_ref()?;
        if *q == 0 && *d == 0 {
            return None;
        }
        Some(format!("Gate: {name} {q} queued, {d} dropped"))
    }
}



impl FluxApp {
    /// The limiter's queue state for the dock (called from
    /// `sync_dock`, which takes `&self`, hence the Mutex).
    pub(super) fn gate_pressure(&self) -> GatePressure {
        let snap = self
            .engine_view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        if !(snap.connected && snap.running) {
            return GatePressure::default();
        }
        let now = Instant::now();
        let mut gp = GatePressure { active: true, ..Default::default() };
        let mut worst: Option<(&String, u64, u64)> = None;
        if let Ok(mut tr) = self.gate_drops.lock() {
            tr.prev.retain(|k, _| snap.apps.contains_key(k));
            for (exe, l) in &snap.apps {
                if l.down_kbps.is_none() && l.up_kbps.is_none() {
                    continue;
                }
                gp.max_queued = gp.max_queued.max(l.queued);
                let prev = tr.prev.insert(exe.clone(), l.dropped);
                if drop_delta(prev, l.dropped) > 0 {
                    tr.last_drop_at = Some(now);
                }
                let better = match worst {
                    None => true,
                    Some((_, q, d)) => (l.queued, l.dropped) > (q, d),
                };
                if better {
                    worst = Some((exe, l.queued, l.dropped));
                }
            }
            gp.recent_drop = tr
                .last_drop_at
                .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(2));
        }
        gp.worst = worst.map(|(exe, q, d)| {
            let short = std::path::Path::new(exe)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(exe.as_str())
                .to_string();
            (short, q, d)
        });
        gp
    }
}
