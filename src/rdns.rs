//! Reverse DNS for the connection lists: turns a remote IP
//! into the host name it registers (its PTR record), so a
//! connection reads "lhr25s34-in-f14.1e100.net" instead of a
//! bare address. Lookups run on a few background threads and
//! land in a process-wide cache; the UI only ever reads the
//! cache, so it never waits on the network.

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
    let r = resolver();
    let mut cache = r.cache.lock().ok()?;
    match cache.get(&ip) {
        Some(Entry::Done(name)) => name.clone(),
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
