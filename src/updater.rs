//! In-app updater: asks GitHub for the latest release once a
//! day (or on Help > Check for updates), downloads the new exe
//! with a progress bar, checks it against the release's
//! published SHA-256, and swaps it in on restart.

use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const LATEST: &str = "https://api.github.com/repos/mo3gza39/FluxLimiter/releases/latest";
const AGENT: &str = "FluxLimiter-updater";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: Vec<String>,
    exe_url: String,
    sha_url: String,
}

#[derive(Clone, Debug)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release, u64, u64),
    Ready(Release),
    Failed(String),
}

pub type Shared = Arc<Mutex<Phase>>;

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_ver(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-'])
        .map_while(|p| p.parse().ok())
        .collect()
}

/// Whether `v` is a newer version than this build.
pub fn is_newer(v: &str) -> bool {
    let (a, b) = (parse_ver(v), parse_ver(current()));
    !a.is_empty() && a > b
}

fn agent() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout_connect(std::time::Duration::from_secs(15))
        // Per read, not for the whole download: a slow connection
        // may take its time, one that went silent may not. Without
        // it a dropped connection left "Downloading" up for good.
        .timeout_read(std::time::Duration::from_secs(30))
        .timeout_write(std::time::Duration::from_secs(30))
        .user_agent(AGENT)
        .build())
}

/// Up to three short "what's new" lines from the release notes:
/// the first bullet points, markdown stripped.
fn short_notes(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("- ") || l.starts_with("* "))
        .map(|l| l[2..].replace("**", "").replace('`', ""))
        .map(|l| {
            if l.chars().count() > 90 {
                let cut: String = l.chars().take(88).collect();
                format!("{}…", cut.trim_end())
            } else {
                l
            }
        })
        .take(3)
        .collect()
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let body: serde_json::Value = agent()?
        .get(LATEST)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?
        .into_json()
        .map_err(|e| e.to_string())?;
    release_from_json(&body)
}

/// Read GitHub's "latest release" answer. `Ok(None)` means this
/// build is current; a newer version whose exe or checksum is
/// missing is an error, not "up to date", so a half-published
/// release is reported instead of hidden.
fn release_from_json(body: &serde_json::Value) -> Result<Option<Release>, String> {
    let tag = body["tag_name"].as_str().unwrap_or_default().to_string();
    if !is_newer(&tag) {
        return Ok(None);
    }
    let mut exe_url = String::new();
    let mut sha_url = String::new();
    for a in body["assets"].as_array().into_iter().flatten() {
        let name = a["name"].as_str().unwrap_or_default();
        let url = a["browser_download_url"].as_str().unwrap_or_default().to_string();
        if name.eq_ignore_ascii_case("fluxlimiter.exe") {
            exe_url = url;
        } else if name.eq_ignore_ascii_case("fluxlimiter.exe.sha256") {
            sha_url = url;
        }
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if exe_url.is_empty() || sha_url.is_empty() {
        return Err(format!(
            "Version {version} is out, but its files are incomplete. Try again later or download it from GitHub"
        ));
    }
    if !exe_url.starts_with("https://") || !sha_url.starts_with("https://") {
        return Err("The release download URLs are not HTTPS".into());
    }
    Ok(Some(Release {
        version,
        notes: short_notes(body["body"].as_str().unwrap_or_default()),
        exe_url,
        sha_url,
    }))
}

/// Hard upper bound on downloaded update binaries (64 MiB) so a
/// bogus `Content-Length` or runaway stream can never OOM the app.
const MAX_UPDATE_BYTES: u64 = 64 * 1024 * 1024;

/// GitHub's page for the latest release, for when the update
/// cannot be installed in place.
pub const RELEASES_PAGE: &str = "https://github.com/mo3gza39/FluxLimiter/releases/latest";

/// Whether this exe's folder can be written, which an in-place
/// update needs (it renames the running exe and writes the new
/// one next to it). False for e.g. Program Files without admin.
pub fn can_replace_exe() -> bool {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) else {
        return false;
    };
    let probe = dir.join(format!(".fluxlimiter-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Start a background check; `on_done` repaints the UI.
pub fn check(state: &Shared, on_done: impl Fn() + Send + 'static) {
    {
        let mut s = state.lock().unwrap();
        if matches!(*s, Phase::Checking | Phase::Downloading(..)) {
            return;
        }
        *s = Phase::Checking;
    }
    let state = state.clone();
    std::thread::spawn(move || {
        let next = match fetch_latest() {
            Ok(Some(r)) => Phase::Available(r),
            Ok(None) => Phase::UpToDate,
            Err(e) if e.starts_with("Version ") => Phase::Failed(e),
            Err(e) => Phase::Failed(format!("Couldn't reach GitHub ({e})")),
        };
        *state.lock().unwrap() = next;
        on_done();
    });
}

fn update_dir() -> PathBuf {
    fluxlimiter::rules::user_data_dir().join("update")
}

fn staged_exe() -> PathBuf {
    update_dir().join("fluxlimiter-new.exe")
}

fn staged_marker() -> PathBuf {
    update_dir().join("pending.txt")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn download_inner(state: &Shared, rel: &Release, repaint: &dyn Fn()) -> Result<(), String> {
    let agent = agent()?;
    let expected = agent
        .get(&rel.sha_url)
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())?
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("The release has no valid checksum".into());
    }
    let resp = agent.get(&rel.exe_url).call().map_err(|e| e.to_string())?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if total > MAX_UPDATE_BYTES {
        return Err("The update file is larger than expected and was refused".into());
    }
    let mut reader = resp.into_reader();
    let mut data = Vec::with_capacity((total as usize).min(16 * 1024 * 1024));
    let mut buf = [0u8; 64 * 1024];
    let mut last = std::time::Instant::now();
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if (data.len() + n) as u64 > MAX_UPDATE_BYTES {
            return Err("The update download exceeded the maximum allowed size".into());
        }
        data.extend_from_slice(&buf[..n]);
        if last.elapsed().as_millis() > 100 {
            last = std::time::Instant::now();
            *state.lock().unwrap() = Phase::Downloading(rel.clone(), data.len() as u64, total);
            repaint();
        }
    }
    if sha256_hex(&data) != expected {
        return Err("The download didn't match its checksum, so it was discarded".into());
    }
    std::fs::create_dir_all(update_dir()).map_err(|e| e.to_string())?;
    std::fs::write(staged_exe(), &data).map_err(|e| e.to_string())?;
    std::fs::write(staged_marker(), format!("{}\n{}\n", rel.version, expected)).map_err(|e| e.to_string())?;
    Ok(())
}

/// Download and verify `rel` in the background.
pub fn download(state: &Shared, rel: Release, on_done: impl Fn() + Send + 'static) {
    *state.lock().unwrap() = Phase::Downloading(rel.clone(), 0, 0);
    let state = state.clone();
    std::thread::spawn(move || {
        let next = match download_inner(&state, &rel, &on_done) {
            Ok(()) => Phase::Ready(rel),
            Err(e) => {
                let _ = std::fs::remove_file(staged_exe());
                Phase::Failed(e)
            }
        };
        *state.lock().unwrap() = next;
        on_done();
    });
}

/// Put the staged exe in place of the running one (Windows
/// lets a running exe be renamed, not overwritten). Returns
/// the path of the new exe. The staged file is re-hashed
/// first, so a file changed on disk since the download is
/// never installed.
fn swap_in() -> Result<PathBuf, String> {
    let marker = std::fs::read_to_string(staged_marker()).map_err(|e| e.to_string())?;
    let expected = marker.lines().nth(1).unwrap_or_default().trim().to_string();
    let data = std::fs::read(staged_exe()).map_err(|e| e.to_string())?;
    if sha256_hex(&data) != expected {
        clear_staged();
        return Err("The downloaded update changed on disk".into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = me.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&me, &old).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::write(&me, &data) {
        let _ = std::fs::rename(&old, &me);
        return Err(e.to_string());
    }
    clear_staged();
    Ok(me)
}

fn clear_staged() {
    let _ = std::fs::remove_file(staged_exe());
    let _ = std::fs::remove_file(staged_marker());
}

/// Install now: swap the exe and start it. The caller closes
/// this window afterwards.
pub fn restart_now() -> Result<(), String> {
    let exe = swap_in()?;
    std::process::Command::new(exe).arg("--after-update").spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Run at startup: delete the previous version's leftover and,
/// when an update was staged for "next start", install it and
/// relaunch. Returns true when this process should exit.
pub fn on_startup() -> bool {
    if let Ok(me) = std::env::current_exe() {
        let _ = std::fs::remove_file(me.with_extension("exe.old"));
    }
    if !staged_marker().exists() {
        return false;
    }
    match restart_now() {
        Ok(()) => true,
        Err(e) => {
            // Drop the staged update so a swap that cannot work
            // (no write access, file in use) is not retried on
            // every start; tell the user once instead.
            clear_staged();
            *STARTUP_ERROR.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(format!("The downloaded update couldn't be installed ({e}). Download it again from GitHub."));
            false
        }
    }
}

static STARTUP_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// The error from installing a staged update at startup, once.
pub fn take_startup_error() -> Option<String> {
    STARTUP_ERROR.lock().unwrap_or_else(|p| p.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(parse_ver("v1.10.0") > parse_ver("1.9.3"));
        assert_eq!(parse_ver("v1.2.0-beta"), vec![1, 2, 0]);
        assert!(!is_newer("garbage"));
    }

    #[test]
    fn incomplete_release_is_an_error() {
        let asset = |n: &str| serde_json::json!({ "name": n, "browser_download_url": format!("https://x/{n}") });
        let newer = serde_json::json!({ "tag_name": "v999.0.0", "body": "- new", "assets": [asset("fluxlimiter.exe")] });
        assert!(release_from_json(&newer).unwrap_err().contains("999.0.0"));
        let full = serde_json::json!({ "tag_name": "v999.0.0", "body": "- new",
            "assets": [asset("FluxLimiter.exe"), asset("fluxlimiter.exe.sha256")] });
        assert_eq!(release_from_json(&full).unwrap().unwrap().version, "999.0.0");
        let insecure = serde_json::json!({ "tag_name": "v999.0.0", "body": "- new",
            "assets": [
                { "name": "fluxlimiter.exe", "browser_download_url": "http://x/fluxlimiter.exe" },
                { "name": "fluxlimiter.exe.sha256", "browser_download_url": "https://x/fluxlimiter.exe.sha256" }
            ] });
        assert!(release_from_json(&insecure).unwrap_err().contains("HTTPS"));
        let same = serde_json::json!({ "tag_name": format!("v{}", current()), "assets": [] });
        assert!(release_from_json(&same).unwrap().is_none());
    }

    #[test]
    fn notes() {
        let n = short_notes("## Added\n- **One** thing\n* `two`\ntext\n- three\n- four");
        assert_eq!(n, vec!["One thing", "two", "three"]);
    }
}
