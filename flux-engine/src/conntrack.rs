//! Seeding the flow map from the system connection
//! tables.
//!
//! The FLOW layer only reports flows that are
//! established after the engine starts, and the engine
//! only records the ones whose exe is already limited
//! at that moment — so a connection that was already
//! open when a limit landed (the reported bug: set a
//! limit on an app mid-download and nothing happens)
//! is never attributed and its packets pass unshaped.
//!
//! The seed closes that hole: the OS connection tables
//! (GetExtendedTcpTable / GetExtendedUdpTable, owner
//! PID included) list every live connection, whoever
//! opened it and whenever. The engine seeds from them
//! when it starts and whenever a limit is set, a
//! background thread refreshes the seed about once a
//! second (which also prunes connections that have
//! closed and PIDs that have exited), and the capture
//! loop can force a rate-limited rescan when a packet's
//! flow is unknown.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;

/// A connection's identity: protocol, both endpoints.
/// Built identically from FLOW-layer events, from
/// parsed packet headers and from connection-table
/// rows, so all three meet in one map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlowKey {
    pub proto: u8,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
}

/// One row of the system connection table. UDP rows
/// have no remote endpoint in the table (remote port
/// is 0); they seed by local endpoint instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnRow {
    pub proto: u8,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub pid: u32,
}

/// The seeded part of the flow attribution: exact
/// 5-tuples for TCP, local endpoints for UDP. Rebuilt
/// wholesale on every refresh — whatever the latest
/// table read no longer lists is pruned.
#[derive(Default)]
pub struct SeededFlows {
    tcp: HashMap<FlowKey, Arc<str>>,
    udp_local: HashMap<(IpAddr, u16), Arc<str>>,
}

impl SeededFlows {
    /// Replace the seed with the rows that belong to
    /// limited exes. `exe_of_pid` resolves a PID to its
    /// normalized exe path. Returns how many entries
    /// the seed holds now.
    pub fn refresh(
        &mut self,
        rows: &[ConnRow],
        exe_of_pid: impl Fn(u32) -> Option<Arc<str>>,
        limited: &HashSet<Arc<str>>,
    ) -> usize {
        let mut tcp: HashMap<FlowKey, Arc<str>> = HashMap::new();
        let mut udp_local: HashMap<(IpAddr, u16), Arc<str>> = HashMap::new();
        for row in rows {
            if row.pid == 0 {
                continue;
            }
            let Some(exe) = exe_of_pid(row.pid) else {
                continue;
            };
            let Some(interned) = limited.get(&exe) else {
                continue;
            };
            if row.proto == 17 {
                udp_local.insert((row.local, row.local_port), Arc::clone(interned));
            } else {
                tcp.insert(
                    FlowKey {
                        proto: row.proto,
                        local: row.local,
                        local_port: row.local_port,
                        remote: row.remote,
                        remote_port: row.remote_port,
                    },
                    Arc::clone(interned),
                );
            }
        }
        let n = tcp.len() + udp_local.len();
        self.tcp = tcp;
        self.udp_local = udp_local;
        n
    }

    /// Attribute a packet's flow: exact 5-tuple first,
    /// then the UDP local-endpoint fallback.
    pub fn lookup(&self, key: &FlowKey) -> Option<&Arc<str>> {
        if let Some(exe) = self.tcp.get(key) {
            return Some(exe);
        }
        if key.proto == 17 {
            if let Some(exe) = self.udp_local.get(&(key.local, key.local_port)) {
                return Some(exe);
            }
            // A socket bound to the wildcard address (QUIC, games,
            // torrent clients) is listed as 0.0.0.0:port or [::]:port
            // while its packets carry the NIC's real address; a
            // dual-stack [::] socket also carries IPv4 packets.
            for unspec in [
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
            ] {
                if let Some(exe) = self.udp_local.get(&(unspec, key.local_port)) {
                    return Some(exe);
                }
            }
        }
        None
    }

    pub fn clear(&mut self) {
        self.tcp.clear();
        self.udp_local.clear();
    }

    pub fn len(&self) -> usize {
        self.tcp.len() + self.udp_local.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tcp.is_empty() && self.udp_local.is_empty()
    }
}

/// An IPv4 address as the IpHelper tables store it: four
/// network-order bytes inside a DWORD, so the first octet is the
/// first byte in memory. `Ipv4Addr::from(u32)` would read the
/// DWORD as a host-order number and reverse the octets.
#[cfg_attr(not(windows), allow(dead_code))]
fn ipv4_from_table_dword(raw: u32) -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::from(raw.to_ne_bytes())
}

/// Read the TCP + UDP connection tables (v4 and v6)
/// with owner PIDs. `None` when the read failed, so
/// the caller keeps the previous seed; an empty vec
/// is a successful read of an empty table.
#[cfg(windows)]
pub fn read_connection_table() -> Option<Vec<ConnRow>> {
    imp::read_all()
}

#[cfg(not(windows))]
pub fn read_connection_table() -> Option<Vec<ConnRow>> {
    Some(Vec::new())
}

#[cfg(windows)]
mod imp {
    use super::ipv4_from_table_dword as ipv4;
    use super::ConnRow;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID,
        MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
        MIB_UDP6TABLE_OWNER_PID, MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    /// The two-call sizing pattern the IpHelper table
    /// APIs expect: ask for the size, allocate, fill.
    unsafe fn fetch(
        mut call: impl FnMut(Option<*mut std::ffi::c_void>, *mut u32) -> u32,
    ) -> Option<Vec<u8>> {
        let mut size: u32 = 0;
        let rc = call(None, &mut size);
        if rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }
        // A connection can open between the size query and the
        // fill: leave slack and retry a few times on a short
        // buffer instead of giving up on the whole table.
        for _ in 0..4 {
            let mut cap = size.saturating_add(4096);
            let mut buf = vec![0u8; cap as usize];
            let rc = call(Some(buf.as_mut_ptr() as *mut std::ffi::c_void), &mut cap);
            if rc == 0 {
                buf.truncate(cap as usize);
                return Some(buf);
            }
            if rc != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
            size = cap;
        }
        None
    }

    /// Ports in the table are stored in network byte
    /// order inside the low half of the DWORD.
    fn port(raw: u32) -> u16 {
        u16::from_be(raw as u16)
    }

    pub fn read_all() -> Option<Vec<ConnRow>> {
        let mut rows = Vec::new();
        let mut any = false;
        unsafe {
            if let Some(buf) = fetch(|p, s| {
                GetExtendedTcpTable(p, s, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0)
            }) {
                any = true;
                let t = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
                let slice = std::slice::from_raw_parts(
                    t.table.as_ptr(),
                    t.dwNumEntries as usize,
                );
                rows.extend(slice.iter().filter_map(tcp4_row));
            }
            if let Some(buf) = fetch(|p, s| {
                GetExtendedTcpTable(p, s, false, AF_INET6.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0)
            }) {
                any = true;
                let t = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
                let slice = std::slice::from_raw_parts(
                    t.table.as_ptr(),
                    t.dwNumEntries as usize,
                );
                rows.extend(slice.iter().filter_map(tcp6_row));
            }
            if let Some(buf) = fetch(|p, s| {
                GetExtendedUdpTable(p, s, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0)
            }) {
                any = true;
                let t = &*(buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
                let slice = std::slice::from_raw_parts(
                    t.table.as_ptr(),
                    t.dwNumEntries as usize,
                );
                rows.extend(slice.iter().filter_map(udp4_row));
            }
            if let Some(buf) = fetch(|p, s| {
                GetExtendedUdpTable(p, s, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0)
            }) {
                any = true;
                let t = &*(buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID);
                let slice = std::slice::from_raw_parts(
                    t.table.as_ptr(),
                    t.dwNumEntries as usize,
                );
                rows.extend(slice.iter().filter_map(udp6_row));
            }
        }
        if any {
            Some(rows)
        } else {
            None
        }
    }

    fn tcp4_row(r: &MIB_TCPROW_OWNER_PID) -> Option<ConnRow> {
        let remote_port = port(r.dwRemotePort);
        if r.dwOwningPid == 0 || remote_port == 0 || r.dwRemoteAddr == 0 {
            return None;
        }
        Some(ConnRow {
            proto: 6,
            local: IpAddr::V4(ipv4(r.dwLocalAddr)),
            local_port: port(r.dwLocalPort),
            remote: IpAddr::V4(ipv4(r.dwRemoteAddr)),
            remote_port,
            pid: r.dwOwningPid,
        })
    }

    fn tcp6_row(r: &MIB_TCP6ROW_OWNER_PID) -> Option<ConnRow> {
        let remote_port = port(r.dwRemotePort);
        if r.dwOwningPid == 0 || remote_port == 0 {
            return None;
        }
        Some(ConnRow {
            proto: 6,
            local: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
            local_port: port(r.dwLocalPort),
            remote: IpAddr::V6(Ipv6Addr::from(r.ucRemoteAddr)),
            remote_port,
            pid: r.dwOwningPid,
        })
    }

    fn udp4_row(r: &MIB_UDPROW_OWNER_PID) -> Option<ConnRow> {
        if r.dwOwningPid == 0 {
            return None;
        }
        Some(ConnRow {
            proto: 17,
            local: IpAddr::V4(ipv4(r.dwLocalAddr)),
            local_port: port(r.dwLocalPort),
            remote: IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            remote_port: 0,
            pid: r.dwOwningPid,
        })
    }

    fn udp6_row(r: &MIB_UDP6ROW_OWNER_PID) -> Option<ConnRow> {
        if r.dwOwningPid == 0 {
            return None;
        }
        Some(ConnRow {
            proto: 17,
            local: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
            local_port: port(r.dwLocalPort),
            remote: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            remote_port: 0,
            pid: r.dwOwningPid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn exe_of(pid: u32) -> Option<Arc<str>> {
        match pid {
            10 => Some(Arc::from("c:\\apps\\idm.exe")),
            11 => Some(Arc::from("c:\\apps\\idm.exe")),
            20 => Some(Arc::from("c:\\apps\\other.exe")),
            _ => None,
        }
    }

    fn limited() -> HashSet<Arc<str>> {
        HashSet::from([Arc::from("c:\\apps\\idm.exe")])
    }

    fn tcp_row(pid: u32, local_port: u16, remote_port: u16) -> ConnRow {
        ConnRow {
            proto: 6,
            local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
            local_port,
            remote: IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            remote_port,
            pid,
        }
    }

    #[test]
    fn seed_keeps_only_limited_exes_and_all_their_pids() {
        let mut seed = SeededFlows::default();
        let rows = vec![
            tcp_row(10, 5001, 443),  // limited exe, pid 1
            tcp_row(11, 5002, 443),  // limited exe, pid 2 (shared limit)
            tcp_row(20, 5003, 443),  // not limited
            tcp_row(99, 5004, 443),  // unknown pid
            tcp_row(0, 5005, 443),   // no owner
        ];
        let n = seed.refresh(&rows, exe_of, &limited());
        assert_eq!(n, 2);
        for lp in [5001, 5002] {
            let key = FlowKey {
                proto: 6,
                local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
                local_port: lp,
                remote: IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                remote_port: 443,
            };
            assert_eq!(seed.lookup(&key).map(|s| s.as_ref()), Some("c:\\apps\\idm.exe"));
        }
    }

    #[test]
    fn refresh_prunes_closed_connections_and_dropped_limits() {
        let mut seed = SeededFlows::default();
        let rows = vec![tcp_row(10, 5001, 443), tcp_row(10, 5002, 80)];
        assert_eq!(seed.refresh(&rows, exe_of, &limited()), 2);
        // The 5002 connection closed: the next table read
        // no longer lists it, so the seed drops it.
        let rows = vec![tcp_row(10, 5001, 443)];
        assert_eq!(seed.refresh(&rows, exe_of, &limited()), 1);
        let gone = FlowKey {
            proto: 6,
            local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
            local_port: 5002,
            remote: IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            remote_port: 80,
        };
        assert_eq!(seed.lookup(&gone), None);
        // The limit went away entirely: nothing seeds.
        assert_eq!(seed.refresh(&rows, exe_of, &HashSet::new()), 0);
        assert!(seed.is_empty());
    }

    #[test]
    fn table_dword_keeps_the_octet_order() {
        // 192.168.1.5 sits in memory as [192, 168, 1, 5]
        // whatever the host byte order is.
        let raw = u32::from_ne_bytes([192, 168, 1, 5]);
        assert_eq!(ipv4_from_table_dword(raw), Ipv4Addr::new(192, 168, 1, 5));
    }

    #[test]
    fn wildcard_udp_socket_matches_packets_on_the_real_address() {
        let mut seed = SeededFlows::default();
        let rows = vec![ConnRow {
            proto: 17,
            local: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            local_port: 443,
            remote: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            remote_port: 0,
            pid: 10,
        }];
        assert_eq!(seed.refresh(&rows, exe_of, &limited()), 1);
        let key = FlowKey {
            proto: 17,
            local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
            local_port: 443,
            remote: IpAddr::V4(Ipv4Addr::new(142, 250, 1, 1)),
            remote_port: 443,
        };
        assert_eq!(seed.lookup(&key).map(|s| s.as_ref()), Some("c:\\apps\\idm.exe"));
        let other_port = FlowKey { local_port: 444, ..key };
        assert_eq!(seed.lookup(&other_port), None);
    }

    #[test]
    fn udp_rows_seed_by_local_endpoint() {
        let mut seed = SeededFlows::default();
        let rows = vec![ConnRow {
            proto: 17,
            local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
            local_port: 5353,
            remote: IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            remote_port: 0,
            pid: 10,
        }];
        assert_eq!(seed.refresh(&rows, exe_of, &limited()), 1);
        // A UDP packet to any remote matches by its
        // local endpoint.
        let key = FlowKey {
            proto: 17,
            local: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
            local_port: 5353,
            remote: IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            remote_port: 53,
        };
        assert_eq!(seed.lookup(&key).map(|s| s.as_ref()), Some("c:\\apps\\idm.exe"));
        // A different local port does not.
        let other = FlowKey {
            local_port: 9999,
            ..key
        };
        assert_eq!(seed.lookup(&other), None);
    }
}
