//! Checks the background service applies before it acts for a
//! caller. Pure string logic, so it is tested on every platform.

/// Whether `path` is `dir` or sits inside it, ignoring case and
/// treating `/` like `\`. A plain prefix test also took
/// `C:\WindowsApps` for something inside `C:\Windows`.
pub fn is_inside(path: &str, dir: &str) -> bool {
    let norm = |s: &str| s.replace('/', "\\").to_ascii_lowercase();
    let (path, dir) = (norm(path), norm(dir));
    let dir = dir.trim_end_matches('\\');
    !dir.is_empty() && path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// Folders whose programs must never be blocked: Windows itself,
/// Microsoft Defender (which lives partly outside `%SystemRoot%`)
/// and FluxLimiter's own install folder.
pub struct ProtectedRoots {
    pub windir: String,
    pub program_data: String,
    pub program_files: String,
    pub own_dir: String,
}

impl ProtectedRoots {
    /// Read the roots from the environment, with the usual
    /// defaults when a variable is missing.
    pub fn from_env(own_dir: &str) -> Self {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        Self {
            windir: var("SystemRoot", r"C:\Windows"),
            program_data: var("ProgramData", r"C:\ProgramData"),
            program_files: var("ProgramFiles", r"C:\Program Files"),
            own_dir: own_dir.to_string(),
        }
    }

    fn prefixes(&self) -> Vec<String> {
        let norm = |s: &str| s.trim_end_matches(['\\', '/']).to_string();
        let pd = norm(&self.program_data);
        let pf = norm(&self.program_files);
        vec![
            norm(&self.windir),
            norm(&self.own_dir),
            format!(r"{pd}\microsoft\windows defender"),
            format!(r"{pd}\microsoft\windows defender advanced threat protection"),
            format!(r"{pf}\windows defender"),
            format!(r"{pf}\windows defender advanced threat protection"),
        ]
    }

    /// True when `exe` sits inside one of the protected folders.
    pub fn contains(&self, exe: &str) -> bool {
        self.prefixes().iter().any(|p| is_inside(exe, p))
    }
}

/// Whether a program connecting to the service pipe looks like
/// FluxLimiter: its file name must start with "fluxlimiter"
/// (so a renamed download such as `FluxLimiter (1).exe` still
/// works). This is defence in depth on top of the pipe's ACL,
/// which already limits callers to users signed in at the
/// machine; it keeps scripts and other tools off the pipe.
pub fn pipe_client_allowed(exe_path: &str) -> bool {
    let name = exe_path.rsplit(['\\', '/']).next().unwrap_or("");
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".exe") && lower.starts_with("fluxlimiter")
}

#[cfg(test)]
mod tests {
    use super::is_inside;

    #[test]
    fn a_folder_with_a_longer_name_is_not_inside() {
        assert!(is_inside(r"c:\windows\System32\a.exe", r"C:\Windows"));
        assert!(is_inside("C:/Windows/a.exe", "C:\\Windows\\"));
        assert!(is_inside(r"C:\Windows", r"C:\Windows"));
        assert!(!is_inside(r"C:\WindowsApps\a.exe", r"C:\Windows"));
        assert!(!is_inside(r"C:\a.exe", ""));
    }
}
