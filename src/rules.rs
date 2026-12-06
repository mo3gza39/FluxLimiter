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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    pub exe_path: String,
    pub name: String,
    /// KB/s (binary). None = unlimited.
    pub limit_down_kbps: Option<u32>,
    pub limit_up_kbps: Option<u32>,
    pub blocked: bool,
}

impl Rule {
    pub fn has_limit(&self) -> bool {
        self.limit_down_kbps.is_some() || self.limit_up_kbps.is_some()
    }
    pub fn is_empty(&self) -> bool {
        !self.has_limit() && !self.blocked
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

/// On-disk shape of profiles.json.
#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    active: String,
    #[serde(default)]
    profiles: BTreeMap<String, RuleMap>,
}

#[derive(Debug)]
pub struct RulesStore {
    pub path: PathBuf,
    /// The ACTIVE profile's rules — every pre-profiles caller
    /// reads and writes this map through the methods below.
    rules: RuleMap,
    /// The inactive profiles' sets, kept so activation is a swap.
    sets: BTreeMap<ProfileId, RuleMap>,
    active: ProfileId,
}

impl Default for RulesStore {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            rules: BTreeMap::new(),
            sets: BTreeMap::new(),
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
                    return store;
                }
                Err(_) => {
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
        let file = ProfilesFile {
            active: self.active.id().to_string(),
            profiles,
        };
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(&file) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn active_profile(&self) -> ProfileId {
        self.active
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
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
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
