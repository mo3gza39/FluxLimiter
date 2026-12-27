//! Token-bucket shaping and the delay queue.
//!
//! Two buckets per application (download, upload) with
//! rates in bytes/sec (callers set them in KB/s with
//! 1 KB = 1024 bytes). A packet is sent at once while the
//! bucket has credit, otherwise it waits in the delay
//! queue until its release time; if the wait would exceed
//! `MAX_WAIT` the packet is dropped instead — the queue
//! never holds more than ~250 ms of traffic.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::ffi::WinDivertAddress;

/// Longest a packet may wait in the queue before new
/// arrivals are dropped instead of queued.
pub const MAX_WAIT: Duration = Duration::from_millis(250);

/// The largest packet WinDivert hands over.
const MAX_PACKET: f64 = 65_575.0;

/// A token bucket with a one-second burst capacity.
/// `vnow` is a virtual clock: it tracks real time, but
/// runs ahead of it while borrowed credit is being
/// repaid, which is what paces the packets behind a
/// big one without a separate timer.
///
/// A bucket starts EMPTY (no credit): a limit that
/// lands on an app already transferring must bite at
/// once, not after a free second of burst.
pub struct TokenBucket {
    rate: f64, // bytes per second
    capacity: f64,
    tokens: f64,
    vnow: Instant,
}

impl TokenBucket {
    pub fn new(rate_bytes_per_sec: u64) -> Self {
        let rate = rate_bytes_per_sec.max(1) as f64;
        Self {
            rate,
            capacity: rate,
            tokens: 0.0,
            vnow: Instant::now(),
        }
    }

    /// Charge a packet of `len` bytes and return the
    /// instant it may be reinjected (now = send at once).
    #[allow(dead_code)]
    pub fn schedule(&mut self, len: usize) -> Instant {
        let now = Instant::now();
        if now > self.vnow {
            let dt = now.duration_since(self.vnow).as_secs_f64();
            self.tokens = (self.tokens + dt * self.rate).min(self.capacity);
            self.vnow = now;
        }
        let len = len as f64;
        if self.tokens >= len {
            self.tokens -= len;
            return self.vnow;
        }
        let deficit = len - self.tokens;
        self.tokens = 0.0;
        self.vnow += Duration::from_secs_f64(deficit / self.rate);
        self.vnow
    }

    /// Like `schedule`, but a packet that would have to wait
    /// longer than `max_wait` is NOT charged: `None` is returned
    /// and the bucket is left untouched. Charging dropped packets
    /// would push the virtual clock further ahead with every drop
    /// and starve the flow for seconds.
    pub fn try_schedule(&mut self, len: usize, max_wait: Duration) -> Option<Instant> {
        let now = Instant::now();
        let mut vnow = self.vnow;
        let mut tokens = self.tokens;
        if now > vnow {
            tokens = (tokens + now.duration_since(vnow).as_secs_f64() * self.rate).min(self.capacity);
            vnow = now;
        }
        let len_f = len as f64;
        let release = if tokens >= len_f {
            tokens -= len_f;
            vnow
        } else {
            let deficit = len_f - tokens;
            tokens = 0.0;
            vnow + Duration::from_secs_f64(deficit / self.rate)
        };
        // A packet may always wait for its own transmission time,
        // otherwise at rates below ~1.2 KB/s a
        // full-size packet needs more than `max_wait` even from a
        // full bucket and every one of them would be dropped:
        // the app would get no traffic at all instead of slow
        // traffic. Uploads reach us before the network card
        // splits them, as packets of up to 64 KB, so the same
        // happened to them at a few hundred KB/s. Those wait at
        // most a second: longer looks like a dead link to TCP,
        // while a drop makes it send smaller packets.
        let own = |max: f64| len_f.min(max) / self.rate;
        let own_time = Duration::from_secs_f64(own(1500.0).max(own(MAX_PACKET).min(1.0)));
        if release > now && release - now > max_wait.max(own_time) {
            return None;
        }
        self.tokens = tokens;
        self.vnow = release;
        Some(release)
    }
}

/// One captured packet waiting for its release time.
/// Carries the raw packet bytes plus the WinDivert address
/// they must be reinjected with, and the exe path the
/// packet was attributed to (for per-app counters).
pub struct QueuedPacket {
    pub release: Instant,
    pub seq: u64,
    pub outbound: bool,
    pub bytes: usize,
    pub exe: std::sync::Arc<str>,
    pub addr: WinDivertAddress,
    pub data: Vec<u8>,
}

impl PartialEq for QueuedPacket {
    fn eq(&self, other: &Self) -> bool {
        (self.release, self.seq) == (other.release, other.seq)
    }
}
impl Eq for QueuedPacket {}
impl PartialOrd for QueuedPacket {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QueuedPacket {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.release, self.seq).cmp(&(other.release, other.seq))
    }
}

/// Release-time-ordered queue shared between the capture
/// loop (producer) and the sender thread (consumer).
pub struct DelayQueue {
    heap: Mutex<BinaryHeap<Reverse<QueuedPacket>>>,
    cond: Condvar,
}

impl Default for DelayQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl DelayQueue {
    pub fn new() -> Self {
        Self {
            heap: Mutex::new(BinaryHeap::new()),
            cond: Condvar::new(),
        }
    }

    pub fn push(&self, packet: QueuedPacket) {
        self.heap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Reverse(packet));
        self.cond.notify_all();
    }

    pub fn len(&self) -> usize {
        self.heap.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Take the next packet whose release time has come.
    /// Returns `None` once `stop` is set AND the queue has
    /// drained — the sender keeps sending queued packets
    /// after stop is requested (bounded by MAX_WAIT).
    pub fn pop_due(&self, stop: &AtomicBool) -> Option<QueuedPacket> {
        let mut heap = self.heap.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match heap.peek() {
                Some(Reverse(top)) => {
                    let now = Instant::now();
                    if top.release <= now {
                        return heap.pop().map(|Reverse(q)| q);
                    }
                    let wait = (top.release - now).min(Duration::from_millis(25));
                    let (h, _) = self
                        .cond
                        .wait_timeout(heap, wait)
                        .unwrap_or_else(|e| e.into_inner());
                    heap = h;
                }
                None => {
                    if stop.load(Ordering::Relaxed) {
                        return None;
                    }
                    let (h, _) = self
                        .cond
                        .wait_timeout(heap, Duration::from_millis(25))
                        .unwrap_or_else(|e| e.into_inner());
                    heap = h;
                }
            }
        }
    }
}

/// Per-application counters. Byte counts cover that app's
/// shaped traffic only, measured at reinjection time.
#[derive(Default)]
pub struct Counters {
    pub down_bytes: AtomicU64,
    pub up_bytes: AtomicU64,
    pub dropped: AtomicU64,
    /// Packets currently waiting in the delay queue.
    pub queued: AtomicI64,
}

impl Counters {
    pub fn add_sent(&self, outbound: bool, bytes: usize) {
        let counter = if outbound {
            &self.up_bytes
        } else {
            &self.down_bytes
        };
        counter.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn add_dropped(&self, n: u64) {
        self.dropped.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_queued(&self, delta: i64) {
        self.queued.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn queued_now(&self) -> u64 {
        self.queued.load(Ordering::Relaxed).max(0) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_bucket_starts_empty() {
        // 1 MB/s bucket (capacity = one second of rate).
        let mut b = TokenBucket::new(1024 * 1024);
        // A full second of traffic at once gets no free
        // pass: with zero credit it would wait ~1 s,
        // far past MAX_WAIT, so it is refused outright
        // (and, per try_schedule, not charged).
        assert!(b.try_schedule(1024 * 1024, MAX_WAIT).is_none());
        // A 100 KB packet waits only its own
        // transmission time (~100 ms at this rate).
        let release = b.try_schedule(100 * 1024, MAX_WAIT).expect("small packet schedules");
        let wait = release.duration_since(Instant::now());
        assert!(wait > Duration::from_millis(50) && wait <= MAX_WAIT);
    }

    #[test]
    fn a_full_size_packet_is_paced_not_blackholed_at_the_minimum_rate() {
        // 1 KB/s: a 1500-byte packet needs ~1.5 s from an empty
        // bucket, far past MAX_WAIT, but it must still schedule.
        let mut b = TokenBucket::new(1024);
        let release = b.try_schedule(1500, MAX_WAIT).expect("must not be refused");
        let wait = release.duration_since(Instant::now());
        assert!(wait > Duration::from_millis(1000) && wait < Duration::from_millis(1600));
        // The next packet queues behind it and is refused (not
        // charged), keeping the queue bounded.
        assert!(b.try_schedule(1500, MAX_WAIT).is_none());
    }

    #[test]
    fn an_unsplit_upload_packet_is_paced_not_dropped() {
        // 128 KB/s: a 64 KB packet needs half a second.
        let mut b = TokenBucket::new(128 * 1024);
        let release = b.try_schedule(64 * 1024, MAX_WAIT).expect("must not be refused");
        assert!(release.duration_since(Instant::now()) > Duration::from_millis(400));
        // The queue stays bounded.
        assert!(b.try_schedule(64 * 1024, MAX_WAIT).is_none());
        // At 8 KB/s it would take 8 s: refused, so TCP shrinks.
        assert!(TokenBucket::new(8 * 1024).try_schedule(64 * 1024, MAX_WAIT).is_none());
    }

    #[test]
    fn packets_queue_behind_each_other_and_credit_refills() {
        let mut b = TokenBucket::new(1024 * 1024);
        let first = b.try_schedule(200 * 1024, MAX_WAIT).expect("first schedules");
        // A second 200 KB right behind it would release
        // ~400 ms out — past MAX_WAIT — so it is refused
        // and NOT charged (the bucket is unchanged).
        assert!(b.try_schedule(200 * 1024, MAX_WAIT).is_none());
        let _ = first;
        // After real time passes, credit refills at the
        // rate and the same packet schedules again.
        std::thread::sleep(Duration::from_millis(300));
        let release = b
            .try_schedule(200 * 1024, MAX_WAIT)
            .expect("refilled bucket schedules");
        assert!(release.duration_since(Instant::now()) <= MAX_WAIT);
    }
}
