//! Windows Firewall enforcement for blocked rules, applied by
//! the GUI itself (standalone mode) through `netsh advfirewall`,
//! elevated with the "runas" verb — the user approves a UAC
//! prompt per change. One block rule per direction, named after
//! the executable so it can be found and removed again.
//!
//! The flow first checks (unelevated) whether each rule already
//! exists, so a toggle only prompts for the changes it actually
//! needs, and afterwards verifies the final state — a rule that
//! claims success but is not really there is reported as an
//! error, not hidden. The permanent home for this is the
//! service (SYSTEM, no prompts); until the GUI is wired to the
//! service, this keeps Block honest instead of saved-only.

/// Short stable hash of the exe path (djb2, hex). Rule names
/// carry this instead of the raw path: full paths in rule names
/// made names long and full of characters (`|`, spaces,
/// backslashes) that netsh's parser can trip on — an `add rule`
/// for brave.exe was seen failing with exit 1 while deletes of
/// the same-named rules worked.
#[cfg(windows)]
fn path_hash(exe_path: &str) -> String {
    let mut h: u32 = 5381;
    for b in exe_path.to_ascii_lowercase().bytes() {
        h = h.wrapping_mul(33).wrapping_add(b as u32);
    }
    format!("{h:08x}")
}

#[cfg(windows)]
fn rule_name(exe_path: &str, dir: &str) -> String {
    format!("FluxLimiter Block {dir} {}", path_hash(exe_path))
}

/// The name scheme used by the first builds (path embedded).
#[cfg(windows)]
fn legacy_rule_name(exe_path: &str, dir: &str) -> String {
    format!("FluxLimiter Block {dir} | {exe_path}")
}

/// Apply (`blocked = true`) or remove the firewall block for an
/// executable. On success returns the executable path the rules
/// point at, verified by reading the rules back.
pub fn set_blocked(exe_path: &str, blocked: bool) -> Result<String, String> {
    // The path is interpolated into an elevated cmd.exe
    // command line (see run_netsh). cmd metacharacters or a
    // quote in it could break out of the program="..."
    // quoting and run arbitrary commands as Administrator,
    // so refuse them outright: a real executable path never
    // contains them (a quote is illegal in Windows file
    // names, and & | % ^ < > do not appear in install
    // paths) — the realistic source is a hand-edited
    // rules.json entry.
    if exe_path
        .chars()
        .any(|c| matches!(c, '"' | '&' | '|' | '%' | '^' | '<' | '>') || c.is_control())
    {
        return Err(format!(
            "refused: this path contains characters that cannot be used safely: {exe_path}"
        ));
    }
    // Serialize applies: rapid toggles from several rows
    // must not interleave their netsh runs and read-backs.
    static FW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = FW_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    #[cfg(windows)]
    {
        // Clean up rules left by the first builds' name scheme,
        // so an old rule can never keep an app blocked (or
        // half-blocked) after the toggle says otherwise.
        for dir in ["out", "in"] {
            let legacy = legacy_rule_name(exe_path, dir);
            if inspect_rule(&legacy, exe_path)?.0 {
                let _ = run_netsh(
                    &format!("advfirewall firewall delete rule name=\"{legacy}\""),
                    true,
                );
            }
        }
        for dir in ["out", "in"] {
            let name = rule_name(exe_path, dir);
            let (exists, blocks) = inspect_rule(&name, exe_path)?;
            if blocked {
                if exists && !blocks {
                    // A rule under our name that does not block
                    // this program (another path, turned off or
                    // set to allow): replace it.
                    run_netsh(&format!("advfirewall firewall delete rule name=\"{name}\""), true)?;
                    run_netsh(&add_params(&name, dir, exe_path), false)?;
                } else if !exists {
                    run_netsh(&add_params(&name, dir, exe_path), false)?;
                }
            } else if exists {
                run_netsh(&format!("advfirewall firewall delete rule name=\"{name}\""), false)?;
            }
        }
        // Verify the end state instead of trusting exit codes.
        // The firewall service commits changes asynchronously,
        // so an immediate read-back can miss a rule that was
        // just added (seen live: "the out rule could not be
        // verified" while the app was in fact blocked seconds
        // later) — poll for a couple of seconds before
        // declaring failure.
        let mut verify_err: Option<String> = None;
        for attempt in 0..8 {
            verify_err = None;
            for dir in ["out", "in"] {
                let name = rule_name(exe_path, dir);
                let (exists, blocks) = inspect_rule(&name, exe_path)?;
                if blocked && !(exists && blocks) {
                    verify_err = Some(format!(
                        "the {dir} rule could not be verified in Windows Firewall"
                    ));
                }
                if !blocked && exists {
                    verify_err = Some(format!(
                        "the {dir} rule is still present in Windows Firewall"
                    ));
                }
            }
            if verify_err.is_none() || attempt == 7 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if let Some(e) = verify_err {
            return Err(e);
        }
        Ok(exe_path.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (exe_path, blocked);
        Err("Windows only".to_string())
    }
}

#[cfg(windows)]
fn add_params(name: &str, dir: &str, exe_path: &str) -> String {
    format!(
        "advfirewall firewall add rule name=\"{name}\" dir={dir} action=block program=\"{exe_path}\" enable=yes profile=any"
    )
}

/// Read a rule back (no elevation needed). Returns whether it
/// exists and whether it really blocks `exe_path`. An error
/// means the firewall could not be read, which is not the same
/// as "no such rule".
///
/// This asks the firewall's COM API, not `netsh show rule`:
/// netsh prints the program only with `verbose` (so no block
/// could ever be verified), and prints it in the console code
/// page, which loses letters such as Arabic ones in a path.
#[cfg(windows)]
fn inspect_rule(name: &str, exe_path: &str) -> Result<(bool, bool), String> {
    use windows::core::BSTR;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::NetworkManagement::WindowsFirewall::{INetFwPolicy2, NetFwPolicy2, NET_FW_ACTION_BLOCK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    let read = || unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let rule = match policy.Rules()?.Item(&BSTR::from(name)) {
            Ok(r) => r,
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok((false, false)),
            Err(e) => return Err(e),
        };
        let blocks = rule.ApplicationName()?.to_string().to_lowercase() == exe_path.to_lowercase()
            && rule.Enabled()?.as_bool()
            && rule.Action()? == NET_FW_ACTION_BLOCK;
        Ok((true, blocks))
    };
    // A failed init means this thread already uses COM in
    // another mode, which works too; only a successful one is
    // ours to undo.
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let out: windows::core::Result<(bool, bool)> = read();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    out.map_err(|e| format!("Windows Firewall could not be read ({})", e.message()))
}

/// Run one netsh command elevated, hidden, and wait for its exit
/// code. The command runs under `cmd /c` with its output
/// redirected to a temp file, so a failure reports **netsh's own
/// words** (an exit code alone — "exit 1" — proved useless for
/// diagnosis). A dismissed UAC prompt is reported, not hidden.
/// With `ignore_exit`, a non-zero exit code still counts as
/// success.
#[cfg(windows)]
fn run_netsh(params: &str, ignore_exit: bool) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    // A unique output file per invocation: the old fixed
    // name let a stale file from a crashed run (or any
    // overlap the FW_LOCK does not cover) feed one
    // operation's netsh words into another's result.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out_file = std::env::temp_dir().join(format!(
        "fluxlimiter-netsh-{}-{}.txt",
        std::process::id(),
        seq
    ));
    let _ = std::fs::remove_file(&out_file);
    let command = format!(
        "/c netsh {params} > \"{}\" 2>&1",
        out_file.to_string_lossy()
    );
    // Already elevated (the service, or the window run as
    // administrator): run it directly, no approval prompt.
    if unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } {
        let result = run_direct(&command, &out_file, ignore_exit);
        let _ = std::fs::remove_file(&out_file);
        return result;
    }
    let file: Vec<u16> = "cmd.exe".encode_utf16().chain(std::iter::once(0)).collect();
    let args: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: HWND(std::ptr::null_mut()),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let launched = unsafe { ShellExecuteExW(&mut info as *mut SHELLEXECUTEINFOW) };
    if launched.is_err() {
        return Err("admin approval was not given".to_string());
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Err("could not start netsh".to_string());
    }
    let mut code: u32 = 0;
    let result = unsafe {
        let waited = WaitForSingleObject(process, 30_000);
        if waited == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code).is_ok() {
            if code == 0 || ignore_exit {
                Ok(())
            } else {
                Err(netsh_failure(&out_file, code))
            }
        } else {
            Err("netsh did not finish in time".to_string())
        }
    };
    unsafe {
        let _ = CloseHandle(process);
    }
    let _ = std::fs::remove_file(&out_file);
    result
}

#[cfg(windows)]
/// netsh's own explanation of a failure, first meaningful lines.
fn netsh_failure(out_file: &std::path::Path, code: u32) -> String {
    let text = std::fs::read(out_file)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let snippet: String = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    if snippet.is_empty() {
        format!("netsh failed (exit {code})")
    } else {
        format!("netsh: {snippet}")
    }
}

#[cfg(windows)]
/// Run the netsh command line in this (elevated) process's
/// own context, hidden, and wait up to 30 s.
fn run_direct(command: &str, out_file: &std::path::Path, ignore_exit: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new("cmd.exe")
        .raw_arg(command)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "could not start netsh".to_string())?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1) as u32;
                return if code == 0 || ignore_exit {
                    Ok(())
                } else {
                    Err(netsh_failure(out_file, code))
                };
            }
            Ok(None) if started.elapsed() < std::time::Duration::from_secs(30) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                return Err("netsh did not finish in time".to_string());
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Adds and removes real firewall rules (for a program that
    /// does not exist), so it runs only on the CI machine, which
    /// is elevated and thrown away afterwards.
    #[test]
    fn a_block_is_applied_verified_and_removed() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            return;
        }
        for exe in ["C:\\Program Files\\FluxLimiter test\\app.exe", "C:\\\u{062a}\u{062c}\u{0631}\u{0628}\u{0629}\\app.exe"] {
            set_blocked(exe, true).unwrap();
            for dir in ["out", "in"] {
                assert_eq!(inspect_rule(&rule_name(exe, dir), exe), Ok((true, true)));
                assert_eq!(inspect_rule(&rule_name(exe, dir), "C:\\other.exe"), Ok((true, false)));
            }
            set_blocked(exe, false).unwrap();
            for dir in ["out", "in"] {
                assert_eq!(inspect_rule(&rule_name(exe, dir), exe), Ok((false, false)));
            }
        }
    }
}
