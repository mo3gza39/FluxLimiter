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
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sysinfo::{ProcessesToUpdate, System};

use crate::conntrack::{self, FlowKey, SeededFlows};
use crate::ffi::{self, WinDivertAddress};

use crate::shaper::{Counters, DelayQueue, QueuedPacket, TokenBucket, MAX_WAIT};

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

fn mutex_lock<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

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
    /// exe path (lowercase, interned) -> its limit. The engine runs
    /// iff this is non-empty and the handles opened.
    limits: RwLock<HashMap<Arc<str>, Limit>>,
    limits_version: AtomicU64,
    flows: RwLock<HashMap<FlowKey, Arc<str>>>,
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
    counters: RwLock<HashMap<Arc<str>, Arc<Counters>>>,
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
    fn counters_for(&self, exe: &Arc<str>) -> Arc<Counters> {
        if let Some(c) = read_lock(&self.counters).get(exe) {
            return Arc::clone(c);
        }
        write_lock(&self.counters)
            .entry(Arc::clone(exe))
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
        write_lock(&self.inner.limits).insert(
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
        if self.is_running() || read_lock(&self.inner.limits).is_empty() {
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
        let removed = write_lock(&self.inner.limits).remove(&exe).is_some();
        if removed {
            self.inner.limits_version.fetch_add(1, Ordering::SeqCst);
        }
        if read_lock(&self.inner.limits).is_empty() {
            self.request_stop();
        }
    }

    /// Stop the engine synchronously: flush queued packets, close
    /// WinDivert handles, and join worker threads. Safe to call
    /// even when already stopped (used during service shutdown).
    pub fn stop(&self) {
        let run = {
            let mut life = mutex_lock(&self.inner.life);
            while *life == Life::Stopping {
                life = self
                    .inner
                    .life_cv
                    .wait(life)
                    .unwrap_or_else(|e| e.into_inner());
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

    /// All current limits, sorted by exe path.
    pub fn limits(&self) -> Vec<(String, Limit)> {
        let mut out: Vec<(String, Limit)> = read_lock(&self.inner.limits)
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Per-app counters for every limited exe (zero-filled
    /// when it has shaped nothing yet).
    pub fn snapshot(&self) -> Vec<ExeStat> {
        let counters = read_lock(&self.inner.counters);
        let limits = read_lock(&self.inner.limits);
        let mut out: Vec<ExeStat> = counters
            .iter()
            .filter(|(exe, _)| limits.contains_key(*exe))
            .map(|(exe, c)| ExeStat {
                exe: exe.to_string(),
                down_bytes: c.down_bytes.load(Ordering::Relaxed),
                up_bytes: c.up_bytes.load(Ordering::Relaxed),
                queued: c.queued_now(),
                dropped: c.dropped.load(Ordering::Relaxed),
            })
            .collect();
        for exe in limits.keys() {
            if !counters.contains_key(exe) {
                out.push(ExeStat {
                    exe: exe.to_string(),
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
        read_lock(&self.inner.last_error).clone()
    }

    fn ensure_started(&self) -> Result<(), String> {
        let mut life = mutex_lock(&self.inner.life);
        while *life == Life::Stopping {
            life = self
                .inner
                .life_cv
                .wait(life)
                .unwrap_or_else(|e| e.into_inner());
        }
        if *life == Life::Running {
            return Ok(());
        }
        match start_locked(&self.inner) {
            Ok(()) => {
                *life = Life::Running;
                self.inner.running.store(true, Ordering::SeqCst);
                *write_lock(&self.inner.last_error) = None;
                Ok(())
            }
            Err(e) => {
                *write_lock(&self.inner.last_error) = Some(e.clone());
                Err(e)
            }
        }
    }

    fn request_stop(&self) {
        {
            let mut life = mutex_lock(&self.inner.life);
            // Re-check under the lock: a set_limit that landed
            // after clear_limit looked must keep the engine up.
            if *life != Life::Running || !read_lock(&self.inner.limits).is_empty() {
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
        self.stop();
    }
}

fn norm(exe: &str) -> Arc<str> {
    Arc::from(exe.trim().to_lowercase())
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
    *mutex_lock(&inner.handles) = (flow, net);
    inner.stop.store(false, Ordering::SeqCst);
    let mut threads = mutex_lock(&inner.threads);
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
        let mut h = mutex_lock(&inner.handles);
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
    let threads: Vec<JoinHandle<()>> = mutex_lock(&inner.threads).drain(..).collect();
    for t in threads {
        let _ = t.join();
    }
    write_lock(&inner.flows).clear();
    write_lock(&inner.seeded).clear();
    inner.running.store(false, Ordering::SeqCst);
    {
        let mut life = mutex_lock(&inner.life);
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

/// Snapshot of PID -> normalized exe path (used by the periodic
/// connection-table seeder).
fn pid_path_map(sys: &mut System) -> HashMap<u32, Arc<str>> {
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes()
        .iter()
        .filter_map(|(pid, p)| p.exe().map(|e| (pid.as_u32(), norm(&e.to_string_lossy()))))
        .collect()
}

/// Resolve a single PID's normalized executable path directly
/// via Win32 without enumerating all processes.
#[cfg(windows)]
fn single_pid_path(pid: u32) -> Option<Arc<str>> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid <= 4 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            Some(norm(&String::from_utf16_lossy(&buf[..len as usize])))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn single_pid_path(_pid: u32) -> Option<Arc<str>> {
    None
}

/// One connection-table seed: read the tables and
/// rebuild the seeded attribution for the currently
/// limited exes. A failed read keeps the previous
/// seed untouched.
fn seed_now(inner: &Inner) {
    let Some(rows) = conntrack::read_connection_table() else {
        return;
    };
    let limited: std::collections::HashSet<Arc<str>> =
        read_lock(&inner.limits).keys().cloned().collect();
    if limited.is_empty() {
        return;
    }
    let paths = {
        let mut sys = mutex_lock(&inner.seed_sys);
        pid_path_map(&mut sys)
    };
    write_lock(&inner.seeded).refresh(&rows, |pid| paths.get(&pid).cloned(), &limited);
    *mutex_lock(&inner.last_seed) = Instant::now();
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
/// forget flows as they close. Uses direct single-PID Win32
/// lookups with a short TTL cache instead of walking every
/// process on the machine.
fn flow_loop(inner: Arc<Inner>, flow_handle: isize) {
    const PID_CACHE_TTL: Duration = Duration::from_secs(2);
    let mut pid_cache: HashMap<u32, (Option<Arc<str>>, Instant)> = HashMap::new();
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
                let now = Instant::now();
                let path = match pid_cache.get(&f.process_id) {
                    Some((cached, at)) if now.duration_since(*at) < PID_CACHE_TTL => cached.clone(),
                    _ => {
                        if pid_cache.len() > 512 {
                            pid_cache.retain(|_, (_, at)| now.duration_since(*at) < PID_CACHE_TTL);
                        }
                        let resolved = single_pid_path(f.process_id);
                        pid_cache.insert(f.process_id, (resolved.clone(), now));
                        resolved
                    }
                };
                if let Some(path) = path {
                    let interned = read_lock(&inner.limits)
                        .get_key_value(&path)
                        .map(|(k, _)| Arc::clone(k));
                    if let Some(interned) = interned {
                        write_lock(&inner.flows).insert(key, interned);
                    }
                }
            }
            ffi::EVENT_FLOW_DELETED => {
                write_lock(&inner.flows).remove(&key);
            }
            _ => {}
        }
    }
}

struct BucketPair {
    down: TokenBucket,
    up: TokenBucket,
    limit: Limit,
}

/// NETWORK layer: divert, attribute, shape, reinject.
fn capture_loop(inner: Arc<Inner>, net_handle: isize) {
    let mut buckets: HashMap<Arc<str>, BucketPair> = HashMap::new();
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
        let exe = read_lock(&inner.flows)
            .get(&key)
            .cloned()
            .or_else(|| read_lock(&inner.seeded).lookup(&key).cloned());
        if exe.is_none() {
            // Unknown flow: it may predate the engine
            // or its exe's limit. Ask the seed thread
            // for a connection-table rescan (rate-limited
            // to 4 a second; one scan seeds every limited
            // app at once) and pass the packet through
            // now; the next packets of the flow find the
            // fresh seed.
            let due = mutex_lock(&inner.last_seed).elapsed() > Duration::from_millis(250);
            if due {
                inner.seed_requested.store(true, Ordering::Release);
            }
        }
        let Some(exe) = exe else {
            let _ = send_raw(net_handle, data, &addr);
            continue;
        };
        let limit = read_lock(&inner.limits).get(&exe).copied();
        let Some(limit) = limit else {
            // Learned earlier; the limit has since gone away.
            let _ = send_raw(net_handle, data, &addr);
            continue;
        };
        // Keep the bucket set in step with the limits map.
        let version = inner.limits_version.load(Ordering::SeqCst);
        if version != seen_version {
            seen_version = version;
            let limits = read_lock(&inner.limits);
            buckets.retain(|exe, pair| {
                limits
                    .get(exe)
                    .is_some_and(|l| bucket_matches(&(pair.limit.down_kbps, pair.limit.up_kbps), l))
            });
        }
        let bytes = data.len();
        let counters = inner.counters_for(&exe);
        let pair = buckets.entry(Arc::clone(&exe)).or_insert_with(|| BucketPair {
            down: TokenBucket::new(limit.down_kbps.unwrap_or(0) as u64 * 1024),
            up: TokenBucket::new(limit.up_kbps.unwrap_or(0) as u64 * 1024),
            limit,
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
        let bucket = if outbound { &mut pair.up } else { &mut pair.down };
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
/// IP packet. Handles TCP/UDP over IPv4 and IPv6 (including
/// standard IPv6 extension headers); anything else returns
/// `None` and is passed through unshaped.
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
            if data.len() < 40 {
                return None;
            }
            let src = IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&data[8..24]).ok()?,
            ));
            let dst = IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&data[24..40]).ok()?,
            ));
            let mut next_hdr = data[6];
            let mut off = 40usize;
            for _ in 0..8 {
                match next_hdr {
                    6 | 17 => {
                        if data.len() < off + 4 {
                            return None;
                        }
                        let sport = u16::from_be_bytes([data[off], data[off + 1]]);
                        let dport = u16::from_be_bytes([data[off + 2], data[off + 3]]);
                        return Some((next_hdr, src, sport, dst, dport));
                    }
                    // Hop-by-Hop (0), Routing (43), Destination Options (60)
                    0 | 43 | 60 => {
                        if data.len() < off + 2 {
                            return None;
                        }
                        let hdr_len = (data[off + 1] as usize + 1) * 8;
                        if data.len() < off + hdr_len {
                            return None;
                        }
                        next_hdr = data[off];
                        off += hdr_len;
                    }
                    // Fragment (44): fixed 8-byte header; only offset 0 carries ports.
                    44 => {
                        if data.len() < off + 8 {
                            return None;
                        }
                        let frag_off = u16::from_be_bytes([data[off + 2], data[off + 3]]) & 0xFFF8;
                        if frag_off != 0 {
                            return None;
                        }
                        next_hdr = data[off];
                        off += 8;
                    }
                    _ => return None,
                }
            }
            None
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

    #[test]
    fn parse_ipv6_with_extension_headers() {
        // Base 40-byte IPv6 header: next_hdr = 0 (Hop-by-Hop)
        let mut pkt = vec![0u8; 40];
        pkt[0] = 0x60;
        pkt[6] = 0; // Hop-by-Hop
        pkt[23] = 1; // src ::1
        pkt[39] = 2; // dst ::2
        // Hop-by-Hop extension header (8 bytes): next_hdr = 60 (Dest Opts), len = 0 ((0+1)*8 = 8)
        pkt.extend_from_slice(&[60, 0, 0, 0, 0, 0, 0, 0]);
        // Destination Options (8 bytes): next_hdr = 6 (TCP), len = 0
        pkt.extend_from_slice(&[6, 0, 0, 0, 0, 0, 0, 0]);
        // TCP ports: sport = 54321, dport = 443
        pkt.extend_from_slice(&54321u16.to_be_bytes());
        pkt.extend_from_slice(&443u16.to_be_bytes());

        let parsed = parse_packet(&pkt).expect("IPv6 with extension headers must parse");
        assert_eq!(parsed.0, 6);
        assert_eq!(parsed.2, 54321);
        assert_eq!(parsed.4, 443);

        // Non-initial IPv6 fragment (offset != 0) carries no L4 ports and returns None.
        let mut frag = vec![0u8; 40];
        frag[0] = 0x60;
        frag[6] = 44; // Fragment
        frag.extend_from_slice(&[17, 0, 0x00, 0x08, 0, 0, 0, 1]); // offset = 1 (8 bytes)
        frag.extend_from_slice(&[0, 80, 0, 53]);
        assert!(parse_packet(&frag).is_none());
    }
}
