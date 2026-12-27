//! Windows Firewall enforcement for blocked rules, applied through
//! the Windows Firewall COM API (`INetFwPolicy2` / `INetFwRule`).
//!
//! When running elevated (inside the `SYSTEM` service or an
//! elevated window), rules are added and removed directly via COM —
//! no `cmd.exe`, no `netsh`, no temp files, and no shell quoting.
//! When running unelevated without the service, the window relaunches
//! itself once with UAC (`--set-blocked`) so the elevated child
//! performs the exact same COM mutation and exits.
//!
//! One block rule per direction, named after a stable hash of the
//! executable path so it can be found and removed reliably.

/// Short stable hash of the exe path (djb2, hex).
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
    if exe_path.trim().is_empty() {
        return Err("refused: no executable path given".to_string());
    }
    if exe_path.chars().any(|c| c == '"' || c.is_control()) {
        return Err(format!(
            "refused: this path contains invalid characters: {exe_path}"
        ));
    }
    // Serialize applies: rapid toggles from several rows must not
    // interleave their firewall updates and read-backs.
    static FW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = FW_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    #[cfg(windows)]
    {
        let res = (|| -> Result<String, String> {
            if unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } {
                apply_com(exe_path, blocked)?;
            } else {
                // Pre-check unelevated so a no-op toggle never pops a
                // pointless UAC prompt.
                let mut needs_change = false;
                for dir in ["out", "in"] {
                    if inspect_rule(&legacy_rule_name(exe_path, dir), exe_path)?.0 {
                        needs_change = true;
                        break;
                    }
                    let (exists, blocks) = inspect_rule(&rule_name(exe_path, dir), exe_path)?;
                    if (blocked && !(exists && blocks)) || (!blocked && exists) {
                        needs_change = true;
                        break;
                    }
                }
                if needs_change {
                    run_elevated_self(exe_path, blocked)?;
                }
            }
            // Verify the end state instead of trusting exit codes.
            let mut verify_err: Option<String> = None;
            for attempt in 0..4 {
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
                if verify_err.is_none() || attempt == 3 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            if let Some(e) = verify_err {
                return Err(e);
            }
            Ok(exe_path.to_string())
        })();
        if let Err(ref e) = res {
            crate::error_log::record("firewall", e);
        }
        res
    }
    #[cfg(not(windows))]
    {
        let _ = (exe_path, blocked);
        Err("Windows only".to_string())
    }
}

/// Apply or remove the inbound and outbound block rules directly
/// via `INetFwPolicy2` / `INetFwRule`. Requires elevation.
#[cfg(windows)]
fn apply_com(exe_path: &str, blocked: bool) -> Result<(), String> {
    use windows::core::BSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, VARIANT_TRUE};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, NetFwPolicy2, NetFwRule, NET_FW_ACTION_BLOCK,
        NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };

    let remove_if_present = |rules: &windows::Win32::NetworkManagement::WindowsFirewall::INetFwRules,
                             name: &str|
     -> windows::core::Result<()> {
        match unsafe { rules.Remove(&BSTR::from(name)) } {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
            Err(e) => Err(e),
        }
    };

    let mutate = || unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let rules = policy.Rules()?;

        // Clean up rules left by the first builds' name scheme so
        // an old rule can never keep an app blocked after unblock.
        for dir in ["out", "in"] {
            let legacy = legacy_rule_name(exe_path, dir);
            let _ = remove_if_present(&rules, &legacy);
        }

        for (dir_label, dir_val) in [("out", NET_FW_RULE_DIR_OUT), ("in", NET_FW_RULE_DIR_IN)] {
            let name = rule_name(exe_path, dir_label);
            let _ = remove_if_present(&rules, &name);
            if blocked {
                let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
                rule.SetName(&BSTR::from(name.as_str()))?;
                rule.SetApplicationName(&BSTR::from(exe_path))?;
                rule.SetDirection(dir_val)?;
                rule.SetAction(NET_FW_ACTION_BLOCK)?;
                rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
                rule.SetEnabled(VARIANT_TRUE)?;
                rules.Add(&rule)?;
            }
        }
        Ok(())
    };

    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let out: windows::core::Result<()> = mutate();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    out.map_err(|e| format!("Windows Firewall update failed ({})", e.message()))
}

/// Read a rule back (no elevation needed). Returns whether it
/// exists and whether it really blocks `exe_path`. An error
/// means the firewall could not be read, which is not the same
/// as "no such rule".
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

/// Standalone non-elevated fallback: relaunch this exe once with
/// UAC (`--set-blocked <0|1> "<exe_path>"`) so the elevated child
/// applies the COM firewall change directly without `cmd.exe`.
#[cfg(windows)]
fn run_elevated_self(exe_path: &str, blocked: bool) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let file: Vec<u16> = me
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // Trim any trailing backslash so the closing quote is never
    // escaped by the Windows command-line parser.
    let safe_path = exe_path.trim_end_matches('\\');
    let flag = if blocked { "1" } else { "0" };
    let params = format!("--set-blocked {flag} \"{safe_path}\"");
    let args: Vec<u16> = params.encode_utf16().chain(std::iter::once(0)).collect();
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
        return Err("could not start elevated helper".to_string());
    }
    let mut code: u32 = 1;
    let result = unsafe {
        let waited = WaitForSingleObject(process, 30_000);
        if waited == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code).is_ok() {
            match code {
                0 => Ok(()),
                2 => Err("refused: Windows, Microsoft Defender and FluxLimiter cannot be blocked".to_string()),
                _ => Err(format!("Windows Firewall update failed (exit {code})")),
            }
        } else {
            Err("Windows Firewall update did not finish in time".to_string())
        }
    };
    unsafe {
        let _ = CloseHandle(process);
    }
    result
}

/// Validate and normalize a remote IP address for an endpoint block rule.
/// Rejects invalid IPs and unspecified addresses (`0.0.0.0`, `::`).
pub fn validate_endpoint_ip(ip: &str) -> Result<String, String> {
    let parsed: std::net::IpAddr = ip
        .trim()
        .parse()
        .map_err(|_| format!("refused: invalid IP address '{ip}'"))?;
    if parsed.is_unspecified() {
        return Err("refused: cannot block unspecified address (0.0.0.0 / ::)".to_string());
    }
    Ok(parsed.to_string())
}

/// Block or unblock a specific remote IP (and optional port + TCP/UDP protocol)
/// in Windows Firewall via `INetFwPolicy2` / `INetFwRule`.
pub fn set_endpoint_blocked(
    remote_ip: &str,
    remote_port: Option<u16>,
    tcp: Option<bool>,
    blocked: bool,
) -> Result<(), String> {
    let ip = validate_endpoint_ip(remote_ip)?;
    if remote_port.is_some() && tcp.is_none() {
        return Err("refused: protocol (TCP/UDP) is required when blocking a specific port".to_string());
    }
    #[cfg(windows)]
    {
        let res = if unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } {
            apply_endpoint_com(&ip, remote_port, tcp, blocked)
        } else {
            run_elevated_endpoint_self(&ip, remote_port, tcp, blocked)
        };
        if let Err(ref e) = res {
            crate::error_log::record("firewall", e);
        }
        res
    }
    #[cfg(not(windows))]
    {
        let _ = (ip, remote_port, tcp, blocked);
        Err("Windows only".to_string())
    }
}

#[cfg(windows)]
fn endpoint_rule_name(ip: &str, port: Option<u16>, tcp: Option<bool>, dir: &str) -> String {
    let proto = match tcp {
        Some(true) => "tcp",
        Some(false) => "udp",
        None => "any",
    };
    let key = match port {
        Some(p) => format!("{ip}|{proto}|{p}"),
        None => format!("{ip}|{proto}|*"),
    };
    format!("FluxLimiter Endpoint Block {dir} {}", path_hash(&key))
}

#[cfg(windows)]
fn apply_endpoint_com(
    ip: &str,
    port: Option<u16>,
    tcp: Option<bool>,
    blocked: bool,
) -> Result<(), String> {
    use windows::core::BSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, VARIANT_TRUE};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, NetFwPolicy2, NetFwRule, NET_FW_ACTION_BLOCK,
        NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };

    let remove_if_present = |rules: &windows::Win32::NetworkManagement::WindowsFirewall::INetFwRules,
                             name: &str|
     -> windows::core::Result<()> {
        match unsafe { rules.Remove(&BSTR::from(name)) } {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
            Err(e) => Err(e),
        }
    };

    let mutate = || unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let rules = policy.Rules()?;
        for (dir_label, dir_val) in [("out", NET_FW_RULE_DIR_OUT), ("in", NET_FW_RULE_DIR_IN)] {
            let name = endpoint_rule_name(ip, port, tcp, dir_label);
            let _ = remove_if_present(&rules, &name);
            if blocked {
                let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
                rule.SetName(&BSTR::from(name.as_str()))?;
                rule.SetRemoteAddresses(&BSTR::from(ip))?;
                if let Some(is_tcp) = tcp {
                    // IANA protocol numbers: 6 = TCP, 17 = UDP
                    rule.SetProtocol(if is_tcp { 6 } else { 17 })?;
                    if let Some(p) = port {
                        let ps = p.to_string();
                        rule.SetRemotePorts(&BSTR::from(ps.as_str()))?;
                    }
                }
                rule.SetDirection(dir_val)?;
                rule.SetAction(NET_FW_ACTION_BLOCK)?;
                rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
                rule.SetEnabled(VARIANT_TRUE)?;
                rules.Add(&rule)?;
            }
        }
        Ok(())
    };

    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let out: windows::core::Result<()> = mutate();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    out.map_err(|e| format!("Windows Firewall endpoint update failed ({})", e.message()))
}

#[cfg(windows)]
fn run_elevated_endpoint_self(
    ip: &str,
    port: Option<u16>,
    tcp: Option<bool>,
    blocked: bool,
) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let file: Vec<u16> = me
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let flag = if blocked { "1" } else { "0" };
    let proto = match tcp {
        Some(true) => "tcp",
        Some(false) => "udp",
        None => "any",
    };
    let port_str = port.map(|p| p.to_string()).unwrap_or_else(|| "0".to_string());
    let params = format!("--set-endpoint-blocked {flag} {ip} {proto} {port_str}");
    let args: Vec<u16> = params.encode_utf16().chain(std::iter::once(0)).collect();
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
        return Err("could not start elevated helper".to_string());
    }
    let mut code: u32 = 1;
    let result = unsafe {
        let waited = WaitForSingleObject(process, 30_000);
        if waited == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code).is_ok() {
            if code == 0 {
                Ok(())
            } else {
                Err(format!("Windows Firewall endpoint update failed (exit {code})"))
            }
        } else {
            Err("Windows Firewall endpoint update did not finish in time".to_string())
        }
    };
    unsafe {
        let _ = CloseHandle(process);
    }
    result
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[test]
    fn validate_endpoint_ip_rejects_bad_and_unspecified() {
        assert_eq!(validate_endpoint_ip(" 142.250.185.78 ").unwrap(), "142.250.185.78");
        assert_eq!(validate_endpoint_ip("2001:4860:4860::8888").unwrap(), "2001:4860:4860::8888");
        assert!(validate_endpoint_ip("0.0.0.0").is_err());
        assert!(validate_endpoint_ip("::").is_err());
        assert!(validate_endpoint_ip("not-an-ip").is_err());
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
