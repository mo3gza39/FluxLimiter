//! Reading the app's JSON data files.

use std::path::Path;

/// Read `path`, or the default when there is no such file. A file
/// that does not parse is set aside as `*.json.corrupt` instead of
/// being treated as empty: the next save would overwrite the
/// user's history without a trace.
pub fn load_or_quarantine<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else {
        return T::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        crate::error_log::record(
            "save",
            &format!("quarantined corrupt {}: {e}", path.display()),
        );
        let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
        T::default()
    })
}

#[cfg(test)]
mod tests {
    use super::load_or_quarantine;

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let path = std::env::temp_dir().join(format!("fluxlimiter-json-{}.json", std::process::id()));
        let aside = path.with_extension("json.corrupt");
        std::fs::write(&path, "[1, 2]").unwrap();
        assert_eq!(load_or_quarantine::<Vec<u8>>(&path), [1, 2]);
        // Cut off mid-write, and not even text.
        std::fs::write(&path, b"[1, \xff").unwrap();
        assert!(load_or_quarantine::<Vec<u8>>(&path).is_empty());
        assert!(!path.exists());
        assert_eq!(std::fs::read(&aside).unwrap(), b"[1, \xff");
        let _ = std::fs::remove_file(&aside);
    }
}
