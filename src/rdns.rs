//! Host names for the connection lists. Two sources, best
//! first:
//!
//! 1. Windows' DNS client cache: the names apps on this PC
//!    actually looked up ("claude.ai", "www.youtube.com"),
//!    mapped back from the addresses they resolved to. This is
//!    what the user recognises, and it costs no network
//!    traffic. (Apps that do their own DNS, such as a browser
//!    with Secure DNS on, never reach this cache.)
//! 2. Reverse DNS (the address's PTR record), looked up on a
//!    few background threads, for addresses the cache does not
//!    know. Many servers have none; those stay as addresses.
//!
//! Everything lands in process-wide maps; the UI only reads
//! them, so it never waits on the network.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

enum Entry {
    Pending,
    Done(Option<String>),
}

struct Resolver {
    cache: Mutex<HashMap<IpAddr, Entry>>,
    tx: Mutex<Sender<IpAddr>>,
}

/// Background lookups at once (a missing PTR record can take
/// a few seconds to time out; four keep the list moving).
const WORKERS: usize = 4;
/// Cache cap: past it the cache is cleared and refilled.
const MAX_ENTRIES: usize = 4096;

fn resolver() -> &'static Resolver {
    static R: OnceLock<Resolver> = OnceLock::new();
    R.get_or_init(|| {
        let (tx, rx) = channel::<IpAddr>();
        let rx: Arc<Mutex<Receiver<IpAddr>>> = Arc::new(Mutex::new(rx));
        for _ in 0..WORKERS {
            let rx = rx.clone();
            std::thread::spawn(move || loop {
                let ip = match rx.lock() {
                    Ok(r) => match r.recv() {
                        Ok(ip) => ip,
                        Err(_) => return,
                    },
                    Err(_) => return,
                };
                let name = reverse_lookup(ip);
                if let Ok(mut c) = resolver().cache.lock() {
                    c.insert(ip, Entry::Done(name));
                }
            });
        }
        Resolver { cache: Mutex::new(HashMap::new()), tx: Mutex::new(tx) }
    })
}

/// The host name for `ip` if it is known. An address not
/// seen before is queued for lookup and reads as `None` until
/// the answer arrives. Local and special addresses are never
/// sent out.
pub fn host_name(ip: IpAddr) -> Option<String> {
    if !scope(ip).is_empty() {
        return None;
    }
    if let Some(name) = cached_lookup_name(ip) {
        return Some(name);
    }
    let r = resolver();
    let mut cache = r.cache.lock().ok()?;
    match cache.get(&ip) {
        Some(Entry::Done(name)) => name.as_deref().map(site_of),
        Some(Entry::Pending) => None,
        None => {
            if cache.len() >= MAX_ENTRIES {
                cache.clear();
            }
            cache.insert(ip, Entry::Pending);
            if let Ok(tx) = r.tx.lock() {
                let _ = tx.send(ip);
            }
            None
        }
    }
}

/// The DNS-cache map (address -> the name an app asked for),
/// rebuilt on a background thread at most every 5 s.
struct DnsCacheMap {
    map: HashMap<IpAddr, String>,
    at: Option<std::time::Instant>,
    busy: bool,
}

fn dns_cache_map() -> &'static Mutex<DnsCacheMap> {
    static M: OnceLock<Mutex<DnsCacheMap>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(DnsCacheMap { map: HashMap::new(), at: None, busy: false }))
}

fn cached_lookup_name(ip: IpAddr) -> Option<String> {
    let m = dns_cache_map();
    let mut g = m.lock().ok()?;
    let stale = g.at.map_or(true, |t| t.elapsed() > std::time::Duration::from_secs(5));
    if stale && !g.busy {
        g.busy = true;
        std::thread::spawn(|| {
            let fresh = read_dns_cache();
            if let Ok(mut g) = dns_cache_map().lock() {
                // Merge: a name seen once stays known even after
                // its cache entry expires.
                if g.map.len() > MAX_ENTRIES {
                    g.map.clear();
                }
                g.map.extend(fresh);
                g.at = Some(std::time::Instant::now());
                g.busy = false;
            }
        });
    }
    let v4 = match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4),
        _ => None,
    };
    g.map.get(&ip).or_else(|| v4.and_then(|a| g.map.get(&a))).cloned()
}

/// Read the DNS client cache: every cached name, and the A /
/// AAAA addresses it resolves to (cache only, no queries go
/// out). `DnsGetCacheDataTable` is the export `ipconfig
/// /displaydns` uses; it is not in the SDK headers, so it is
/// loaded by name and skipped if missing.
#[cfg(windows)]
fn read_dns_cache() -> HashMap<IpAddr, String> {
    use windows::core::{s, w, PCWSTR};
    use windows::Win32::NetworkManagement::Dns::{
        DnsFree, DnsQuery_W, DnsFreeFlat, DnsFreeRecordList, DNS_QUERY_NO_WIRE_QUERY, DNS_RECORDA, DNS_RECORDW, DNS_TYPE,
        DNS_TYPE_A, DNS_TYPE_AAAA,
    };
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[repr(C)]
    struct CacheEntry {
        next: *mut CacheEntry,
        name: *const u16,
        wtype: u16,
        data_len: u16,
        flags: u32,
    }
    type GetTable = unsafe extern "system" fn(*mut *mut CacheEntry) -> i32;

    let mut out = HashMap::new();
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("dnsapi.dll")) else { return out };
        let Some(proc_) = GetProcAddress(lib, s!("DnsGetCacheDataTable")) else { return out };
        let get: GetTable = std::mem::transmute(proc_);
        let mut head: *mut CacheEntry = std::ptr::null_mut();
        if get(&mut head) == 0 {
            return out;
        }
        let mut names: Vec<String> = Vec::new();
        let mut e = head;
        while !e.is_null() {
            let entry = &*e;
            if !entry.name.is_null() && (entry.wtype == DNS_TYPE_A.0 || entry.wtype == DNS_TYPE_AAAA.0) {
                let n = PCWSTR(entry.name).to_string().unwrap_or_default();
                if !n.is_empty() {
                    names.push(n);
                }
            }
            let next = entry.next;
            if !entry.name.is_null() {
                DnsFree(Some(entry.name as *const _), DnsFreeFlat);
            }
            DnsFree(Some(e as *const _), DnsFreeFlat);
            e = next;
        }
        names.sort();
        names.dedup();
        for name in names {
            let wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            for t in [DNS_TYPE_A, DNS_TYPE_AAAA] {
                let mut rec: *mut DNS_RECORDA = std::ptr::null_mut();
                let rc = DnsQuery_W(PCWSTR(wname.as_ptr()), DNS_TYPE(t.0), DNS_QUERY_NO_WIRE_QUERY, None, &mut rec, None);
                if rc.0 != 0 || rec.is_null() {
                    continue;
                }
                let mut r = rec as *mut DNS_RECORDW;
                while !r.is_null() {
                    let rr = &*r;
                    let ip = if rr.wType == DNS_TYPE_A.0 {
                        Some(IpAddr::from(rr.Data.A.IpAddress.to_ne_bytes()))
                    } else if rr.wType == DNS_TYPE_AAAA.0 {
                        Some(IpAddr::from(rr.Data.AAAA.Ip6Address.IP6Byte))
                    } else {
                        None
                    };
                    if let Some(ip) = ip {
                        // The name the app asked for, not the CDN's
                        // canonical name at the end of a CNAME chain.
                        out.entry(ip).or_insert_with(|| name.clone());
                    }
                    r = rr.pNext;
                }
                DnsFree(Some(rec as *const _), DnsFreeRecordList);
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn read_dns_cache() -> HashMap<IpAddr, String> {
    HashMap::new()
}

/// The site a reverse-DNS name belongs to: its registrable
/// domain, so "lb-140-82-112-26-iad.github.com" reads
/// "github.com" and "ec2-35-1-2-3.us-west-2.compute.
/// amazonaws.com" reads "amazonaws.com". Country second
/// levels ("co.uk", "com.eg") keep three labels.
pub fn site_of(ptr: &str) -> String {
    let ptr = ptr.trim_end_matches('.');
    let labels: Vec<&str> = ptr.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() <= 2 {
        return ptr.to_string();
    }
    let n = labels.len();
    let tld = labels[n - 1];
    let sld = labels[n - 2];
    let keep = if tld.len() == 2 && matches!(sld, "co" | "com" | "net" | "org" | "gov" | "edu" | "ac" | "ne" | "or") {
        3
    } else {
        2
    };
    labels[n - keep.min(n)..].join(".")
}

/// What kind of address this is when it is not on the
/// internet: "This PC" (loopback), "Local network" (private,
/// link-local, unique-local), "Multicast"; empty for public
/// addresses.
pub fn scope(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v) => {
            if v.is_loopback() {
                "This PC"
            } else if v.is_private() || v.is_link_local() || v.octets()[0] == 100 && (v.octets()[1] & 0xC0) == 64 {
                "Local network"
            } else if v.is_multicast() || v.is_broadcast() {
                "Multicast"
            } else if v.is_unspecified() {
                "Any"
            } else {
                ""
            }
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return scope(IpAddr::V4(v4));
            }
            let seg0 = v.segments()[0];
            if v.is_loopback() {
                "This PC"
            } else if (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00 {
                "Local network"
            } else if v.is_multicast() {
                "Multicast"
            } else if v.is_unspecified() {
                "Any"
            } else {
                ""
            }
        }
    }
}

#[cfg(windows)]
fn reverse_lookup(ip: IpAddr) -> Option<String> {
    use windows::Win32::Networking::WinSock::{socklen_t, GetNameInfoW, WSAStartup, NI_NAMEREQD, SOCKADDR, WSADATA};
    static WSA: OnceLock<bool> = OnceLock::new();
    let ok = *WSA.get_or_init(|| unsafe {
        let mut data = WSADATA::default();
        WSAStartup(0x0202, &mut data) == 0
    });
    if !ok {
        return None;
    }
    // A sockaddr_in / sockaddr_in6 laid out by hand (u64
    // backing for alignment): family, port 0, address.
    let mut buf = [0u64; 4];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, 32) };
    let len = match ip {
        IpAddr::V4(v) => {
            bytes[0..2].copy_from_slice(&2u16.to_ne_bytes()); // AF_INET
            bytes[4..8].copy_from_slice(&v.octets());
            16
        }
        IpAddr::V6(v) => {
            bytes[0..2].copy_from_slice(&23u16.to_ne_bytes()); // AF_INET6
            bytes[8..24].copy_from_slice(&v.octets());
            28
        }
    };
    let mut host = [0u16; 1025];
    let rc = unsafe {
        GetNameInfoW(buf.as_ptr() as *const SOCKADDR, socklen_t(len), Some(&mut host), None, NI_NAMEREQD as i32)
    };
    if rc != 0 {
        return None;
    }
    let end = host.iter().position(|&c| c == 0).unwrap_or(host.len());
    let name = String::from_utf16_lossy(&host[..end]);
    (!name.is_empty() && name != ip.to_string()).then_some(name)
}

#[cfg(not(windows))]
fn reverse_lookup(_ip: IpAddr) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites() {
        assert_eq!(site_of("lb-140-82-112-26-iad.github.com"), "github.com");
        assert_eq!(site_of("ec2-35-155-123-136.us-west-2.compute.amazonaws.com"), "amazonaws.com");
        assert_eq!(site_of("host.example.co.uk"), "example.co.uk");
        assert_eq!(site_of("a.b.te.com.eg."), "te.com.eg");
        assert_eq!(site_of("github.com"), "github.com");
    }

    #[test]
    fn scopes() {
        assert_eq!(scope("127.0.0.1".parse().unwrap()), "This PC");
        assert_eq!(scope("192.168.1.5".parse().unwrap()), "Local network");
        assert_eq!(scope("10.0.0.1".parse().unwrap()), "Local network");
        assert_eq!(scope("100.72.1.1".parse().unwrap()), "Local network");
        assert_eq!(scope("142.251.152.4".parse().unwrap()), "");
        assert_eq!(scope("::1".parse().unwrap()), "This PC");
        assert_eq!(scope("fe80::1".parse().unwrap()), "Local network");
        assert_eq!(scope("2a00:1450::1".parse().unwrap()), "");
    }
}
