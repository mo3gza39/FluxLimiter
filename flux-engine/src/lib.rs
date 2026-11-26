//! flux-engine — per-application bandwidth limiting built on
//! WinDivert 2.2, shared by `engine-probe` (the standalone test
//! CLI), `fluxlimiter-service` (the long-lived owner) and,
//! since the single-file release, the GUI itself.
//!
//! WinDivert is loaded at runtime (see [`ffi`]), never linked:
//! a host binary starts fine with no WinDivert files present
//! and only needs them when the first limit is set.
//!
//! Model: one shared limit per exe path across all of its PIDs
//! and connections, with separate download and upload token
//! buckets. Rates are KB/s (1 KB = 1024 bytes). The FLOW layer
//! learns which connections belong to which exe, and the OS
//! connection tables seed the same attribution for
//! connections that were already open when a limit landed
//! (see [`conntrack`]); the NETWORK
//! layer diverts only non-loopback TCP/UDP, and packets of
//! limited apps are delayed through the shaper (drop only when
//! the wait would exceed `shaper::MAX_WAIT`).
//!
//! Lifecycle: the engine holds no WinDivert handles while no
//! limit is set. Setting the first limit starts it; clearing
//! the last one stops it and closes the handles, so traffic
//! returns to normal. If this process dies, the handles die
//! with it — fail-open by construction.

pub mod conntrack;
pub mod engine;
pub mod ffi;
pub mod shaper;

pub use engine::{Engine, ExeStat, Limit};
pub use ffi::set_driver_dir;
pub use shaper::MAX_WAIT;
