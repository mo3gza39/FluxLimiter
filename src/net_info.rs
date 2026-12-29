//! Background active-network name and metered-connection detection (Windows NLM + netsh fallback).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Refresh the connected network name and metered state on a worker thread.
/// Windows' Network List Manager is asked first: it is the source Windows
/// itself uses for the taskbar's network name, so it reports the real SSID
/// on Wi-Fi and the network name on a cable. The `netsh wlan` parse stays
/// as a fallback for when the COM call fails outright.
pub(crate) fn spawn_net_info_refresh(
    slot: &Arc<Mutex<Option<(String, bool)>>>,
    metered_slot: &Arc<AtomicBool>,
    busy: &Arc<AtomicBool>,
) {
    if busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let slot = slot.clone();
    let metered_slot = metered_slot.clone();
    let busy = busy.clone();
    std::thread::spawn(move || {
        // `None` in the slot means "not asked yet", so an answer
        // is always stored: offline used to look like a query that
        // never ended.
        let info = query_net_info();
        let metered = if info.1 { is_metered_connection() } else { false };
        metered_slot.store(metered, Ordering::Relaxed);
        if let Ok(mut g) = slot.lock() {
            *g = Some(info);
        }
        busy.store(false, Ordering::Release);
    });
}

#[cfg(windows)]
fn is_metered_connection() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let metered = (|| -> windows::core::Result<bool> {
            let profile = NetworkInformation::GetInternetConnectionProfile()?;
            let cost = profile.GetConnectionCost()?;
            let ct = cost.NetworkCostType()?;
            Ok(matches!(ct, NetworkCostType::Fixed | NetworkCostType::Variable))
        })()
        .unwrap_or(false);
        if init {
            CoUninitialize();
        }
        metered
    }
}

#[cfg(not(windows))]
fn is_metered_connection() -> bool {
    false
}

#[cfg(windows)]
fn query_net_info() -> (String, bool) {
    match network_name_nlm() {
        Some(Some(name)) => (name, true),
        Some(None) => ("No network".to_string(), false),
        None => query_net_info_netsh().unwrap_or_else(|| ("Unknown network".to_string(), false)),
    }
}

/// The Network List Manager lookup (COM, worker thread
/// only): the first connected network's name — for Wi-Fi
/// that name IS the SSID — or `Some(None)` when Windows says
/// that none is connected. Any failure along the way returns
/// None so the caller falls back to the netsh parse.
#[cfg(windows)]
fn network_name_nlm() -> Option<Option<String>> {
    use windows::Win32::Networking::NetworkListManager::{
        INetwork, INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Option<Option<String>> {
            let mgr: INetworkListManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
            let en = mgr.GetNetworks(NLM_ENUM_NETWORK_CONNECTED).ok()?;
            let mut arr: [Option<INetwork>; 1] = [None];
            let mut fetched: u32 = 0;
            en.Next(&mut arr, Some(&mut fetched)).ok()?;
            let Some(net) = arr[0].take() else {
                return Some(None);
            };
            let name = net.GetName().ok()?.to_string();
            if name.is_empty() {
                return None;
            }
            Some(Some(name))
        })();
        if init {
            CoUninitialize();
        }
        result
    }
}

#[cfg(windows)]
fn query_net_info_netsh() -> Option<(String, bool)> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("netsh")
        .args(["wlan", "show", "interfaces"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ssid: Option<String> = None;
    let mut connected = false;
    for line in text.lines() {
        let t = line.trim();
        if ssid.is_none() {
            if let Some(rest) = t.strip_prefix("SSID") {
                let v = rest.trim().trim_start_matches(':').trim();
                if !v.is_empty() {
                    ssid = Some(v.to_string());
                }
            }
        }
        if t.starts_with("State") {
            connected = t.contains("connected") && !t.contains("disconnected");
        }
    }
    ssid.map(|s| (s, connected))
}

#[cfg(not(windows))]
fn query_net_info() -> (String, bool) {
    ("Unknown network".to_string(), false)
}
