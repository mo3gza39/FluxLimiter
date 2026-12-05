# FluxLimiter

[![Rust build](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml/badge.svg)](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml)

FluxLimiter is a network monitor and limiter for Windows, written in Rust. It works like NetLimiter, but it ships as one small exe. You do not need to install a runtime.

The app shows only numbers it measures. If it cannot measure a value yet, it says so. It never fills the gap with a guess.

<table>
  <tr>
    <td><img src="docs/screenshots/dashboard-dark.png" alt="FluxLimiter dashboard, dark theme"></td>
    <td><img src="docs/screenshots/dashboard-light.png" alt="FluxLimiter dashboard, light theme"></td>
  </tr>
  <tr>
    <td align="center"><em>Dark theme</em></td>
    <td align="center"><em>Light theme</em></td>
  </tr>
</table>

*The dashboard shows live speeds, today's and this month's traffic, the top apps, and a row for each active app with its download and upload totals and limits.*

## What it does

- **Live dashboard.** The app shows download and upload speeds, plus daily and monthly use against your quota. It updates every second.
- **Per-app use, measured.** An ETW session reads network events per process and adds the bytes per exe. Each app gets a live rate and a total. Loopback traffic is skipped for IPv4.
- **History that survives restarts.** The app saves each day's per-app use to disk. The Statistics page ranks apps by the bytes it measured that day.
- **Sortable table with real icons.** Click a column header to sort. The app reads each process icon, even for protected system processes.
- **Limits.** You can set download and upload limits in binary KB/s. One rule covers every process of the same exe. The built-in engine (WinDivert) enforces them while FluxLimiter runs as administrator. The status card on the dashboard shows whether enforcement is on. When it is off, limits are saved but not enforced.
- **Firewall blocking.** Block adds Windows Firewall rules in both directions through an elevated `netsh` command. The app then reads the rules back to check them. Block works for normal apps and for the System process.
- **Flow page.** A river view of your traffic. Each app is a lane, and each limit is a gate. A dashed gate means the engine is offline.
- **Profiles.** Each profile keeps its own limits and blocks. Activating one applies its set everywhere.
- **Taskbar dock.** Live speeds sit in the taskbar, next to the tray. Hover to see today's traffic and this month's total. A floating strip replaces the dock when docking is not possible.
- **Light and dark themes.** Pick one in Settings.
- **Ten pages, one sidebar.** Dashboard, Applications, Connections, Flow, Statistics, Monthly Usage, Rules, Firewall, Profiles and Settings, in one sectioned sidebar (Monitor, Status, Control, Profiles, System) with live counts. The User / System and Limited / Blocked / Idle rows open Applications already filtered.
- **Connections.** Every open IPv4 and IPv6 TCP and UDP socket, with its owning app, endpoints, TCP state and PID, straight from the Windows socket tables. Windows does not report bytes per socket, so the page does not show any.
- **Firewall.** Every app blocked through Windows Firewall, the state of its rule, and Unblock.

## Download and run

Get `fluxlimiter.exe` from the latest "FluxLimiter build N" on the [Releases](https://github.com/mo3gza39/FluxLimiter/releases) page. Pick the build whose number is highest. Releases named "engine build" are the engine test bundle, not the app.

Run it as administrator. Per-app use needs it, because the ETW session needs elevation, and so does limit enforcement. Without it, the app runs as normal and marks per-app use as off.

Blocking an app asks for one UAC prompt per change, and only when the rules change.

## How it works

The GUI is one egui app. `src/etw.rs` collects per-app bytes, `src/monitor.rs` reads interface counters, and `src/firewall.rs` applies the rules and reads them back.

Limits run in `flux-engine`, a WinDivert 2.2 engine. The GUI hosts it in the same process when it runs elevated, and it carries the WinDivert files inside itself. A headless service, `fluxlimiter-service.exe`, can host the same engine instead. It speaks protocol v1 on the pipe `\\.\pipe\FluxLimiter.Control` and the engine pipe. See [engine-probe/README_ENGINE.md](engine-probe/README_ENGINE.md) for the engine details.

The engine holds no WinDivert handles while no limit is set. If the process dies, traffic returns to normal.

## Known issues

- Per-app rates come from ETW events, and the interface totals come from the network adapter counters. These are different sources, so the sum of the apps can differ from the adapter total. This is under investigation.
- Enforcement is new and has had little testing on real machines. Check the status card on the dashboard to see if the engine is running.

## Roadmap

- Move the ETW measurement into the service, which runs as SYSTEM. The GUI then needs no elevation for measuring, and counting survives GUI restarts.
- Test and harden enforcement on more machines.

## Build

```bat
cargo build --release
cargo test
```

The build produces `fluxlimiter.exe`. The service builds with `cargo build --release -p flux-service`. CI builds the app on every push to `main` and publishes `fluxlimiter.exe` to a Release.

FluxLimiter began as a C# WinForms app. The Rust version replaced it, and the C# code stays in git history only.

## License

MIT. See [LICENSE](LICENSE).

WinDivert is licensed separately (LGPLv3 / GPLv2). See `assets/windivert-license.txt`. The Inter font is under the SIL Open Font License. See `assets/Inter-LICENSE.txt`.
