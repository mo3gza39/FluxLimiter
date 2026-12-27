//! Per-application rules, keyed by executable path (the previous
//! project's limit semantics: one shared limit per app across all PIDs).
//! Stored as JSON in the user data dir, written atomically (same
//! hardening as the previous project's SettingsStore: a corrupt file is
//! quarantined, never silently trusted).
//!
//! PROFILES (v0.4.0, the user's design): the rules live in four
//! named sets — Gaming / Work / Balanced / Unrestricted — and one
//! of them is active. Every existing reader/writer of this store
//! keeps working on the ACTIVE set unchanged; `activate` swaps
//! the set and reports which firewall blocks must be applied or
//! lifted to match. Activating Unrestricted wipes its set first:
//! entering it always means "no limits", whatever was parked in
//! it before. The pre-profiles `rules.json` migrates into
//! Balanced on first run and is left on disk untouched.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Optional local-time window during which a speed-limit rule applies.
///
/// * `days_mask`: 7-bit mask of active weekdays (bit 0 = Mon .. bit 6 = Sun).
/// * `start_min` / `end_min`: minutes from local midnight (`0..1440`).
///   Supports overnight windows (`start_min > end_min`, e.g. 23:00..07:00).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RuleSchedule {
    pub enabled: bool,
    pub start_min: u16,
    pub end_min: u16,
    /// Bit 0 = Mon, Bit 1 = Tue, ..., Bit 6 = Sun.
    pub days_mask: u8,
}

impl Default for RuleSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start_min: 9 * 60,
            end_min: 17 * 60,
            days_mask: 0x7F, // Every day
        }
    }
}

impl RuleSchedule {
    pub const ALL_DAYS: u8 = 0x7F;
    pub const WEEKDAYS: u8 = 0x1F; // Mon..Fri
    pub const WEEKENDS: u8 = 0x60; // Sat..Sun

    /// Whether this schedule is active at `(weekday_mon0, minute_of_day)`,
    /// where `weekday_mon0` is `0 = Mon .. 6 = Sun` and `minute_of_day` is `0..1440`.
    pub fn is_active_at(&self, weekday_mon0: u8, minute_of_day: u16) -> bool {
        if !self.enabled {
            return true;
        }
        let mask = self.days_mask & 0x7F;
        if mask == 0 {
            return false;
        }
        let wd = weekday_mon0 % 7;
        let today_on = (mask & (1 << wd)) != 0;
        let start = self.start_min.min(1439);
        let end = self.end_min.min(1439);
        if start == end {
            today_on
        } else if start < end {
            today_on && minute_of_day >= start && minute_of_day < end
        } else {
            // Overnight window (e.g. 23:00 -> 07:00):
            // active from `start` until midnight on enabled days, OR
            // from midnight until `end` if yesterday was enabled.
            let prev_wd = (wd + 6) % 7;
            let yesterday_on = (mask & (1 << prev_wd)) != 0;
            (today_on && minute_of_day >= start) || (yesterday_on && minute_of_day < end)
        }
    }

    pub fn summary(&self) -> String {
        let mask = self.days_mask & 0x7F;
        let days = match mask {
            0x7F => "Daily".to_string(),
            0x1F => "Mon\u{2013}Fri".to_string(),
            0x60 => "Sat\u{2013}Sun".to_string(),
            0 => "No days".to_string(),
            _ => {
                const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                NAMES
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| (mask & (1 << i)) != 0)
                    .map(|(_, n)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        let sh = (self.start_min / 60).min(23);
        let sm = self.start_min % 60;
        let eh = (self.end_min / 60).min(23);
        let em = self.end_min % 60;
        format!("{days} \u{00b7} {sh:02}:{sm:02}\u{2013}{eh:02}:{em:02}")
    }
}

/// Current local `(weekday_mon0, minute_of_day)` where `0 = Mon .. 6 = Sun`.
#[cfg(windows)]
pub fn current_local_weekday_and_minute() -> (u8, u16) {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    // GetLocalTime().wDayOfWeek: 0 = Sunday .. 6 = Saturday
    let wd_mon0 = ((t.wDayOfWeek + 6) % 7) as u8;
    let min = (t.wHour as u16) * 60 + (t.wMinute as u16);
    (wd_mon0, min.min(1439))
}

/// Current `(weekday_mon0, minute_of_day)` (UTC fallback off Windows).
#[cfg(not(windows))]
pub fn current_local_weekday_and_minute() -> (u8, u16) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    // 1970-01-01 was Thursday (index 3 in Mon=0..Sun=6).
    let wd_mon0 = ((days + 3) % 7) as u8;
    let min = ((secs % 86_400) / 60) as u16;
    (wd_mon0, min.min(1439))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    pub exe_path: String,
    pub name: String,
    /// KB/s (binary). None = unlimited.
    pub limit_down_kbps: Option<u32>,
    pub limit_up_kbps: Option<u32>,
    pub blocked: bool,
    /// Exempt from the active profile's default cap (allowlist).
    #[serde(default)]
    pub exempt: bool,
    /// Optional time-of-day / day-of-week schedule for this rule's speed limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<RuleSchedule>,
}

impl Rule {
    pub fn has_limit(&self) -> bool {
        self.limit_down_kbps.is_some() || self.limit_up_kbps.is_some()
    }
    pub fn is_empty(&self) -> bool {
        !self.has_limit() && !self.blocked && !self.exempt
    }
    pub fn is_scheduled(&self) -> bool {
        self.schedule.is_some_and(|s| s.enabled)
    }
    /// Whether this rule's speed limit is active at `(weekday_mon0, minute_of_day)`.
    pub fn is_active_at(&self, weekday_mon0: u8, minute_of_day: u16) -> bool {
        self.schedule
            .is_none_or(|s| s.is_active_at(weekday_mon0, minute_of_day))
    }
}

/// Optional profile-wide default cap applied to any active app
/// that has neither an explicit limit nor `exempt = true`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DefaultCap {
    pub down_kbps: Option<u32>,
    pub up_kbps: Option<u32>,
}

impl DefaultCap {
    pub fn is_active(&self) -> bool {
        self.down_kbps.is_some() || self.up_kbps.is_some()
    }
}

pub fn user_data_dir() -> PathBuf {
    // Windows: %APPDATA%\FluxLimiter ; elsewhere: ~/.fluxlimiter
    let dir = match std::env::var_os("APPDATA") {
        Some(appdata) => PathBuf::from(appdata).join("FluxLimiter"),
        None => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
            .join(".fluxlimiter"),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// One of the four ready-made profiles. The order is the
/// Profiles page's display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProfileId {
    Gaming,
    Work,
    Balanced,
    Unrestricted,
}

impl ProfileId {
    pub const ALL: [ProfileId; 4] = [
        ProfileId::Gaming,
        ProfileId::Work,
        ProfileId::Balanced,
        ProfileId::Unrestricted,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ProfileId::Gaming => "gaming",
            ProfileId::Work => "work",
            ProfileId::Balanced => "balanced",
            ProfileId::Unrestricted => "unrestricted",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|p| p.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            ProfileId::Gaming => "Gaming Mode",
            ProfileId::Work => "Work Mode",
            ProfileId::Balanced => "Balanced Mode",
            ProfileId::Unrestricted => "Unrestricted",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            ProfileId::Gaming => "Background apps capped hard, games left wide open.",
            ProfileId::Work => "Meetings and work apps first, entertainment capped.",
            ProfileId::Balanced => "Even caps all round - the everyday default.",
            ProfileId::Unrestricted => "No limits at all. Your other profiles stay untouched.",
        }
    }
}

type RuleMap = BTreeMap<String, Rule>;

/// Automatic profile switching rules driven by the active network
/// (exact Wi-Fi SSID / network name and Windows metered state).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AutoProfileConfig {
    /// Master toggle for automatic profile switching.
    pub enabled: bool,
    /// Optional profile id ("gaming", "work", "balanced", "unrestricted")
    /// activated whenever Windows reports a metered connection.
    pub metered_profile: Option<String>,
    /// Network / SSID name -> profile id.
    pub network_rules: BTreeMap<String, String>,
}

impl AutoProfileConfig {
    pub fn metered(&self) -> Option<ProfileId> {
        self.metered_profile.as_deref().and_then(ProfileId::from_id)
    }

    /// Resolve which profile should be activated for the given network state.
    /// Specific network-name rules take precedence over the metered fallback.
    pub fn resolve(&self, network_name: &str, connected: bool, metered: bool) -> Option<ProfileId> {
        if !self.enabled || !connected {
            return None;
        }
        let needle = network_name.trim();
        if !needle.is_empty() {
            for (k, v) in &self.network_rules {
                if k.trim().eq_ignore_ascii_case(needle) {
                    if let Some(pid) = ProfileId::from_id(v) {
                        return Some(pid);
                    }
                }
            }
        }
        if metered {
            return self.metered();
        }
        None
    }

    pub fn has_any_rule(&self) -> bool {
        self.metered().is_some() || !self.network_rules.is_empty()
    }
}

/// A remote endpoint (IP address, optional port and TCP/UDP protocol)
/// blocked in Windows Firewall from the Connections page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EndpointRule {
    pub remote_ip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<u16>,
    /// `Some(true)` = TCP, `Some(false)` = UDP, `None` = any protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp: Option<bool>,
    /// Optional label (e.g. app name or resolved host when blocked).
    #[serde(default)]
    pub label: String,
}

impl EndpointRule {
    pub fn key(&self) -> String {
        let proto = match self.tcp {
            Some(true) => "tcp",
            Some(false) => "udp",
            None => "any",
        };
        match self.remote_port {
            Some(p) => format!("{}|{proto}|{p}", self.remote_ip.trim().to_ascii_lowercase()),
            None => format!("{}|{proto}|*", self.remote_ip.trim().to_ascii_lowercase()),
        }
    }

    pub fn display(&self) -> String {
        let proto = match self.tcp {
            Some(true) => "TCP ",
            Some(false) => "UDP ",
            None => "",
        };
        match self.remote_port {
            Some(p) => format!("{proto}{}:{p}", self.remote_ip),
            None => format!("{proto}{}", self.remote_ip),
        }
    }
}

/// On-disk shape of profiles.json.
#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    active: String,
    #[serde(default)]
    profiles: BTreeMap<String, RuleMap>,
    /// Optional per-profile default cap for unlisted apps.
    #[serde(default)]
    defaults: BTreeMap<String, DefaultCap>,
    /// Optional network-aware auto-profile switching config.
    #[serde(default)]
    auto_profiles: AutoProfileConfig,
    /// Optional remote IP / port blocks enforced in Windows Firewall.
    #[serde(default)]
    endpoint_blocks: Vec<EndpointRule>,
}

#[derive(Debug)]
pub struct RulesStore {
    pub path: PathBuf,
    /// The ACTIVE profile's rules — every pre-profiles caller
    /// reads and writes this map through the methods below.
    rules: RuleMap,
    /// The inactive profiles' sets, kept so activation is a swap.
    sets: BTreeMap<ProfileId, RuleMap>,
    /// Optional default cap per profile (Unrestricted is always empty).
    defaults: BTreeMap<ProfileId, DefaultCap>,
    /// Network-aware auto-profile rules.
    auto_profiles: AutoProfileConfig,
    /// Remote IP / port firewall blocks.
    endpoint_blocks: Vec<EndpointRule>,
    active: ProfileId,
}

impl Default for RulesStore {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            rules: BTreeMap::new(),
            sets: BTreeMap::new(),
            defaults: BTreeMap::new(),
            auto_profiles: AutoProfileConfig::default(),
            endpoint_blocks: Vec::new(),
            active: ProfileId::Balanced,
        }
    }
}

impl RulesStore {
    pub fn load_default() -> Self {
        Self::load(user_data_dir().join("profiles.json"))
    }

    pub fn load(path: PathBuf) -> Self {
        let mut store = Self {
            path,
            ..Default::default()
        };
        if let Ok(text) = std::fs::read_to_string(&store.path) {
            match serde_json::from_str::<ProfilesFile>(&text) {
                Ok(file) => {
                    store.active = ProfileId::from_id(&file.active).unwrap_or(ProfileId::Balanced);
                    let mut profiles = file.profiles;
                    store.rules = profiles.remove(store.active.id()).unwrap_or_default();
                    for (id_str, map) in profiles {
                        if let Some(pid) = ProfileId::from_id(&id_str) {
                            store.sets.insert(pid, map);
                        }
                    }
                    for (id_str, cap) in file.defaults {
                        if let Some(pid) = ProfileId::from_id(&id_str) {
                            if pid != ProfileId::Unrestricted && cap.is_active() {
                                store.defaults.insert(pid, cap);
                            }
                        }
                    }
                    store.auto_profiles = file.auto_profiles;
                    store.endpoint_blocks = file.endpoint_blocks;
                    return store;
                }
                Err(e) => {
                    crate::error_log::record(
                        "save",
                        &format!("quarantined corrupt {}: {e}", store.path.display()),
                    );
                    // quarantine a corrupt file instead of crashing / trusting it
                    let bad = store.path.with_extension("json.corrupt");
                    let _ = std::fs::rename(&store.path, bad);
                }
            }
        }
        // First run (or recovery): migrate the pre-profiles
        // rules.json sitting next to profiles.json into Balanced.
        let legacy = store.path.with_file_name("rules.json");
        if let Ok(text) = std::fs::read_to_string(&legacy) {
            if let Ok(rules) = serde_json::from_str::<RuleMap>(&text) {
                store.rules = rules;
            }
        }
        store.active = ProfileId::Balanced;
        store.save();
        store
    }

    pub fn save(&self) {
        // atomic write: temp file + rename, like the previous project
        let mut profiles: BTreeMap<String, RuleMap> = self
            .sets
            .iter()
            .map(|(pid, map)| (pid.id().to_string(), map.clone()))
            .collect();
        profiles.insert(self.active.id().to_string(), self.rules.clone());
        let defaults: BTreeMap<String, DefaultCap> = self
            .defaults
            .iter()
            .filter(|(pid, cap)| **pid != ProfileId::Unrestricted && cap.is_active())
            .map(|(pid, cap)| (pid.id().to_string(), *cap))
            .collect();
        let file = ProfilesFile {
            active: self.active.id().to_string(),
            profiles,
            defaults,
            auto_profiles: self.auto_profiles.clone(),
            endpoint_blocks: self.endpoint_blocks.clone(),
        };
        let tmp = self.path.with_extension("json.tmp");
        let ok = serde_json::to_string_pretty(&file)
            .is_ok_and(|text| std::fs::write(&tmp, text).is_ok())
            && std::fs::rename(&tmp, &self.path).is_ok();
        if !ok && !self.path.as_os_str().is_empty() {
            crate::error_log::record("save", &format!("failed to save {}", self.path.display()));
        }
    }

    pub fn endpoint_blocks(&self) -> &[EndpointRule] {
        &self.endpoint_blocks
    }

    pub fn add_endpoint_block(&mut self, rule: EndpointRule) {
        let key = rule.key();
        if let Some(existing) = self.endpoint_blocks.iter_mut().find(|r| r.key() == key) {
            *existing = rule;
        } else {
            self.endpoint_blocks.push(rule);
        }
        self.save();
    }

    pub fn remove_endpoint_block(&mut self, key: &str) {
        let before = self.endpoint_blocks.len();
        self.endpoint_blocks.retain(|r| r.key() != key);
        if self.endpoint_blocks.len() != before {
            self.save();
        }
    }

    pub fn is_endpoint_blocked(&self, remote_ip: &str, remote_port: Option<u16>, tcp: Option<bool>) -> bool {
        let ip = remote_ip.trim().to_ascii_lowercase();
        self.endpoint_blocks.iter().any(|r| {
            if !r.remote_ip.trim().eq_ignore_ascii_case(&ip) {
                return false;
            }
            let proto_ok = r.tcp.is_none() || r.tcp == tcp;
            let port_ok = r.remote_port.is_none() || r.remote_port == remote_port;
            proto_ok && port_ok
        })
    }

    pub fn auto_profiles(&self) -> &AutoProfileConfig {
        &self.auto_profiles
    }

    pub fn set_auto_profiles_enabled(&mut self, enabled: bool) {
        if self.auto_profiles.enabled != enabled {
            self.auto_profiles.enabled = enabled;
            self.save();
        }
    }

    pub fn set_metered_profile(&mut self, profile: Option<ProfileId>) {
        let next = profile.map(|p| p.id().to_string());
        if self.auto_profiles.metered_profile != next {
            self.auto_profiles.metered_profile = next;
            self.save();
        }
    }

    /// Bind a network / SSID name (case-insensitively deduplicated) to a profile.
    pub fn set_network_profile(&mut self, network_name: &str, profile: ProfileId) {
        let trimmed = network_name.trim();
        if trimmed.is_empty() {
            return;
        }
        // Remove any case-variant of the same network name before inserting.
        let existing_keys: Vec<String> = self
            .auto_profiles
            .network_rules
            .keys()
            .filter(|k| k.trim().eq_ignore_ascii_case(trimmed))
            .cloned()
            .collect();
        for k in existing_keys {
            self.auto_profiles.network_rules.remove(&k);
        }
        self.auto_profiles
            .network_rules
            .insert(trimmed.to_string(), profile.id().to_string());
        self.save();
    }

    pub fn remove_network_profile(&mut self, network_name: &str) {
        let trimmed = network_name.trim();
        let existing_keys: Vec<String> = self
            .auto_profiles
            .network_rules
            .keys()
            .filter(|k| k.trim().eq_ignore_ascii_case(trimmed))
            .cloned()
            .collect();
        if !existing_keys.is_empty() {
            for k in existing_keys {
                self.auto_profiles.network_rules.remove(&k);
            }
            self.save();
        }
    }

    pub fn resolve_auto_profile(
        &self,
        network_name: &str,
        connected: bool,
        metered: bool,
    ) -> Option<ProfileId> {
        self.auto_profiles.resolve(network_name, connected, metered)
    }

    pub fn active_profile(&self) -> ProfileId {
        self.active
    }

    /// The default cap configured for `id` (always empty for Unrestricted).
    pub fn default_cap(&self, id: ProfileId) -> DefaultCap {
        if id == ProfileId::Unrestricted {
            return DefaultCap::default();
        }
        self.defaults.get(&id).copied().unwrap_or_default()
    }

    /// The active profile's default cap.
    pub fn active_default_cap(&self) -> DefaultCap {
        self.default_cap(self.active)
    }

    /// Set or clear the default cap for `id`. Unrestricted never holds a cap.
    pub fn set_default_cap(&mut self, id: ProfileId, cap: DefaultCap) {
        if id == ProfileId::Unrestricted {
            return;
        }
        if cap.is_active() {
            self.defaults.insert(id, cap);
        } else {
            self.defaults.remove(&id);
        }
        self.save();
    }

    /// Effective `(down_kbps, up_kbps)` for `exe_path` under the active
    /// profile:
    /// * `exempt == true` -> `(None, None)` (allowlisted)
    /// * explicit per-app limit -> that limit
    /// * active profile default cap -> that cap
    /// * otherwise `(None, None)`
    pub fn effective_limit(&self, exe_path: &str) -> (Option<u32>, Option<u32>) {
        if let Some(r) = self.rules.get(&exe_path.to_ascii_lowercase()) {
            if r.exempt {
                return (None, None);
            }
            if r.has_limit() {
                return (r.limit_down_kbps, r.limit_up_kbps);
            }
        }
        let cap = self.active_default_cap();
        (cap.down_kbps, cap.up_kbps)
    }

    /// Whether `exe_path` is explicitly exempt from the active profile's
    /// default cap.
    pub fn is_exempt(&self, exe_path: &str) -> bool {
        self.rules
            .get(&exe_path.to_ascii_lowercase())
            .is_some_and(|r| r.exempt)
    }

    /// Whether `exe_path` has a scheduled speed limit in the active profile
    /// (used so inactive schedule windows stay uncapped instead of falling
    /// back to the profile's default cap).
    pub fn has_scheduled_limit(&self, exe_path: &str) -> bool {
        self.rules
            .get(&exe_path.to_ascii_lowercase())
            .is_some_and(|r| r.has_limit() && r.is_scheduled())
    }

    /// (limits, blocked) stored under a profile — the Profiles
    /// page's per-profile counters.
    pub fn counts(&self, id: ProfileId) -> (usize, usize) {
        let empty = BTreeMap::new();
        let map = if id == self.active {
            &self.rules
        } else {
            self.sets.get(&id).unwrap_or(&empty)
        };
        (
            map.values().filter(|r| r.has_limit()).count(),
            map.values().filter(|r| r.blocked).count(),
        )
    }

    /// Swap the active profile. Returns (rules to block, rules to
    /// unblock) so the caller can reconcile Windows Firewall with
    /// the newly active set. Activating Unrestricted clears its
    /// set first — entering it always means no limits.
    pub fn activate(&mut self, id: ProfileId) -> (Vec<Rule>, Vec<Rule>) {
        if id == self.active {
            return (Vec::new(), Vec::new());
        }
        let before_blocked: Vec<Rule> = self.rules.values().filter(|r| r.blocked).cloned().collect();
        let old_active = self.active;
        let old_rules = std::mem::take(&mut self.rules);
        self.sets.insert(old_active, old_rules);
        self.rules = self.sets.remove(&id).unwrap_or_default();
        if id == ProfileId::Unrestricted {
            self.rules.clear();
        }
        self.active = id;
        self.save();
        // Windows paths are case-insensitive and the firewall rule
        // name hashes the lowercased path, so compare that way: the
        // same exe stored with different casing in two profiles must
        // not land in both lists (a block and an unblock racing on
        // one rule).
        let before_paths: std::collections::BTreeSet<String> =
            before_blocked.iter().map(|r| r.exe_path.to_lowercase()).collect();
        let after_paths: std::collections::BTreeSet<String> = self
            .rules
            .values()
            .filter(|r| r.blocked)
            .map(|r| r.exe_path.to_lowercase())
            .collect();
        let to_block: Vec<Rule> = self
            .rules
            .values()
            .filter(|r| r.blocked && !before_paths.contains(&r.exe_path.to_lowercase()))
            .cloned()
            .collect();
        let to_unblock: Vec<Rule> = before_blocked
            .into_iter()
            .filter(|r| !after_paths.contains(&r.exe_path.to_lowercase()))
            .collect();
        (to_block, to_unblock)
    }

    /// A rule as stored under a SPECIFIC profile (the active
    /// one's map when `id` is active) — the context menu's
    /// "Add to profile" reads and writes through these two.
    /// Every stored rule of one profile (read-only; the active
    /// profile's live set when `id` is active).
    pub fn profile_rules(&self, id: ProfileId) -> Vec<Rule> {
        let mut v: Vec<Rule> = if id == self.active {
            self.rules.values().cloned().collect()
        } else {
            self.sets.get(&id).map(|m| m.values().cloned().collect()).unwrap_or_default()
        };
        v.sort_by_key(|a| a.name.to_lowercase());
        v
    }

    pub fn get_in_profile(&self, id: ProfileId, exe_path: &str, name: &str) -> Rule {
        let empty = BTreeMap::new();
        let map = if id == self.active {
            &self.rules
        } else {
            self.sets.get(&id).unwrap_or(&empty)
        };
        map.get(&exe_path.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| Rule {
                exe_path: exe_path.to_string(),
                name: name.to_string(),
                ..Default::default()
            })
    }

    /// Write a rule into a specific profile's set without
    /// switching to it. An inactive profile's blocks do NOT
    /// touch Windows Firewall here — `activate` reconciles
    /// them when the profile goes live.
    pub fn set_in_profile(&mut self, id: ProfileId, rule: Rule) {
        if id == self.active {
            self.set(rule);
            return;
        }
        let key = rule.exe_path.to_ascii_lowercase();
        let map = self.sets.entry(id).or_default();
        if rule.is_empty() {
            map.remove(&key);
        } else {
            map.insert(key, rule);
        }
        self.save();
    }

    pub fn get_or_default(&self, exe_path: &str, name: &str) -> Rule {
        self.rules
            .get(&exe_path.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| Rule {
                exe_path: exe_path.to_string(),
                name: name.to_string(),
                ..Default::default()
            })
    }

    /// An all-empty rule deletes the entry (protocol v1 semantics).
    pub fn set(&mut self, rule: Rule) {
        let key = rule.exe_path.to_ascii_lowercase();
        if rule.is_empty() {
            self.rules.remove(&key);
        } else {
            self.rules.insert(key, rule);
        }
        self.save();
    }

    /// Number of stored rules — the sidebar badge used to
    /// clone the whole rule set every frame just to count it.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn all(&self) -> Vec<Rule> {
        self.rules.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_cap_applies_to_unlisted_apps_and_respects_exemptions() {
        let dir = std::env::temp_dir().join(format!("flux-rules-defaultcap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");

        let mut store = RulesStore::load(path.clone());
        store.activate(ProfileId::Gaming);
        store.set_default_cap(
            ProfileId::Gaming,
            DefaultCap {
                down_kbps: Some(100),
                up_kbps: Some(50),
            },
        );
        // Exempt game.exe
        store.set(Rule {
            exe_path: r"C:\Games\game.exe".into(),
            name: "game.exe".into(),
            exempt: true,
            ..Default::default()
        });
        // Explicit limit on chrome.exe overrides default cap
        store.set(Rule {
            exe_path: r"C:\Apps\chrome.exe".into(),
            name: "chrome.exe".into(),
            limit_down_kbps: Some(500),
            ..Default::default()
        });

        assert_eq!(store.effective_limit(r"C:\Games\game.exe"), (None, None));
        assert_eq!(store.effective_limit(r"C:\Apps\chrome.exe"), (Some(500), None));
        assert_eq!(store.effective_limit(r"C:\Apps\updater.exe"), (Some(100), Some(50)));

        // Persistence round-trip
        let reloaded = RulesStore::load(path);
        assert_eq!(reloaded.active_profile(), ProfileId::Gaming);
        assert_eq!(reloaded.effective_limit(r"C:\Games\game.exe"), (None, None));
        assert_eq!(reloaded.effective_limit(r"C:\Apps\updater.exe"), (Some(100), Some(50)));

        // Unrestricted ignores default cap
        let mut s2 = reloaded;
        s2.activate(ProfileId::Unrestricted);
        assert_eq!(s2.effective_limit(r"C:\Apps\updater.exe"), (None, None));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_profile_resolution_and_persistence() {
        let dir = std::env::temp_dir().join(format!("flux-rules-autoprof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");

        let mut store = RulesStore::load(path.clone());
        store.set_metered_profile(Some(ProfileId::Work));
        store.set_network_profile("Home-WiFi", ProfileId::Gaming);
        // Case-insensitive overwrite should not create duplicate keys
        store.set_network_profile("home-wifi", ProfileId::Balanced);
        assert_eq!(store.auto_profiles().network_rules.len(), 1);

        // Disabled by default -> resolves to None
        assert_eq!(store.resolve_auto_profile("Home-WiFi", true, false), None);
        assert_eq!(store.resolve_auto_profile("Cafe", true, true), None);

        store.set_auto_profiles_enabled(true);
        // Disconnected -> None
        assert_eq!(store.resolve_auto_profile("Home-WiFi", false, true), None);
        // Specific SSID wins over metered fallback
        assert_eq!(
            store.resolve_auto_profile("HOME-WIFI", true, true),
            Some(ProfileId::Balanced)
        );
        // Unlisted metered network falls back to metered_profile
        assert_eq!(
            store.resolve_auto_profile("PhoneHotspot", true, true),
            Some(ProfileId::Work)
        );
        // Unlisted unmetered network -> None
        assert_eq!(store.resolve_auto_profile("OfficeLAN", true, false), None);

        // Persistence round-trip
        let mut reloaded = RulesStore::load(path);
        assert!(reloaded.auto_profiles().enabled);
        assert_eq!(reloaded.auto_profiles().metered(), Some(ProfileId::Work));
        assert_eq!(
            reloaded.resolve_auto_profile("Home-WiFi", true, false),
            Some(ProfileId::Balanced)
        );

        reloaded.remove_network_profile("HOME-WIFI");
        assert!(reloaded.auto_profiles().network_rules.is_empty());
        assert_eq!(reloaded.resolve_auto_profile("Home-WiFi", true, false), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rule_schedule_windows_and_overnight_rollover() {
        // Mon..Fri 09:00..17:00
        let work = RuleSchedule {
            enabled: true,
            start_min: 9 * 60,
            end_min: 17 * 60,
            days_mask: RuleSchedule::WEEKDAYS,
        };
        assert!(work.is_active_at(0, 9 * 60)); // Mon 09:00
        assert!(work.is_active_at(4, 16 * 60 + 59)); // Fri 16:59
        assert!(!work.is_active_at(4, 17 * 60)); // Fri 17:00 (exclusive end)
        assert!(!work.is_active_at(5, 12 * 60)); // Sat 12:00
        assert_eq!(work.summary(), "Mon\u{2013}Fri \u{00b7} 09:00\u{2013}17:00");

        // Overnight window on Fri (bit 4) only: Fri 23:00 -> Sat 07:00
        let overnight = RuleSchedule {
            enabled: true,
            start_min: 23 * 60,
            end_min: 7 * 60,
            days_mask: 1 << 4, // Friday
        };
        assert!(!overnight.is_active_at(4, 22 * 60 + 59)); // Fri 22:59
        assert!(overnight.is_active_at(4, 23 * 60)); // Fri 23:00
        assert!(overnight.is_active_at(5, 3 * 60)); // Sat 03:00 (carried over from Fri)
        assert!(!overnight.is_active_at(5, 7 * 60)); // Sat 07:00
        assert!(!overnight.is_active_at(5, 23 * 60)); // Sat 23:00 (Sat not enabled)

        // Disabled schedule is always active
        let off = RuleSchedule {
            enabled: false,
            ..work
        };
        assert!(off.is_active_at(6, 0));

        // Persistence round-trip on Rule
        let dir = std::env::temp_dir().join(format!("flux-rules-sched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");
        let mut store = RulesStore::load(path.clone());
        store.set(Rule {
            exe_path: r"C:\Games\steam.exe".into(),
            name: "steam.exe".into(),
            limit_down_kbps: Some(512),
            schedule: Some(work),
            ..Default::default()
        });
        let reloaded = RulesStore::load(path);
        let r = reloaded.get_or_default(r"C:\Games\steam.exe", "steam.exe");
        assert_eq!(r.schedule, Some(work));
        assert!(reloaded.has_scheduled_limit(r"C:\Games\steam.exe"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
