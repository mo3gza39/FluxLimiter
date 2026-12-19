//! Checks the background service applies before it acts for a
//! caller. Pure string logic, so it is tested on every platform.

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
        let norm = |s: &str| s.trim_end_matches(['\\', '/']).to_ascii_lowercase();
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
    /// Compares case-insensitively and treats `/` like `\`.
    pub fn contains(&self, exe: &str) -> bool {
        let lower = exe.replace('/', "\\").to_ascii_lowercase();
        self.prefixes()
            .iter()
            .filter(|p| !p.is_empty())
            .any(|p| lower.starts_with(&format!("{p}\\")))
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
