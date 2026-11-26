//! engine-probe — standalone test front-end for the
//! `flux-engine` limiting engine.
//!
//! Usage (as Administrator):
//!   engine-probe.exe <process name or exe path> <download KB/s> <upload KB/s> [minutes]
//!
//! Example:
//!   engine-probe.exe chrome.exe 500 100 10
//!
//! All of the process's PIDs share ONE limit per direction
//! (the engine keys limits by exe path, so every PID running
//! the same exe draws from the same two buckets). The engine
//! starts when the target is first seen and stops when the
//! probe clears its limits on exit. Fail-open: on Ctrl+C,
//! panic, or when [minutes] (default 5) elapse, the limits
//! are cleared and the process exits, which closes the
//! WinDivert handles and returns traffic to normal.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flux_engine::Engine;
use sysinfo::{ProcessesToUpdate, System};

enum Target {
    Name(String),
    Path(String),
}

fn main() {
    let code = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(real_main)) {
        Ok(code) => code,
        Err(_) => {
            eprintln!(
                "engine-probe: internal panic — exiting; the engine stops with the process, traffic is back to normal"
            );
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
    let target_arg = args[1].clone();
    let target = if target_arg.contains('\\') || target_arg.contains('/') {
        Target::Path(target_arg.to_lowercase())
    } else {
        Target::Name(target_arg.clone())
    };
    let down_kbps: u32 = match args[2].parse() {
        Ok(v) if v > 0 => v,
        _ => {
            eprintln!("download limit must be a positive number of KB/s");
            return 2;
        }
    };
    let up_kbps: u32 = match args[3].parse() {
        Ok(v) if v > 0 => v,
        _ => {
            eprintln!("upload limit must be a positive number of KB/s");
            return 2;
        }
    };
    let minutes: u64 = if args.len() == 5 {
        match args[4].parse() {
            Ok(v) if v > 0 => v,
            _ => {
                eprintln!("minutes must be a positive number");
                return 2;
            }
        }
    } else {
        5
    };

    println!(
        "engine-probe: target {} | down {} KB/s | up {} KB/s | {} min",
        target_arg, down_kbps, up_kbps, minutes
    );
    println!("stop with Ctrl+C (limits clear, traffic returns to normal)");

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        if ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).is_err() {
            eprintln!("engine-probe: could not install the Ctrl+C handler; use the time limit");
        }
    }

    let engine = Engine::new();
    let deadline = Instant::now() + Duration::from_secs(minutes.saturating_mul(60).min(86_400 * 365));
    let mut sys = System::new();
    let mut applied: BTreeSet<String> = BTreeSet::new();
    let mut announced = false;
    let (mut prev_down, mut prev_up) = (0u64, 0u64);
    let mut exit_code = 0;

    loop {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            break;
        }
        sys.refresh_processes(ProcessesToUpdate::All, true);
        let paths = resolve(&target, &sys);
        // Apply limits to newly seen exe paths; clear paths
        // whose processes have all exited.
        for path in &paths {
            if !applied.contains(path) {
                if let Err(e) = engine.set_limit(path, Some(down_kbps), Some(up_kbps)) {
                    eprintln!("engine-probe: {e}");
                    exit_code = 1;
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                applied.insert(path.clone());
            }
        }
        if exit_code != 0 {
            break;
        }
        for path in applied.clone() {
            if !paths.contains(&path) {
                engine.clear_limit(&path);
                applied.remove(&path);
            }
        }
        if !announced {
            if applied.is_empty() {
                println!("target not running yet — waiting for it to start");
            } else {
                println!("target exe paths: {}", join_paths(&applied));
            }
            announced = true;
        }
        // Once-a-second stats over the target's exe paths.
        let (mut down, mut up, mut queued, mut dropped) = (0u64, 0u64, 0u64, 0u64);
        for stat in engine.snapshot() {
            if applied.contains(&stat.exe) {
                down += stat.down_bytes;
                up += stat.up_bytes;
                queued += stat.queued;
                dropped += stat.dropped;
            }
        }
        println!(
            "down {:>8.1} KB/s   up {:>8.1} KB/s   queued {:>4}   dropped {}",
            down.saturating_sub(prev_down) as f64 / 1024.0,
            up.saturating_sub(prev_up) as f64 / 1024.0,
            queued,
            dropped
        );
        prev_down = down;
        prev_up = up;
        // Sleep in slices so Ctrl+C and the deadline stay
        // responsive.
        let tick = Instant::now() + Duration::from_secs(1);
        while Instant::now() < tick && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    for path in &applied {
        engine.clear_limit(path);
    }
    // Dropping the engine runs its stop sequence to the end
    // (queue drained, handles closed) before the process goes.
    drop(engine);
    if exit_code == 0 {
        println!("engine-probe: done — limits cleared, traffic back to normal");
    }
    exit_code
}

/// The exe paths (lowercase) the target currently runs as.
/// A name target matches every process with that name; a path
/// target is that one path, if a process runs from it.
fn resolve(target: &Target, sys: &System) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    match target {
        Target::Path(path) => {
            let running = sys.processes().values().any(|p| {
                p.exe()
                    .is_some_and(|e| e.to_string_lossy().to_lowercase() == *path)
            });
            if running {
                out.insert(path.clone());
            }
        }
        Target::Name(name) => {
            for p in sys.processes().values() {
                if p.name().to_string_lossy().eq_ignore_ascii_case(name) {
                    if let Some(exe) = p.exe() {
                        out.insert(exe.to_string_lossy().to_lowercase());
                    }
                }
            }
        }
    }
    out
}

fn join_paths(paths: &BTreeSet<String>) -> String {
    paths
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ")
}
