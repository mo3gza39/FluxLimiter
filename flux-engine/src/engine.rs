//! The limiting engine: flow tracking, packet capture and the
//! shaping loop. See the crate docs for the model.
//!
//! WinDivert is reached through the runtime-loaded bindings
//! in [`crate::ffi`], so handles are plain values that any
//! thread can close — closing a handle is what makes a
//! blocked recv fail, which is how the engine stops cleanly
//! inside a long-lived process. Only the stop sequence closes
//! handles, and only once, so a recycled handle value can
//! never be closed twice by mistake.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sysinfo::{ProcessesToUpdate, System};

use crate::conntrack::{self, FlowKey, SeededFlows};
use crate::ffi::{self, WinDivertAddress};

use crate::shaper::{Counters, DelayQueue, QueuedPacket, TokenBucket, MAX_WAIT};

/// One app's limits. `None` on a side means unlimited there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub down_kbps: Option<u32>,
    pub up_kbps: Option<u32>,
}

/// Cumulative per-app engine counters (bytes are wire bytes of
/// shaped traffic, counted at reinjection).
#[derive(Debug, Clone, PartialEq)]
pub struct ExeStat {
    pub exe: String,
    pub down_bytes: u64,
    pub up_bytes: u64,
    pub queued: u64,
    pub dropped: u64,
}

#[derive(PartialEq)]
enum Life {
    Stopped,
    Running,
    Stopping,
}

struct Inner {
    /// exe path (lowercase) -> its limit. The engine runs iff
    /// this is non-empty and the handles opened.
    limits: RwLock<HashMap<String, Limit>>,
    limits_version: AtomicU64,
    flows: RwLock<HashMap<FlowKey, String>>,
    /// Attribution seeded from the OS connection tables
    /// (see conntrack): covers connections that were
    /// already open when their exe's limit landed.
    seeded: RwLock<SeededFlows>,
    /// The seeder's own process snapshot, separate from
    /// the flow loop's.
    seed_sys: Mutex<System>,
    last_seed: Mutex<Instant>,
    /// Set by the capture loop when it meets a flow it cannot
    /// attribute; the seed thread serves it. The capture loop
    /// must never scan the OS tables itself: that walks every
    /// process and would stall all packets for tens of ms.
    seed_requested: AtomicBool,
    counters: RwLock<HashMap<String, Arc<Counters>>>,
    queue: DelayQueue,
    stop: AtomicBool,
    running: AtomicBool,
    last_error: RwLock<Option<String>>,
    life: Mutex<Life>,
    life_cv: Condvar,
    /// (flow, network) raw handle values; 0 = none. Only the
    /// stop sequence takes and closes them.
    handles: Mutex<(isize, isize)>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Inner {
    fn counters_for(&self, exe: &str) -> Arc<Counters> {
        if let Some(c) = self.counters.read().unwrap().get(exe) {
            return c.clone();
        }
        self.counters
            .write()
            .unwrap()
            .entry(exe.to_string())
            .or_default()
            .clone()
    }
}

/// The shared engine handle. Cheap to keep, not `Clone` on
/// purpose: exactly one owner drives the lifecycle.
pub struct Engine {
    inner: Arc<Inner>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                limits: RwLock::new(HashMap::new()),
                limits_version: AtomicU64::new(0),
                flows: RwLock::new(HashMap::new()),
                seeded: RwLock::new(SeededFlows::default()),
                seed_sys: Mutex::new(System::new()),
                last_seed: Mutex::new(
                    Instant::now()
                        .checked_sub(Duration::from_secs(60))
                        .unwrap_or_else(Instant::now),
                ),
                seed_requested: AtomicBool::new(false),
                counters: RwLock::new(HashMap::new()),
                queue: DelayQueue::new(),
                stop: AtomicBool::new(false),
                running: AtomicBool::new(false),
                last_error: RwLock::new(None),
                life: Mutex::new(Life::Stopped),
                life_cv: Condvar::new(),
                handles: Mutex::new((0, 0)),
                threads: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Set (or replace) the limit for one exe path. Starts the
    /// engine when this is the first limit. A call with both
    /// sides `None` is a clear. Starting can fail (not
    /// elevated, WinDivert files missing): the error is
    /// returned and kept in `last_error`, and the limit stays
    /// recorded so a later call retries the start.
    pub fn set_limit(
        &self,
        exe: &str,
        down_kbps: Option<u32>,
        up_kbps: Option<u32>,
    ) -> Result<(), String> {
        let exe = norm(exe);
        if down_kbps.is_none() && up_kbps.is_none() {
            self.clear_limit(&exe);
            return Ok(());
        }
        self.inner.limits.write().unwrap().insert(
            exe,
            Limit {
                down_kbps,
                up_kbps,
            },
        );
        self.inner.limits_version.fetch_add(1, Ordering::SeqCst);
        let started = self.ensure_started();
        if started.is_ok() && self.is_running() {
            // A limit that lands on an app with
            // connections already open must bite at
            // once: seed the attribution from the
            // connection tables now, not at the next
            // periodic refresh.
            seed_now(&self.inner);
        }
        started
    }

    /// Try again to start an engine that holds limits but is
    /// not running (the driver was not ready at boot, another
    /// program held it). Does nothing when it already runs or
    /// has nothing to enforce. The owner calls this on a timer:
    /// without it, one failed start left every limit unenforced
    /// until the user happened to edit one.
    pub fn retry_start(&self) {
        if self.is_running() || self.inner.limits.read().unwrap().is_empty() {
            return;
        }
        if self.ensure_started().is_ok() && self.is_running() {
            seed_now(&self.inner);
        }
    }

    /// Remove one exe's limit. Stops the engine when it was
    /// the last one.
    pub fn clear_limit(&self, exe: &str) {
        let exe = norm(exe);
        let removed = self.inner.limits.write().unwrap().remove(&exe).is_some();
        if removed {
            self.inner.limits_version.fetch_add(1, Ordering::SeqCst);
        }
        if self.inner.limits.read().unwrap().is_empty() {
            self.request_stop();
        }
    }

    /// All current limits, sorted by exe path.
    pub fn limits(&self) -> Vec<(String, Limit)> {
        let mut out: Vec<(String, Limit)> = self
            .inner
            .limits
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Per-app counters for every limited exe (zero-filled
    /// when it has shaped nothing yet).
    pub fn snapshot(&self) -> Vec<ExeStat> {
        let counters = self.inner.counters.read().unwrap();
        let limits = self.inner.limits.read().unwrap();
        let mut out: Vec<ExeStat> = counters
            .iter()
            .filter(|(exe, _)| limits.contains_key(*exe))
            .map(|(exe, c)| ExeStat {
                exe: exe.clone(),
                down_bytes: c.down_bytes.load(Ordering::Relaxed),
                up_bytes: c.up_bytes.load(Ordering::Relaxed),
                queued: c.queued_now(),
                dropped: c.dropped.load(Ordering::Relaxed),
            })
            .collect();
        for exe in limits.keys() {
            if !counters.contains_key(exe) {
                out.push(ExeStat {
                    exe: exe.clone(),
                    down_bytes: 0,
                    up_bytes: 0,
                    queued: 0,
                    dropped: 0,
                });
            }
        }
        out.sort_by(|a, b| a.exe.cmp(&b.exe));
        out
    }

    pub fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::SeqCst)
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.last_error.read().unwrap().clone()
    }

    fn ensure_started(&self) -> Result<(), String> {
        let mut life = self.inner.life.lock().unwrap();
        while *life == Life::Stopping {
            life = self.inner.life_cv.wait(life).unwrap();
        }
        if *life == Life::Running {
            return Ok(());
        }
        match start_locked(&self.inner) {
            Ok(()) => {
                *life = Life::Running;
                self.inner.running.store(true, Ordering::SeqCst);
                *self.inner.last_error.write().unwrap() = None;
                Ok(())
            }
            Err(e) => {
                *self.inner.last_error.write().unwrap() = Some(e.clone());
                Err(e)
            }
        }
    }

    fn request_stop(&self) {
        {
            let mut life = self.inner.life.lock().unwrap();
            // Re-check under the lock: a set_limit that landed
            // after clear_limit looked must keep the engine up.
            if *life != Life::Running || !self.inner.limits.read().unwrap().is_empty() {
                return;
            }
            *life = Life::Stopping;
        }
        self.inner.stop.store(true, Ordering::SeqCst);
        let inner = self.inner.clone();
        std::thread::spawn(move || stop_sequence(inner));
    }
}

impl Drop for Engine {
    /// Dropping the engine stops it synchronously: queued
    /// packets are flushed and both handles are closed before
    /// the owner moves on (traffic is back to normal).
    fn drop(&mut self) {
        let run = {
            let mut life = self.inner.life.lock().unwrap();
            while *life == Life::Stopping {
                life = self.inner.life_cv.wait(life).unwrap();
            }
            if *life == Life::Running {
                *life = Life::Stopping;
                true
            } else {
                false
            }
        };
        if run {
            self.inner.stop.store(true, Ordering::SeqCst);
            stop_sequence(self.inner.clone());
        }
    }
}

fn norm(exe: &str) -> String {
    exe.trim().to_lowercase()
}

/// Open both WinDivert handles and spawn the worker threads.
/// Called with the lifecycle lock held, in `Life::Stopped`.
fn start_locked(inner: &Arc<Inner>) -> Result<(), String> {
    let flow = open_handle(
        "tcp or udp",
        ffi::LAYER_FLOW,
        ffi::FLAG_SNIFF | ffi::FLAG_RECV_ONLY,
    )
    .map_err(|e| format!("cannot open WinDivert FLOW handle: {e}"))?;
    let net = match open_handle("not loopback and (tcp or udp)", ffi::LAYER_NETWORK, 0) {
        Ok(h) => h,
        Err(e) => {
            ffi::close(flow);
            return Err(format!("cannot open WinDivert NETWORK handle: {e}"));
        }
    };
    *inner.handles.lock().unwrap() = (flow, net);
    inner.stop.store(false, Ordering::SeqCst);
    let mut threads = inner.threads.lock().unwrap();
    threads.push(std::thread::spawn({
        let inner = inner.clone();
        move || flow_loop(inner, flow)
    }));
    threads.push(std::thread::spawn({
        let inner = inner.clone();
        move || sender_loop(inner, net)
    }));
    threads.push(std::thread::spawn({
        let inner = inner.clone();
        move || capture_loop(inner, net)
    }));
    threads.push(std::thread::spawn({
        let inner = inner.clone();
        move || seed_loop(inner)
    }));
    Ok(())
}

/// Drain briefly, close the handles (which fails the blocked
/// recvs), join the workers, and settle back to Stopped.
fn stop_sequence(inner: Arc<Inner>) {
    let deadline = Instant::now() + Duration::from_millis(500);
    while !inner.queue.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let (flow, net) = {
        let mut h = inner.handles.lock().unwrap();
        let v = *h;
        *h = (0, 0);
        v
    };
    if net != 0 {
        ffi::close(net);
    }
    if flow != 0 {
        ffi::close(flow);
    }
    let threads: Vec<JoinHandle<()>> = inner.threads.lock().unwrap().drain(..).collect();
    for t in threads {
        let _ = t.join();
    }
    inner.flows.write().unwrap().clear();
    inner.seeded.write().unwrap().clear();
    inner.running.store(false, Ordering::SeqCst);
    {
        let mut life = inner.life.lock().unwrap();
        *life = Life::Stopped;
    }
    inner.life_cv.notify_all();
}

fn open_handle(filter: &str, layer: u32, flags: u64) -> Result<isize, String> {
    ffi::open(filter, layer, flags)
}

fn send_raw(handle: isize, data: &[u8], addr: &WinDivertAddress) -> bool {
    let mut sent: u32 = 0;
    let ok = unsafe {
        ffi::send(
            handle,
            data.as_ptr() as *const std::ffi::c_void,
            data.len() as u32,
            &mut sent,
            addr,
        )
    };
    ok && sent as usize == data.len()
}

/// Snapshot of PID -> normalized exe path.
fn pid_path_map(sys: &mut System) -> HashMap<u32, String> {
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes()
        .iter()
        .filter_map(|(pid, p)| p.exe().map(|e| (pid.as_u32(), norm(&e.to_string_lossy()))))
        .collect()
}

/// One connection-table seed: read the tables and
/// rebuild the seeded attribution for the currently
/// limited exes. A failed read keeps the previous
/// seed untouched.
fn seed_now(inner: &Inner) {
    let Some(rows) = conntrack::read_connection_table() else {
        return;
    };
    let limited: std::collections::HashSet<String> =
        inner.limits.read().unwrap().keys().cloned().collect();
    if limited.is_empty() {
        return;
    }
    let paths = {
        let mut sys = inner.seed_sys.lock().unwrap();
        pid_path_map(&mut sys)
    };
    inner
        .seeded
        .write()
        .unwrap()
        .refresh(&rows, |pid| paths.get(&pid).cloned(), &limited);
    *inner.last_seed.lock().unwrap() = Instant::now();
}

/// Background seed refresh: an immediate seed, then
/// about once a second — connections of limited apps
/// get attributed even if their FLOW event was
/// missed, and closed connections / exited PIDs are
/// pruned by the rebuild.
fn seed_loop(inner: Arc<Inner>) {
    seed_now(&inner);
    let mut last = Instant::now();
    while !inner.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        let requested = inner.seed_requested.swap(false, Ordering::AcqRel);
        if requested || last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            seed_now(&inner);
        }
    }
}

/// Whether a live bucket pair still matches the exe's
/// current limit. The capture loop drops buckets that
/// fail this check, so a limit changed mid-transfer
/// is rebuilt (empty) at the new rate on the next
/// packet instead of pacing at the old one.
fn bucket_matches(bucket: &(Option<u32>, Option<u32>), limit: &Limit) -> bool {
    bucket.0 == limit.down_kbps && bucket.1 == limit.up_kbps
}

/// FLOW layer: learn flow -> exe path for limited apps, and
/// forget flows as they close.
fn flow_loop(inner: Arc<Inner>, flow_handle: isize) {
    let mut sys = System::new();
    let mut pid_paths: HashMap<u32, String> = HashMap::new();
    let mut last_refresh = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    loop {
        if inner.stop.load(Ordering::Relaxed) {
            break;
        }
        let mut addr = WinDivertAddress::default();
        let mut len: u32 = 0;
        let ok = unsafe {
            ffi::recv(
                flow_handle,
                std::ptr::null_mut(),
                0,
                &mut len,
                &mut addr,
            )
        };
        if !ok {
            if inner.stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let f = unsafe { addr.data.flow };
        let key = FlowKey {
            proto: f.protocol,
            local: flow_ip(&addr, &f.local_addr),
            local_port: f.local_port,
            remote: flow_ip(&addr, &f.remote_addr),
            remote_port: f.remote_port,
        };
        match addr.event() {
            ffi::EVENT_FLOW_ESTABLISHED => {
                if last_refresh.elapsed() > Duration::from_millis(250)
                    || !pid_paths.contains_key(&f.process_id)
                {
                    pid_paths = pid_path_map(&mut sys);
                    last_refresh = Instant::now();
                }
                if let Some(path) = pid_paths.get(&f.process_id) {
                    if inner.limits.read().unwrap().contains_key(path) {
                        inner.flows.write().unwrap().insert(key, path.clone());
                    }
                }
            }
            ffi::EVENT_FLOW_DELETED => {
                inner.flows.write().unwrap().remove(&key);
            }
            _ => {}
        }
    }
}

/// NETWORK layer: divert, attribute, shape, reinject.
fn capture_loop(inner: Arc<Inner>, net_handle: isize) {
    let mut buckets: HashMap<String, (TokenBucket, TokenBucket, Option<u32>, Option<u32>)> =
        HashMap::new();
    let mut seen_version = 0u64;
    let mut seq: u64 = 0;
    let mut buf = vec![0u8; 65575];
    loop {
        let mut addr = WinDivertAddress::default();
        let mut len: u32 = 0;
        let ok = unsafe {
            ffi::recv(
                net_handle,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                buf.len() as u32,
                &mut len,
                &mut addr,
            )
        };
        if !ok {
            if inner.stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let data = &buf[..len as usize];
        if inner.stop.load(Ordering::Relaxed) {
            // Stopping: hand every packet straight back until
            // the stop sequence closes the handle (which makes
            // recv fail and ends this loop). Leaving earlier
            // would strand packets in WinDivert's queue, and
            // closing the handle drops them.
            let _ = send_raw(net_handle, data, &addr);
            continue;
        }
        let outbound = addr.outbound();
        if addr.loopback() {
            let _ = send_raw(net_handle, data, &addr);
            continue;
        }
        let Some((proto, src, sport, dst, dport)) = parse_packet(data) else {
            let _ = send_raw(net_handle, data, &addr);
            continue;
        };
        let (local, local_port, remote, remote_port) = if outbound {
            (src, sport, dst, dport)
        } else {
            (dst, dport, src, sport)
        };
        let key = FlowKey {
            proto,
            local,
            local_port,
            remote,
            remote_port,
        };
        let exe = inner
            .flows
            .read()
            .unwrap()
            .get(&key)
            .cloned()
            .or_else(|| inner.seeded.read().unwrap().lookup(&key).map(str::to_owned));
        if exe.is_none() {
            // Unknown flow: it may predate the engine
            // or its exe's limit. Ask the seed thread
            // for a connection-table rescan (rate-limited
            // to 4 a second; one scan seeds every limited
            // app at once) and pass the packet through
            // now; the next packets of the flow find the
            // fresh seed.
            let due = inner.last_seed.lock().unwrap().elapsed() > Duration::from_millis(250);
            if due {
                inner.seed_requested.store(true, Ordering::Release);
            }
        }
        let Some(exe) = exe else {
            let _ = send_raw(net_handle, data, &addr);
            continue;
        };
        let limit = inner.limits.read().unwrap().get(&exe).copied();
        let Some(limit) = limit else {
            // Learned earlier; the limit has since gone away.
            let _ = send_raw(net_handle, data, &addr);
            continue;
        };
        // Keep the bucket set in step with the limits map.
        let version = inner.limits_version.load(Ordering::SeqCst);
        if version != seen_version {
            seen_version = version;
            let limits = inner.limits.read().unwrap();
            buckets.retain(|exe, (_, _, d, u)| {
                limits.get(exe).is_some_and(|l| bucket_matches(&(*d, *u), l))
            });
        }
        let bytes = data.len();
        let counters = inner.counters_for(&exe);
        let (down_bucket, up_bucket, _, _) = buckets.entry(exe.clone()).or_insert_with(|| {
            (
                TokenBucket::new(limit.down_kbps.unwrap_or(0) as u64 * 1024),
                TokenBucket::new(limit.up_kbps.unwrap_or(0) as u64 * 1024),
                limit.down_kbps,
                limit.up_kbps,
            )
        });
        let limited_here = if outbound {
            limit.up_kbps.is_some()
        } else {
            limit.down_kbps.is_some()
        };
        if !limited_here {
            let _ = send_raw(net_handle, data, &addr);
            continue;
        }
        let bucket = if outbound { up_bucket } else { down_bucket };
        let Some(release) = bucket.try_schedule(bytes, MAX_WAIT) else {
            // The queue already holds MAX_WAIT of traffic for
            // this app: drop WITHOUT charging the bucket.
            counters.add_dropped(1);
            continue;
        };
        let now = Instant::now();
        if release <= now {
            if send_raw(net_handle, data, &addr) {
                counters.add_sent(outbound, bytes);
            } else {
                counters.add_dropped(1);
            }
        } else {
            seq += 1;
            counters.add_queued(1);
            inner.queue.push(QueuedPacket {
                release,
                seq,
                outbound,
                bytes,
                exe,
                addr,
                data: data.to_vec(),
            });
        }
    }
}

/// Delay-queue drain: reinject packets as their release
/// times arrive. Keeps draining briefly after stop.
fn sender_loop(inner: Arc<Inner>, net_handle: isize) {
    while let Some(qp) = inner.queue.pop_due(&inner.stop) {
        let counters = inner.counters_for(&qp.exe);
        counters.add_queued(-1);
        if send_raw(net_handle, &qp.data, &qp.addr) {
            counters.add_sent(qp.outbound, qp.bytes);
        } else {
            counters.add_dropped(1);
        }
    }
}

/// The address conversion the `windivert` crate applies to
/// FLOW-layer addresses: IPv4 arrives as an IPv4-mapped IPv6
/// address; real IPv6 is folded word by word.
fn flow_ip(addr: &WinDivertAddress, raw: &[u32; 4]) -> IpAddr {
    if addr.ipv6() {
        IpAddr::V6(Ipv6Addr::from(
            raw.iter().rev().fold(0u128, |acc, &x| acc << 32 | x as u128),
        ))
    } else {
        IpAddr::V4(Ipv4Addr::from(raw[0]))
    }
}

/// Extract (protocol, src, src port, dst, dst port) from a raw
/// IP packet. TCP/UDP over IPv4 or plain IPv6 only; anything
/// else returns `None` and is passed through unshaped.
fn parse_packet(data: &[u8]) -> Option<(u8, IpAddr, u16, IpAddr, u16)> {
    if data.is_empty() {
        return None;
    }
    match data[0] >> 4 {
        4 => {
            if data.len() < 20 {
                return None;
            }
            let ihl = ((data[0] & 0x0f) as usize) * 4;
            if ihl < 20 || data.len() < ihl + 4 {
                return None;
            }
            let proto = data[9];
            if proto != 6 && proto != 17 {
                return None;
            }
            let src = IpAddr::V4(Ipv4Addr::new(data[12], data[13], data[14], data[15]));
            let dst = IpAddr::V4(Ipv4Addr::new(data[16], data[17], data[18], data[19]));
            let sport = u16::from_be_bytes([data[ihl], data[ihl + 1]]);
            let dport = u16::from_be_bytes([data[ihl + 2], data[ihl + 3]]);
            Some((proto, src, sport, dst, dport))
        }
        6 => {
            if data.len() < 44 {
                return None;
            }
            let proto = data[6];
            if proto != 6 && proto != 17 {
                return None;
            }
            let src = IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&data[8..24]).ok()?,
            ));
            let dst = IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&data[24..40]).ok()?,
            ));
            let sport = u16::from_be_bytes([data[40], data[41]]);
            let dport = u16::from_be_bytes([data[42], data[43]]);
            Some((proto, src, sport, dst, dport))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_survives_only_an_unchanged_limit() {
        let limit = Limit {
            down_kbps: Some(500),
            up_kbps: Some(100),
        };
        assert!(bucket_matches(&(Some(500), Some(100)), &limit));
        // A limit changed mid-transfer must not keep
        // pacing on the old bucket: either side changing
        // drops it, and the next packet rebuilds it
        // (empty) at the new rate.
        assert!(!bucket_matches(&(Some(200), Some(100)), &limit));
        assert!(!bucket_matches(&(Some(500), Some(50)), &limit));
        assert!(!bucket_matches(&(None, None), &limit));
        let one_sided = Limit {
            down_kbps: None,
            up_kbps: Some(100),
        };
        assert!(bucket_matches(&(None, Some(100)), &one_sided));
    }
}
