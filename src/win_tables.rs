//! Windows: processes owning TCP/UDP connections, via the IP Helper
//! extended tables (the same source NetLimiter-class tools use for the
//! connection -> PID map). Byte counts per connection are NOT available
//! here; per-app accounting is ETW's job.

use crate::monitor::AppTraffic;
use std::collections::HashMap;
use sysinfo::{ProcessesToUpdate, System};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCPROW_OWNER_PID, MIB_UDPROW_OWNER_PID,
    TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::AF_INET;

fn table_bytes(kind_tcp: bool) -> Option<Vec<u8>> {
    table_bytes_af(kind_tcp, AF_INET.0 as u32)
}

fn table_bytes_af(kind_tcp: bool, af: u32) -> Option<Vec<u8>> {
    // The table can grow between the size query and the fill
    // (sockets open all the time): retry with the new size and
    // some headroom instead of returning nothing for this poll.
    let mut size: u32 = 0;
    for _ in 0..4 {
        let mut buf = vec![0u8; size as usize];
        let ptr = if buf.is_empty() { None } else { Some(buf.as_mut_ptr() as *mut _) };
        let rc = unsafe {
            if kind_tcp {
                GetExtendedTcpTable(ptr, &mut size, false, af, TCP_TABLE_OWNER_PID_ALL, 0)
            } else {
                GetExtendedUdpTable(ptr, &mut size, false, af, UDP_TABLE_OWNER_PID, 0)
            }
        };
        if rc == 0 && !buf.is_empty() {
            return Some(buf);
        }
        if rc != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 {
            return None;
        }
        size += size / 8 + 1024;
    }
    None
}

fn count_connections() -> HashMap<u32, u32> {
    let mut counts: HashMap<u32, u32> = HashMap::new();
    if let Some(buf) = table_bytes(true) {
        if buf.len() >= 4 {
            let n = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
            let stride = std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
            for i in 0..n {
                let off = 4 + i * stride;
                if off + stride > buf.len() {
                    break;
                }
                let row = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(off) as *const MIB_TCPROW_OWNER_PID)
                };
                // skip CLOSED (1) and TIME_WAIT (11)
                if row.dwState != 1 && row.dwState != 11 && row.dwOwningPid != 0 {
                    *counts.entry(row.dwOwningPid).or_default() += 1;
                }
            }
        }
    }
    if let Some(buf) = table_bytes(false) {
        if buf.len() >= 4 {
            let n = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
            let stride = std::mem::size_of::<MIB_UDPROW_OWNER_PID>();
            for i in 0..n {
                let off = 4 + i * stride;
                if off + stride > buf.len() {
                    break;
                }
                let row = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(off) as *const MIB_UDPROW_OWNER_PID)
                };
                if row.dwOwningPid != 0 {
                    *counts.entry(row.dwOwningPid).or_default() += 1;
                }
            }
        }
    }
    counts
}

/// Resolve one PID's executable path (empty when the process
/// is gone or protected). Used by the monitor to attribute
/// ETW per-PID byte totals to applications.
pub fn pid_path(pid: u32) -> String {
    use windows::core::PWSTR;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(_) => return String::new(),
        };
        // 1024 UTF-16 units: the old 260 (MAX_PATH) silently
        // failed every longer install path, merging those
        // processes' bytes into the System row.
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let result = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        match result {
            Ok(()) => String::from_utf16_lossy(&buf[..len as usize]),
            Err(_) => String::new(),
        }
    }
}

/// A process's creation time as a single u64 (the raw
/// FILETIME pair combined), or 0 when it cannot be read.
/// Used as a PID-reuse guard: Windows recycles PIDs, and a
/// creation time is what tells "the same process as last
/// poll" apart from "a new process wearing a recycled PID".
pub fn pid_creation(pid: u32) -> u64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(_) => return 0,
        };
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let result = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        match result {
            Ok(()) => ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64,
            Err(_) => 0,
        }
    }
}

/// Canonical install location for a protected system binary
/// whose path a process query cannot read (PPL processes
/// such as lsass.exe): System32 first, then SysWOW64, then
/// the Windows directory itself. A candidate is accepted
/// only when the file actually exists there, so a wrong
/// guess can never attach a rule or an icon to a path that
/// is not real.
pub fn canonical_path(name: &str) -> String {
    if name.is_empty() || !name.to_ascii_lowercase().ends_with(".exe") {
        return String::new();
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    for sub in ["System32", "SysWOW64", ""] {
        let candidate = if sub.is_empty() {
            format!("{root}\\{name}")
        } else {
            format!("{root}\\{sub}\\{name}")
        };
        if std::path::Path::new(&candidate).exists() {
            return candidate;
        }
    }
    String::new()
}

pub fn active_apps() -> Vec<AppTraffic> {
    let counts = count_connections();
    if counts.is_empty() {
        return Vec::new();
    }
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    // Aggregate per executable (the product rule: one entry per
    // exe path, shared by all its PIDs — same as the rules).
    // Showing one row per PID made multi-process apps (browsers!)
    // appear several times and made a single Block look like it
    // "spread" across the list when all its rows flipped at once.
    struct Entry {
        pid: u32,
        name: String,
        exe_path: String,
        connections: u32,
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(counts.len());
    for (pid, connections) in counts {
        let (name, mut exe_path) = sys
            .process(sysinfo::Pid::from_u32(pid))
            .map(|p| {
                (
                    p.name().to_string_lossy().into_owned(),
                    p.exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default(),
                )
            })
            .unwrap_or_else(|| (format!("PID {pid}"), String::new()));
        // A protected process whose path the query could not
        // read still gets its real path when the binary sits
        // at its canonical system location — which also gives
        // it its real icon and working rule controls.
        if exe_path.is_empty() {
            exe_path = canonical_path(&name);
        }
        entries.push(Entry { pid, name, exe_path, connections });
    }
    let mut by_exe: std::collections::HashMap<String, AppTraffic> = std::collections::HashMap::new();
    let mut pathless: Vec<Entry> = Vec::new();
    for e in entries {
        if e.exe_path.is_empty() {
            pathless.push(e);
            continue;
        }
        let key = e.exe_path.to_ascii_lowercase();
        match by_exe.get_mut(&key) {
            Some(existing) => {
                if e.connections > existing.connections {
                    existing.pid = e.pid;
                }
                existing.connections += e.connections;
            }
            None => {
                by_exe.insert(
                    key,
                    AppTraffic { pid: e.pid, name: e.name, exe_path: e.exe_path, connections: e.connections, ..Default::default() },
                );
            }
        }
    }
    // Path-less entries are protected system processes whose
    // path an unelevated query cannot read (most svchost.exe
    // instances). They join the same-named entry that HAS a path
    // when there is exactly one; the rest merge among themselves
    // by name. Before this pass, each became its own row and
    // svchost.exe appeared three times in the list.
    for e in pathless {
        let lname = e.name.to_ascii_lowercase();
        let mut found: Option<&mut AppTraffic> = None;
        let mut n_matches = 0usize;
        for a in by_exe.values_mut() {
            if a.name.to_ascii_lowercase() == lname {
                n_matches += 1;
                if found.is_none() {
                    found = Some(a);
                } else {
                    found = None;
                }
            }
        }
        if n_matches == 1 {
            if let Some(a) = found {
                a.connections += e.connections;
                continue;
            }
        }
        let key = format!("name:{lname}");
        match by_exe.get_mut(&key) {
            Some(existing) => {
                existing.connections += e.connections;
            }
            None => {
                by_exe.insert(
                    key,
                    AppTraffic { pid: e.pid, name: e.name, exe_path: String::new(), connections: e.connections, ..Default::default() },
                );
            }
        }
    }
    let mut apps: Vec<AppTraffic> = by_exe.into_values().collect();
    // Most connections first; name as a stable tiebreak so rows
    // do not swap places every second when counts are equal.
    apps.sort_by(|a, b| {
        b.connections
            .cmp(&a.connections)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

/// Every row of the IPv4 and IPv6 TCP/UDP owner tables, one
/// entry per socket, for the Connections page. Only what the
/// tables report: protocol, endpoints, TCP state and owning
/// PID (no per-socket byte counts exist in this API). TCP rows
/// in TIME_WAIT / CLOSED and rows owned by PID 0 are skipped,
/// matching `count_connections`.
pub fn connections() -> Vec<crate::connections::ConnRow> {
    use crate::connections::{port_from_net, tcp_state_name, ConnRow};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows::Win32::NetworkManagement::IpHelper::{MIB_TCP6ROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID};
    use windows::Win32::Networking::WinSock::AF_INET6;

    fn rows<T>(buf: &[u8]) -> Vec<T> {
        let mut out = Vec::new();
        if buf.len() < 4 {
            return out;
        }
        let n = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
        let stride = std::mem::size_of::<T>();
        // The v6 rows hold only u32 / u8 fields, so the first
        // row starts at offset 4 for every table kind.
        for i in 0..n {
            let off = 4 + i * stride;
            if off + stride > buf.len() {
                break;
            }
            out.push(unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const T) });
        }
        out
    }
    let v4 = |a: u32| IpAddr::V4(Ipv4Addr::from(a.to_ne_bytes()));
    let v6 = |a: [u8; 16]| IpAddr::V6(Ipv6Addr::from(a));

    let mut out: Vec<ConnRow> = Vec::new();
    if let Some(buf) = table_bytes_af(true, AF_INET.0 as u32) {
        for r in rows::<MIB_TCPROW_OWNER_PID>(&buf) {
            if r.dwState == 1 || r.dwState == 11 || r.dwOwningPid == 0 {
                continue;
            }
            out.push(ConnRow {
                pid: r.dwOwningPid,
                tcp: true,
                local: (v4(r.dwLocalAddr), port_from_net(r.dwLocalPort)),
                remote: Some((v4(r.dwRemoteAddr), port_from_net(r.dwRemotePort))),
                state: tcp_state_name(r.dwState),
            });
        }
    }
    if let Some(buf) = table_bytes_af(true, AF_INET6.0 as u32) {
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(&buf) {
            if r.dwState == 1 || r.dwState == 11 || r.dwOwningPid == 0 {
                continue;
            }
            out.push(ConnRow {
                pid: r.dwOwningPid,
                tcp: true,
                local: (v6(r.ucLocalAddr), port_from_net(r.dwLocalPort)),
                remote: Some((v6(r.ucRemoteAddr), port_from_net(r.dwRemotePort))),
                state: tcp_state_name(r.dwState),
            });
        }
    }
    if let Some(buf) = table_bytes_af(false, AF_INET.0 as u32) {
        for r in rows::<MIB_UDPROW_OWNER_PID>(&buf) {
            if r.dwOwningPid == 0 {
                continue;
            }
            out.push(ConnRow {
                pid: r.dwOwningPid,
                tcp: false,
                local: (v4(r.dwLocalAddr), port_from_net(r.dwLocalPort)),
                remote: None,
                state: "",
            });
        }
    }
    if let Some(buf) = table_bytes_af(false, AF_INET6.0 as u32) {
        for r in rows::<MIB_UDP6ROW_OWNER_PID>(&buf) {
            if r.dwOwningPid == 0 {
                continue;
            }
            out.push(ConnRow {
                pid: r.dwOwningPid,
                tcp: false,
                local: (v6(r.ucLocalAddr), port_from_net(r.dwLocalPort)),
                remote: None,
                state: "",
            });
        }
    }
    out
}

/// Names of the connected adapters that are real hardware (the
/// same friendly names sysinfo uses). Empty when none is, or when
/// Windows cannot be asked.
pub fn hardware_adapters() -> std::collections::HashSet<String> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows::Win32::NetworkManagement::Ndis::MediaConnectStateDisconnected;
    const HARDWARE_INTERFACE: u8 = 1;
    let mut out = std::collections::HashSet::new();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return out;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for r in rows {
            if r.InterfaceAndOperStatusFlags._bitfield & HARDWARE_INTERFACE != 0
                && r.MediaConnectState != MediaConnectStateDisconnected
            {
                let len = r.Alias.iter().position(|&c| c == 0).unwrap_or(r.Alias.len());
                out.insert(String::from_utf16_lossy(&r.Alias[..len]));
            }
        }
        FreeMibTable(table as *const _);
    }
    out
}
