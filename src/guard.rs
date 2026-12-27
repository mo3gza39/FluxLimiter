//! Checks the background service applies before it acts for a
//! caller. Pure string logic, so it is tested on every platform.

/// Lexically normalize a Windows path for prefix comparisons:
/// * converts `/` to `\`
/// * strips extended-length / NT prefixes (`\\?\`, `\??\`, `\\.\`)
/// * resolves `.` and `..` segments without climbing past the root
/// * collapses repeated backslashes and lowercases ASCII.
pub fn normalize_windows_path(raw: &str) -> String {
    let s = raw.trim().replace('/', "\\");
    // Strip \\?\UNC\ -> \\ , or \\?\ / \??\ / \\.\
    let (is_unc, rest) = if let Some(r) = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\?\unc\"))
    {
        (true, r)
    } else if let Some(r) = s
        .strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix(r"\??\"))
        .or_else(|| s.strip_prefix(r"\\.\"))
    {
        (false, r)
    } else if let Some(r) = s.strip_prefix(r"\\") {
        (true, r)
    } else {
        (false, s.as_str())
    };

    let mut parts: Vec<String> = Vec::new();
    let mut drive: Option<String> = None;

    for (idx, seg) in rest.split('\\').enumerate() {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if idx == 0 && !is_unc && seg.len() == 2 && seg.as_bytes()[1] == b':' {
            drive = Some(seg.to_ascii_lowercase());
            continue;
        }
        if seg == ".." {
            // For UNC paths, keep server and share (first 2 components) intact.
            let min_len = if is_unc { 2 } else { 0 };
            if parts.len() > min_len {
                parts.pop();
            }
            continue;
        }
        parts.push(seg.to_ascii_lowercase());
    }

    if is_unc {
        format!(r"\\{}", parts.join("\\"))
    } else if let Some(d) = drive {
        if parts.is_empty() {
            d
        } else {
            format!(r"{d}\{}", parts.join("\\"))
        }
    } else {
        parts.join("\\")
    }
}

/// Whether `path` is `dir` or sits inside it, ignoring case,
/// slash style, `\\?\` prefixes, and `..` traversal. A plain
/// prefix test also took `C:\WindowsApps` for something inside
/// `C:\Windows`.
pub fn is_inside(path: &str, dir: &str) -> bool {
    let path = normalize_windows_path(path);
    let dir = normalize_windows_path(dir);
    let dir = dir.trim_end_matches('\\');
    !dir.is_empty()
        && path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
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
    /// Checks both the lexically normalized path and (on Windows,
    /// when the file exists) its canonical filesystem path so 8.3
    /// short names (`PROGRA~1`) and symlinks/junctions cannot bypass
    /// the guard.
    pub fn contains(&self, exe: &str) -> bool {
        let prefixes = self.prefixes();
        let lexical = prefixes.iter().any(|p| is_inside(exe, p));
        #[cfg(windows)]
        if !lexical {
            if let Ok(canon) = std::fs::canonicalize(exe) {
                let canon_str = canon.to_string_lossy();
                return prefixes.iter().any(|p| is_inside(&canon_str, p));
            }
        }
        lexical
    }
}

/// Whether a program connecting to the service pipe looks like
/// FluxLimiter: its file name must start with "fluxlimiter"
/// (so a renamed download such as `FluxLimiter (1).exe` still
/// works). Used as a fast pre-filter before the service verifies
/// the caller's binary hash (see `winsvc.rs`).
pub fn pipe_client_allowed(exe_path: &str) -> bool {
    let name = exe_path.rsplit(['\\', '/']).next().unwrap_or("");
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".exe") && lower.starts_with("fluxlimiter")
}

#[cfg(test)]
mod tests {
    use super::{is_inside, normalize_windows_path};

    #[test]
    fn a_folder_with_a_longer_name_is_not_inside() {
        assert!(is_inside(r"c:\windows\System32\a.exe", r"C:\Windows"));
        assert!(is_inside("C:/Windows/a.exe", "C:\\Windows\\"));
        assert!(is_inside(r"C:\Windows", r"C:\Windows"));
        assert!(!is_inside(r"C:\WindowsApps\a.exe", r"C:\Windows"));
        assert!(!is_inside(r"C:\a.exe", ""));
    }

    #[test]
    fn traversal_and_extended_prefixes_cannot_bypass_is_inside() {
        assert_eq!(
            normalize_windows_path(r"\\?\C:\Windows\System32\..\System32\svchost.exe"),
            r"c:\windows\system32\svchost.exe"
        );
        assert!(is_inside(r"C:\Users\me\..\..\Windows\System32\svchost.exe", r"C:\Windows"));
        assert!(is_inside(r"\\?\C:\Windows\explorer.exe", r"C:\Windows"));
        assert!(is_inside(r"\??\C:\Program Files\FluxLimiter\app.exe", r"C:\Program Files\FluxLimiter"));
        assert!(is_inside(r"C:\Windows\.\System32\\svchost.exe", r"C:\Windows"));
        assert!(!is_inside(r"C:\Windows\..\Users\me\app.exe", r"C:\Windows"));
    }
}
