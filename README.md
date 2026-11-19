# FluxLimiter

[![Rust build](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml/badge.svg)](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml)

FluxLimiter is a network monitor for Windows, written in Rust. It works like NetLimiter, but it ships as one small exe. You do not need to install a runtime.

The app shows only numbers it measures. If it cannot measure a value yet, it says so. It never fills the gap with a guess.

![FluxLimiter dashboard](docs/screenshots/dashboard.png)

*The dashboard shows live speeds, today's and this month's traffic, and a row for each app with its download and upload totals. Click a column header to sort the rows.*

## What it does

- **Live dashboard.** The app shows download and upload speeds, plus daily and monthly use against your quota. It updates every second.
- **Per-app use, measured.** An ETW session reads network events per process and adds the bytes per exe. Each app gets a live rate and a total. A 10 MiB test download measured 10,504,636 bytes. The extra 0.18% is TLS and HTTP overhead.
- **History that survives restarts.** The app saves each day's per-app use to disk. The Statistics page ranks apps by the bytes it measured that day.
- **Sortable table with real icons.** Click a column header to sort. The app reads each process icon, even for protected system processes.
- **Firewall blocking.** Block adds Windows Firewall rules in both directions through an elevated `netsh` command. The app then reads the rules back to check them. Block works for normal apps and for the System process.
- **Limits, saved but not enforced yet.** You can set download and upload limits in binary KB/s. One rule covers every process of the same exe. The app stores the rules, but it does not enforce them yet.
- **Taskbar dock.** Live speeds sit in the taskbar, next to the tray. Hover to see today's traffic and this month's total. A floating strip replaces the dock when docking is not possible.
- **Six pages.** Dashboard, Applications, Rules, Monthly Usage, Statistics and Settings.

## Download and run

Get `FluxLimiter-rust-windows` from the latest [CI run](https://github.com/mo3gza39/FluxLimiter/actions) and run `fluxlimiter.exe`.

Run it as administrator to see per-app use, because the ETW session needs elevation. Without it, the app runs as normal and marks per-app use as off.

Blocking an app asks for one UAC prompt per change, and only when the rules change.

## How it works

The GUI is one egui app. `src/etw.rs` collects per-app bytes, `src/monitor.rs` reads interface counters, and `src/firewall.rs` applies the rules and reads them back. A headless service binary speaks protocol v1 on the pipe `\\.\pipe\FluxLimiter.Control`. The GUI does not use the service yet.

## Roadmap

- **Step 5.** Move the ETW engine into the service, which runs as SYSTEM. The GUI then needs no elevation, and counting survives GUI restarts.
- **Enforcement.** Make limits real, with a WinDivert packet loop or a WFP callout driver. This step comes last, because measurement had to work first.

## Build

```bat
cargo build --release
cargo test
```

The build produces `fluxlimiter.exe` and `fluxlimiter-service.exe`. CI builds every push to `main`.

FluxLimiter began as a C# WinForms app. The Rust version replaced it, and the C# code stays in git history only.

## License

MIT. See [LICENSE](LICENSE).
