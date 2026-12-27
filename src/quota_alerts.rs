//! Monthly quota threshold alerts and optional automatic profile
//! switching when usage hits 100% of the configured data cap.

use crate::rules::ProfileId;
use serde::{Deserialize, Serialize};

/// Persisted quota alert settings and per-cycle firing state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct QuotaAlertConfig {
    /// Show Windows notifications when quota thresholds are crossed.
    pub enabled: bool,
    /// Warning threshold percentage (e.g. 50, 75, 80, 90; 0 = disabled).
    pub warn_pct: u8,
    /// Optional profile id ("gaming", "work", "balanced", "unrestricted")
    /// activated automatically once usage reaches 100% of the cycle cap.
    pub over_quota_profile: Option<String>,
    /// Cycle start date ("YYYY-MM-DD") that `warn_fired` / `limit_fired` belong to.
    pub last_cycle: String,
    /// Whether the warning threshold already fired in `last_cycle`.
    pub warn_fired: bool,
    /// Whether the 100% limit threshold already fired in `last_cycle`.
    pub limit_fired: bool,
}

impl Default for QuotaAlertConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            warn_pct: 80,
            over_quota_profile: None,
            last_cycle: String::new(),
            warn_fired: false,
            limit_fired: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaNotice {
    Warning { pct: u8 },
    LimitReached { pct: u8 },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaEval {
    pub notice: Option<QuotaNotice>,
    pub switch_profile: Option<ProfileId>,
    /// True if `last_cycle`, `warn_fired`, or `limit_fired` changed and
    /// should be persisted to `settings.json`.
    pub state_changed: bool,
}

impl QuotaAlertConfig {
    pub fn over_quota_profile_id(&self) -> Option<ProfileId> {
        self.over_quota_profile
            .as_deref()
            .and_then(ProfileId::from_id)
    }

    pub fn set_over_quota_profile(&mut self, profile: Option<ProfileId>) {
        self.over_quota_profile = profile.map(|p| p.id().to_string());
    }

    /// Re-arm alerts if the user raised their quota cap above current usage.
    pub fn rearm_if_below(&mut self, used_bytes: u64, quota_bytes: u64) {
        if quota_bytes == 0 {
            return;
        }
        let pct = usage_pct(used_bytes, quota_bytes);
        if pct < 100 {
            self.limit_fired = false;
        }
        if self.warn_pct == 0 || pct < self.warn_pct {
            self.warn_fired = false;
        }
    }

    /// Evaluate current cycle usage against configured thresholds.
    /// Fires each threshold at most once per `cycle_start`.
    pub fn evaluate(&mut self, cycle_start: &str, used_bytes: u64, quota_bytes: u64) -> QuotaEval {
        let mut out = QuotaEval::default();
        if quota_bytes == 0 {
            return out;
        }
        if !cycle_start.is_empty() && self.last_cycle != cycle_start {
            self.last_cycle = cycle_start.to_string();
            self.warn_fired = false;
            self.limit_fired = false;
            out.state_changed = true;
        }
        let pct = usage_pct(used_bytes, quota_bytes);
        if pct >= 100 {
            if !self.limit_fired {
                self.limit_fired = true;
                self.warn_fired = true;
                out.state_changed = true;
                if self.enabled {
                    out.notice = Some(QuotaNotice::LimitReached { pct });
                }
                out.switch_profile = self.over_quota_profile_id();
            }
        } else if self.warn_pct > 0 && pct >= self.warn_pct && !self.warn_fired {
            self.warn_fired = true;
            out.state_changed = true;
            if self.enabled {
                out.notice = Some(QuotaNotice::Warning { pct });
            }
        }
        out
    }
}

/// Whole-percent usage capped at 255 (exact integer math).
pub fn usage_pct(used_bytes: u64, quota_bytes: u64) -> u8 {
    if quota_bytes == 0 {
        return 0;
    }
    ((used_bytes as u128 * 100) / quota_bytes as u128).min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fires_warning_and_limit_once_per_cycle_and_resets_on_new_cycle() {
        let mut cfg = QuotaAlertConfig {
            enabled: true,
            warn_pct: 80,
            over_quota_profile: Some("work".into()),
            ..Default::default()
        };
        let cap = 100 * 1024 * 1024; // 100 MiB

        // Below 80%: nothing
        let e = cfg.evaluate("2026-12-01", 70 * 1024 * 1024, cap);
        assert_eq!(e.notice, None);
        assert_eq!(e.switch_profile, None);
        assert!(e.state_changed); // recorded last_cycle

        // Crosses 80%: warning fires once
        let e = cfg.evaluate("2026-12-01", 82 * 1024 * 1024, cap);
        assert_eq!(e.notice, Some(QuotaNotice::Warning { pct: 82 }));
        assert_eq!(e.switch_profile, None);

        // Still in 80..99%: does NOT fire again
        let e = cfg.evaluate("2026-12-01", 95 * 1024 * 1024, cap);
        assert_eq!(e.notice, None);
        assert!(!e.state_changed);

        // Crosses 100%: limit notice + auto-switch profile fires once
        let e = cfg.evaluate("2026-12-01", 105 * 1024 * 1024, cap);
        assert_eq!(e.notice, Some(QuotaNotice::LimitReached { pct: 105 }));
        assert_eq!(e.switch_profile, Some(ProfileId::Work));

        // Still >= 100%: does NOT fire again in the same cycle
        let e = cfg.evaluate("2026-12-01", 120 * 1024 * 1024, cap);
        assert_eq!(e.notice, None);
        assert_eq!(e.switch_profile, None);

        // New billing cycle: resets and can fire again
        let e = cfg.evaluate("2027-01-01", 85 * 1024 * 1024, cap);
        assert_eq!(e.notice, Some(QuotaNotice::Warning { pct: 85 }));
        assert!(e.state_changed);
    }

    #[test]
    fn disabled_notifications_still_trigger_over_quota_profile_switch() {
        let mut cfg = QuotaAlertConfig {
            enabled: false,
            warn_pct: 80,
            over_quota_profile: Some("balanced".into()),
            ..Default::default()
        };
        let e = cfg.evaluate("2026-12-01", 100, 100);
        assert_eq!(e.notice, None);
        assert_eq!(e.switch_profile, Some(ProfileId::Balanced));
    }

    #[test]
    fn rearm_if_below_allows_refiring_after_raising_quota() {
        let mut cfg = QuotaAlertConfig {
            enabled: true,
            warn_pct: 80,
            ..Default::default()
        };
        let _ = cfg.evaluate("2026-12-01", 90, 100);
        assert!(cfg.warn_fired);

        // User doubles quota to 200 -> 90/200 = 45% -> re-armed
        cfg.rearm_if_below(90, 200);
        assert!(!cfg.warn_fired);
        let e = cfg.evaluate("2026-12-01", 165, 200);
        assert_eq!(e.notice, Some(QuotaNotice::Warning { pct: 82 }));
    }
}
