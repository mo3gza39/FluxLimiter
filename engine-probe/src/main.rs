//! engine-probe — proof-of-concept per-application
//! bandwidth limiting with WinDivert 2.2.
//!
//! NOT part of the FluxLimiter app. Run as Administrator:
//!
//!   engine-probe.exe <process name or exe path> <download KB/s> <upload KB/s> [minutes]
//!
//! How it works:
//!  * a FLOW-layer handle learns which flows (protocol,
//!    local/remote address+port) belong to the target
//!    exe — all of the exe's PIDs share ONE limit;
//!  * a NETWORK-layer handle captures non-loopback
//!    TCP/UDP; packets of other apps are reinjected at
//!    once, the target's packets go through two token
//!    buckets (download/upload) and a delay queue;
//!  * fail open: on Ctrl+C, on panic, or when the time
//!    is up, the queue drains and the process exits —
//!    the WinDivert handles close with the process and
//!    traffic flows normally again.

mod shaper;

use std::collections::HashSet;
use std::io::Write;
use std::net::IpAddr;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use shaper::{Counters, DelayQueue, QueuedPacket, TokenBucket, MAX_WAIT};
use sysinfo::{ProcessesToUpdate, System};
use windivert::layer::{FlowLayer, NetworkLayer};
use windivert::packet::WinDivertPacket;
use windivert::WinDivert;
use windivert_sys::{WinDivertEvent, WinDivertFlags};

/// A flow's identity, always written from the local
/// host's point of view (local = our side).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FlowKey {
    proto: u8,
    local: IpAddr,
    local_port: u16,
    remote: IpAddr,
    remote_port: u16,
}

/// What the user named on the command line: a bare
/// process name (`chrome.exe`) or a full exe path.
enum Target {
    Name(String),
    Path(String),
}

impl Target {
    fn parse(raw: &str) -> Self {
        if raw.contains('\\') || raw.contains('/') {
            Self::Path(raw.to_string())
        } else {
            Self::Name(raw.to_string())
        }
    }

    fn matches(&self, sys: &System) -> HashSet<u32> {
        let mut pids = HashSet::new();
        for (pid, proc_) in sys.processes() {
            let hit = match self {
                Self::Name(name) => proc_
                    .name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(name),
                Self::Path(path) => proc_
                    .exe()
                    .map(|e| e.to_string_lossy().eq_ignore_ascii_case(path))
                    .unwrap_or(false),
            };
            if hit {
                pids.insert(pid.as_u32());
            }
        }
        pids
    }

    fn describe(&self) -> String {
        match self {
            Self::Name(n) => n.clone(),
            Self::Path(p) => p.clone(),
        }
    }
}

struct Shared {
    targets: RwLock<HashSet<u32>>,
    flows: RwLock<HashSet<FlowKey>>,
    queue: DelayQueue,
    counters: Counters,
    stop: AtomicBool,
    fatal: AtomicBool,
}

/// The NETWORK handle is used from two threads (capture
/// loop sends passthrough packets, sender thread sends
/// queued ones). WinDivert handles are kernel handles and
/// WinDivertRecv/WinDivertSend on one handle are safe to
/// call concurrently; the Rust wrapper is not Sync only
/// because it stores the raw handle.
struct NetHandle(WinDivert<NetworkLayer>);
unsafe impl Send for NetHandle {}
unsafe impl Sync for NetHandle {}

fn main() {
    // Fail open on panic: unwind (the workspace default —
    // see Cargo.toml) lets this catch run; the process
    // then exits, which closes the WinDivert handles and
    // restores normal traffic.
    let code = match std::panic::catch_unwind(AssertUnwindSafe(real_main)) {
        Ok(code) => code,
        Err(_) => {
            eprintln!("engine-probe: panic caught — exiting; traffic flows normally again");
            1
        }
    };
    std::process::exit(code);
}

fn real_main() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 || args.len() > 5 {
        eprintln!(
            "usage: engine-probe.exe <process name or exe path> <download KB/s> <upload KB/s> [minutes]"
        );
        return 2;
    }
    let target = Target::parse(&args[1]);
    let down_kb: u64 = match args[2].parse() {
        Ok(v) if v >= 1 => v,
        _ => {
            eprintln!("download KB/s must be a number >= 1");
            return 2;
        }
    };
    let up_kb: u64 = match args[3].parse() {
        Ok(v) if v >= 1 => v,
        _ => {
            eprintln!("upload KB/s must be a number >= 1");
            return 2;
        }
    };
    let minutes: u64 = if args.len() == 5 {
        match args[4].parse() {
            Ok(v) if v >= 1 => v,
            _ => {
                eprintln!("minutes must be a number >= 1");
                return 2;
            }
        }
    } else {
        5
    };

    println!(
        "engine-probe: target {} | down {} KB/s | up {} KB/s | {} min",
        target.describe(),
        down_kb,
        up_kb,
        minutes
    );

    // FLOW handle: flow events only (the constructor
    // forces sniff + recv-only).
    let flow = match WinDivert::<FlowLayer>::flow("tcp or udp", 0, WinDivertFlags::new()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!(
                "cannot open WinDivert FLOW handle: {e} (run as Administrator, with WinDivert.dll + WinDivert64.sys next to the exe)"
            );
            return 1;
        }
    };
    // NETWORK handle: the only handle that can hold
    // traffic. Loopback is excluded in the filter AND
    // re-checked per packet below.
    let net = match WinDivert::<NetworkLayer>::network(
        "not loopback and (tcp or udp)",
        0,
        WinDivertFlags::new(),
    ) {
        Ok(h) => Arc::new(NetHandle(h)),
        Err(e) => {
            eprintln!("cannot open WinDivert NETWORK handle: {e}");
            return 1;
        }
    };

    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let initial_pids = target.matches(&sys);
    if initial_pids.is_empty() {
        println!("target not running yet — waiting for it to start");
    } else {
        println!("target PIDs: {initial_pids:?}");
    }

    let shared = Arc::new(Shared {
        targets: RwLock::new(initial_pids),
        flows: RwLock::new(HashSet::new()),
        queue: DelayQueue::new(),
        counters: Counters::default(),
        stop: AtomicBool::new(false),
        fatal: AtomicBool::new(false),
    });

    // Ctrl+C: first press asks for a graceful stop
    // (drain + exit); a second press exits at once.
    {
        let shared = Arc::clone(&shared);
        let pressed = Arc::new(AtomicBool::new(false));
        let _ = ctrlc::set_handler(move || {
            if pressed.swap(true, Ordering::SeqCst) {
                std::process::exit(130);
            }
            println!("Ctrl+C — draining the queue and stopping…");
            shared.stop.store(true, Ordering::Relaxed);
        });
    }

    spawn_flow_thread(flow, Arc::clone(&shared));
    spawn_sender_thread(Arc::clone(&net), Arc::clone(&shared));
    spawn_stats_thread(target, minutes, Arc::clone(&shared));

    // Capture pump (this thread). Buckets live here —
    // scheduling happens at capture time.
    let mut down_bucket = TokenBucket::new(down_kb * 1024);
    let mut up_bucket = TokenBucket::new(up_kb * 1024);
    let mut seq: u64 = 0;
    let mut buffer = vec![0u8; 65575];
    while !shared.stop.load(Ordering::Relaxed) {
        let packet = match net.0.recv(Some(&mut buffer)) {
            Ok(p) => p.into_owned(),
            Err(_) => {
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        handle_packet(&net, &shared, packet, &mut down_bucket, &mut up_bucket, &mut seq);
    }
    // Stop requested: give the sender a moment to drain
    // (the stats thread exits the process regardless).
    let drain_start = Instant::now();
    while !shared.queue.is_empty() && drain_start.elapsed() < MAX_WAIT {
        std::thread::sleep(Duration::from_millis(20));
    }
    0
}

/// Classify one captured packet: passthrough at once,
/// or shape it through the target's buckets.
fn handle_packet(
    net: &NetHandle,
    shared: &Shared,
    packet: WinDivertPacket<'static, NetworkLayer>,
    down_bucket: &mut TokenBucket,
    up_bucket: &mut TokenBucket,
    seq: &mut u64,
) {
    let outbound = packet.address.outbound();
    // The filter already excludes loopback; never shape
    // it even if a packet slips through.
    if packet.address.loopback() {
        let _ = net.0.send(&packet);
        return;
    }
    let Some((proto, src, sport, dst, dport)) = parse_packet(&packet.data) else {
        let _ = net.0.send(&packet);
        return;
    };
    let key = if outbound {
        FlowKey {
            proto,
            local: src,
            local_port: sport,
            remote: dst,
            remote_port: dport,
        }
    } else {
        FlowKey {
            proto,
            local: dst,
            local_port: dport,
            remote: src,
            remote_port: sport,
        }
    };
    if !shared.flows.read().unwrap().contains(&key) {
        let _ = net.0.send(&packet);
        return;
    }
    // Target traffic: shape it.
    let bytes = packet.data.len();
    let bucket = if outbound { up_bucket } else { down_bucket };
    let Some(release) = bucket.try_schedule(bytes, MAX_WAIT) else {
        // The queue already holds MAX_WAIT of traffic; drop without charging the bucket.
        shared.counters.add_dropped(1);
        return;
    };
    let now = Instant::now();
    if release <= now {
        if net.0.send(&packet).is_ok() {
            shared.counters.add_sent(outbound, bytes);
        } else {
            shared.counters.add_dropped(1);
        }
    } else {
        *seq += 1;
        shared.queue.push(QueuedPacket {
            release,
            seq: *seq,
            outbound,
            bytes,
            packet,
        });
    }
}

/// (protocol, src, src port, dst, dst port) from a raw
/// IP packet. IPv6 packets with extension headers are
/// not classified (None → passthrough, unshaped).
fn parse_packet(data: &[u8]) -> Option<(u8, IpAddr, u16, IpAddr, u16)> {
    if data.len() < 20 {
        return None;
    }
    match data[0] >> 4 {
        4 => {
            let ihl = ((data[0] & 0x0f) as usize) * 4;
            if data.len() < ihl + 4 {
                return None;
            }
            let proto = data[9];
            if proto != 6 && proto != 17 {
                return None;
            }
            let src = IpAddr::from([data[12], data[13], data[14], data[15]]);
            let dst = IpAddr::from([data[16], data[17], data[18], data[19]]);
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
            let mut s = [0u8; 16];
            let mut d = [0u8; 16];
            s.copy_from_slice(&data[8..24]);
            d.copy_from_slice(&data[24..40]);
            let sport = u16::from_be_bytes([data[40], data[41]]);
            let dport = u16::from_be_bytes([data[42], data[43]]);
            Some((proto, IpAddr::from(s), sport, IpAddr::from(d), dport))
        }
        _ => None,
    }
}

/// Learn the target's flows from FLOW-layer events.
fn spawn_flow_thread(flow: WinDivert<FlowLayer>, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        loop {
            let event = match flow.recv(None) {
                Ok(p) => p,
                Err(_) => {
                    if shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
            };
            let addr = &event.address;
            let key = FlowKey {
                proto: addr.protocol(),
                local: addr.local_address(),
                local_port: addr.local_port(),
                remote: addr.remote_address(),
                remote_port: addr.remote_port(),
            };
            match addr.event() {
                WinDivertEvent::FlowStablished => {
                    if shared.targets.read().unwrap().contains(&addr.process_id()) {
                        shared.flows.write().unwrap().insert(key);
                    }
                }
                WinDivertEvent::FlowDeleted => {
                    shared.flows.write().unwrap().remove(&key);
                }
                _ => {}
            }
        }
    });
}

/// Reinject queued packets at their release times and
/// count the shaped throughput.
fn spawn_sender_thread(net: Arc<NetHandle>, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let body = AssertUnwindSafe(|| {
            while let Some(qp) = shared.queue.pop_due(&shared.stop) {
                if net.0.send(&qp.packet).is_ok() {
                    shared.counters.add_sent(qp.outbound, qp.bytes);
                } else {
                    shared.counters.add_dropped(1);
                }
            }
        });
        if std::panic::catch_unwind(body).is_err() {
            // A dead sender would blackhole the target's
            // queued traffic: fail the whole probe open.
            eprintln!("engine-probe: sender thread panicked — exiting to restore traffic");
            shared.fatal.store(true, Ordering::Relaxed);
            shared.stop.store(true, Ordering::Relaxed);
        }
    });
}

/// Once a second: refresh the target PID set, print the
/// shaped rates, and own the run's end (time up / stop /
/// fatal → drain briefly → exit the process, which is
/// what closes the WinDivert handles).
fn spawn_stats_thread(target: Target, minutes: u64, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let mut sys = System::new();
        let deadline = Instant::now() + Duration::from_secs(minutes * 60);
        let mut last_down = 0u64;
        let mut last_up = 0u64;
        let mut stop_at: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            sys.refresh_processes(ProcessesToUpdate::All, true);
            *shared.targets.write().unwrap() = target.matches(&sys);

            let down = shared.counters.down_bytes.load(Ordering::Relaxed);
            let up = shared.counters.up_bytes.load(Ordering::Relaxed);
            println!(
                "down {:>8.1} KB/s   up {:>8.1} KB/s   queued {:>4}   dropped {}",
                (down - last_down) as f64 / 1024.0,
                (up - last_up) as f64 / 1024.0,
                shared.queue.len(),
                shared.counters.dropped.load(Ordering::Relaxed)
            );
            let _ = std::io::stdout().flush();
            last_down = down;
            last_up = up;

            if shared.fatal.load(Ordering::Relaxed) {
                std::process::exit(3);
            }
            if !shared.stop.load(Ordering::Relaxed) && Instant::now() >= deadline {
                println!("time up — draining the queue and stopping…");
                shared.stop.store(true, Ordering::Relaxed);
            }
            if shared.stop.load(Ordering::Relaxed) {
                let at = *stop_at.get_or_insert_with(Instant::now);
                if shared.queue.is_empty() || at.elapsed() > Duration::from_millis(2500) {
                    println!("stopped — traffic flows normally again");
                    std::process::exit(0);
                }
            }
        }
    });
}
