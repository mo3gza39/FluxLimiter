//! Which executable a PID belongs to, remembered past the
//! process's end: its last bytes are read up to a second after it
//! exits, when Windows can no longer be asked.

use std::collections::HashMap;

#[derive(Default)]
pub struct PidPaths {
    /// pid -> (exe path, creation time; 0 = never readable).
    known: HashMap<u32, (String, u64)>,
}

impl PidPaths {
    /// The exe path of `pid`, or "" when nobody knows it.
    ///
    /// * `created`: its creation time now, 0 when the process is
    ///   gone or cannot be opened. It tells a process from a later
    ///   one that got the same PID.
    /// * `query`: ask Windows for the path of the live process.
    /// * `image`: the path recorded when the process started.
    pub fn resolve(
        &mut self,
        pid: u32,
        created: u64,
        query: impl FnOnce() -> String,
        image: impl FnOnce() -> Option<String>,
    ) -> String {
        if created != 0 {
            if let Some((path, c)) = self.known.get(&pid) {
                if *c == created {
                    return path.clone();
                }
            }
        }
        let live = if created != 0 { query() } else { String::new() };
        let found = if live.is_empty() { image().unwrap_or_default() } else { live };
        if !found.is_empty() {
            self.known.insert(pid, (found.clone(), created));
            return found;
        }
        if created == 0 {
            // Gone: these are the last bytes of the process seen
            // under this PID before.
            return self.path(pid);
        }
        // A different process, and its path cannot be read. Not
        // remembered: that may only be a passing failure.
        self.known.remove(&pid);
        String::new()
    }

    /// The path found last for `pid`, without asking again.
    pub fn path(&self, pid: u32) -> String {
        self.known.get(&pid).map(|(p, _)| p.clone()).unwrap_or_default()
    }
}

/// `\Device\HarddiskVolume3\App\a.exe` as `C:\App\a.exe`, given
/// each drive and its device name.
pub fn dos_path(nt: &str, drives: &[(String, String)]) -> Option<String> {
    drives.iter().find_map(|(drive, device)| {
        let head = nt.get(..device.len())?;
        let rest = &nt[device.len()..];
        // The backslash keeps Volume1 from matching Volume12.
        (!device.is_empty() && head.eq_ignore_ascii_case(device) && rest.starts_with('\\'))
            .then(|| format!("{drive}{rest}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_keeps_its_bytes_after_it_exits() {
        let mut p = PidPaths::default();
        assert_eq!(p.resolve(9, 100, || "C:\\curl.exe".into(), || None), "C:\\curl.exe");
        assert_eq!(p.resolve(9, 0, || unreachable!(), || None), "C:\\curl.exe");
    }

    #[test]
    fn a_process_that_ended_unseen_uses_its_start_record() {
        let mut p = PidPaths::default();
        assert_eq!(p.resolve(9, 0, String::new, || Some("C:\\git.exe".into())), "C:\\git.exe");
        assert_eq!(p.path(9), "C:\\git.exe");
        assert_eq!(p.resolve(10, 0, String::new, || None), "");
    }

    #[test]
    fn a_reused_pid_is_not_taken_for_the_old_process() {
        let mut p = PidPaths::default();
        p.resolve(9, 100, || "C:\\a.exe".into(), || None);
        assert_eq!(p.resolve(9, 200, || "C:\\b.exe".into(), || None), "C:\\b.exe");
        assert_eq!(p.resolve(9, 300, String::new, || None), "");
    }

    #[test]
    fn device_paths_become_drive_paths() {
        let drives = [
            ("C:".to_string(), "\\Device\\HarddiskVolume1".to_string()),
            ("D:".to_string(), "\\Device\\HarddiskVolume12".to_string()),
        ];
        assert_eq!(dos_path("\\Device\\HarddiskVolume12\\x\\a.exe", &drives).unwrap(), "D:\\x\\a.exe");
        assert_eq!(dos_path("\\Device\\HarddiskVolume1\\a.exe", &drives).unwrap(), "C:\\a.exe");
        assert_eq!(dos_path("\\SystemRoot\\a.exe", &drives), None);
    }
}
