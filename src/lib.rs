pub mod app_icons;
pub mod connections;
pub mod firewall;
pub mod pid_paths;
pub mod pressure;
pub mod format;
pub mod guard;
pub mod idle_decor;
pub mod json_store;
pub mod latest;
pub mod monitor;
pub mod protocol;
pub mod rdns;
pub mod rate_limiter;
pub mod rules;
pub mod service;
pub mod shell_actions;
pub mod stats;
pub mod table_cols;

#[cfg(windows)]
pub mod etw;

#[cfg(windows)]
pub mod svc_link;

#[cfg(windows)]
pub mod etw_spike;

#[cfg(windows)]
pub mod win_tables;

// The app only runs on Windows, but its core logic (formats,
// rules, stats, protocol, guards) is plain Rust. Off Windows,
// `cargo test --lib` runs the same core tests without building
// the Windows-only window and service.
#[cfg(all(test, not(windows)))]
extern crate self as fluxlimiter;
#[cfg(all(test, not(windows)))]
#[path = "../tests/core_tests.rs"]
mod core_tests;
