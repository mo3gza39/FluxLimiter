//! Per-socket rows for the Connections page. The rows come from
//! the IP Helper owner tables on Windows (`win_tables`); this
//! module holds the platform-neutral type and the small
//! decoding helpers so they can be unit-tested anywhere.

use std::net::IpAddr;

/// One open socket as the OS reports it. No byte counts: the
/// owner tables do not carry them, and FluxLimiter shows only
/// measured numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnRow {
    pub pid: u32,
    /// true = TCP, false = UDP.
    pub tcp: bool,
    pub local: (IpAddr, u16),
    /// TCP peer; None for UDP (connectionless).
    pub remote: Option<(IpAddr, u16)>,
    /// TCP state name ("Established", "Listen", ...); empty for UDP.
    pub state: &'static str,
}

/// The tables store a port in the low 16 bits of a DWORD, in
/// network byte order.
pub fn port_from_net(dw: u32) -> u16 {
    u16::from_be((dw & 0xffff) as u16)
}

/// MIB_TCP_STATE value -> display name.
pub fn tcp_state_name(state: u32) -> &'static str {
    match state {
        1 => "Closed",
        2 => "Listen",
        3 => "Syn sent",
        4 => "Syn received",
        5 => "Established",
        6 => "Fin wait 1",
        7 => "Fin wait 2",
        8 => "Close wait",
        9 => "Closing",
        10 => "Last ack",
        11 => "Time wait",
        12 => "Delete TCB",
        _ => "Unknown",
    }
}

/// "addr:port", with IPv6 addresses bracketed.
pub fn endpoint(ep: &(IpAddr, u16)) -> String {
    match ep.0 {
        IpAddr::V4(a) => format!("{a}:{}", ep.1),
        IpAddr::V6(a) => format!("[{a}]:{}", ep.1),
    }
}

/// Name and executable path for each PID, from one process
/// snapshot (the same sysinfo source `win_tables::active_apps`
/// uses, which still names protected processes whose path an
/// unelevated query cannot read). Unknown PIDs get "PID n".
pub fn process_info(pids: &[u32]) -> std::collections::HashMap<u32, (String, String)> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut out = std::collections::HashMap::new();
    for &pid in pids {
        if out.contains_key(&pid) {
            continue;
        }
        let (name, mut exe) = sys
            .process(Pid::from_u32(pid))
            .map(|p| {
                (
                    p.name().to_string_lossy().into_owned(),
                    p.exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default(),
                )
            })
            .unwrap_or_else(|| (format!("PID {pid}"), String::new()));
        #[cfg(windows)]
        if exe.is_empty() {
            exe = crate::win_tables::canonical_path(&name);
        }
        out.insert(pid, (name, exe));
    }
    out
}

/// The current socket table (empty off Windows).
pub fn snapshot() -> Vec<ConnRow> {
    #[cfg(windows)]
    {
        crate::win_tables::connections()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn port_is_network_order() {
        // Port 443 = 0x01BB, stored big-endian in the low word:
        // bytes BB 01 read as a little-endian u16 = 0xBB01.
        let raw = u16::from_ne_bytes(443u16.to_be_bytes()) as u32;
        assert_eq!(port_from_net(raw), 443);
        // High bits are ignored.
        assert_eq!(port_from_net(raw | 0xABCD_0000), 443);
    }

    #[test]
    fn endpoints_format() {
        assert_eq!(endpoint(&(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 8080)), "10.0.0.2:8080");
        assert_eq!(endpoint(&(IpAddr::V6(Ipv6Addr::LOCALHOST), 53)), "[::1]:53");
    }

    #[test]
    fn states() {
        assert_eq!(tcp_state_name(5), "Established");
        assert_eq!(tcp_state_name(2), "Listen");
        assert_eq!(tcp_state_name(99), "Unknown");
    }
}
