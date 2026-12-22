//! Tells whether a queued change is still the newest one for its
//! app, so changes that were overtaken can be skipped.

use std::collections::HashMap;

#[derive(Default)]
pub struct Tickets {
    next: u64,
    latest: HashMap<String, u64>,
}

impl Tickets {
    /// Register a new change for `exe` and return its number.
    pub fn issue(&mut self, exe: &str) -> u64 {
        self.next += 1;
        self.latest.insert(exe.to_lowercase(), self.next);
        self.next
    }

    /// Whether no newer change was registered for `exe`.
    pub fn is_latest(&self, exe: &str, ticket: u64) -> bool {
        self.latest.get(&exe.to_lowercase()) == Some(&ticket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_change_of_each_app_counts() {
        let mut t = Tickets::default();
        let block = t.issue("C:\\App\\a.exe");
        let other = t.issue("C:\\App\\b.exe");
        assert!(t.is_latest("C:\\App\\a.exe", block));
        let allow = t.issue("c:\\app\\A.exe");
        assert!(!t.is_latest("C:\\App\\a.exe", block));
        assert!(t.is_latest("C:\\App\\a.exe", allow));
        assert!(t.is_latest("C:\\App\\b.exe", other));
    }
}
