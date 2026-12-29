//! The limiter's queue state for the taskbar dock: whether any
//! limited app is queueing or has just dropped packets.

use super::*;
use fluxlimiter::pressure::drop_delta;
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
            }
            gp.recent_drop = tr
                .last_drop_at
                .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(2));
        }
        gp
    }
}
