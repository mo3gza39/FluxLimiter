//! The limiter's queue pressure as the taskbar dock shows it.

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

    #[test]
    fn drop_delta_handles_first_sample_and_counter_reset() {
        assert_eq!(drop_delta(None, 500), 0);
        assert_eq!(drop_delta(Some(500), 500), 0);
        assert_eq!(drop_delta(Some(500), 512), 12);
        // Engine restart resets cumulative dropped counter to a smaller number
        assert_eq!(drop_delta(Some(500), 3), 0);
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
