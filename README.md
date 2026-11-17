# FluxLimiter

[![Rust build](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml/badge.svg)](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml)

A NetLimiter-style network monitor and limiter for Windows, written
entirely in **Rust** — a single small `.exe`, no runtime to install.
Dark egui interface, speeds in binary KB/s, and a hard rule the whole
project is built around: **no invented numbers** — every figure on
screen is measured, and anything that cannot be measured yet is
labelled as such instead of being faked.

![FluxLimiter dashboard](docs/screenshots/dashboard.png)

*The dashboard. Current builds add per-app DOWN/UP usage columns,
click-to-sort headers and per-app totals to this table (see below).*

## Features

- **Live dashboard** — global download/upload speeds with sparklines,
  daily and monthly usage against a quota, all on a 1-second tick.
- **Per-app usage, measured for real** — an ETW collector
  (`Microsoft-Windows-Kernel-Network`) sums the `size` property of the
  TCP/UDP data events per process and aggregates them per executable:
  live rate **and** cumulative total for every app, in DOWN/UP columns
  on the Dashboard and Applications pages. The method was validated
  against a known-size download before it ever reached the UI: a
  10 MiB test file measured **10,504,636 bytes (+0.18 %, the TLS/HTTP
  overhead)** — reproducibly, to the byte, across repeated runs.
- **Session-persistent app list** — an app that used the network stays
  in the table after it exits, totals kept; only its connection count
  and rates fall back to zero.
- **Per-app history that survives restarts** — every second's measured
  per-app deltas are folded into the daily store, so each app's usage
  for the day persists across restarts, and **Top Applications** on
  the Statistics page ranks by the day's real measured bytes —
  including apps that already exited.
- **Sortable table** — click the APPLICATION / CONNECTIONS / DOWN / UP
  headers to sort high-to-low or low-to-high.
- **Real app icons**, including protected system processes: when a
  process query cannot read a path, the canonical System32 / SysWOW64
  location is used — but only when the file verifiably exists there.
- **Firewall blocking that actually works** — Block applies Windows
  Firewall rules (both directions) through elevated `netsh`, then
  *reads the rules back* to verify them. It works for ordinary apps,
  for protected system processes, and even for the **System** process
  itself, whose firewall program name is the literal string `System`
  (as documented by Microsoft).
- **Per-app limits** — download/upload limits in binary KB/s, one
  shared rule per executable path across all its processes, set from
  the table dropdowns, a quick-limit popup, or the right-click menu.
  Limits are currently **saved, not yet enforced** — the enforcement
  engine is the open milestone below, and the app says so in its UI
  rather than pretending.
- **Taskbar speed dock** — the live speeds sit *inside* the taskbar
  next to the tray (Windows 11 and classic taskbars), TrafficMonitor
  style: no visible window frame, a hover balloon with today's
  traffic (total + upload/download split) and this month's total, and
  a right-click menu. A floating strip is the fallback where docking
  is unavailable.
- **Pages** — Dashboard, Applications, Rules, Monthly Usage,
  Statistics, Settings. Animated sidebar, real Explorer context-menu
  verbs (Open file location, Properties, Copy path).
- **Service binary** — a headless companion speaking the project's
  pipe protocol v1 (`\\.\pipe\FluxLimiter.Control`): ping, status,
  snapshot, rules CRUD, with a locked-down pipe ACL. Wiring the GUI
  to it is on the roadmap.

## Download & run

Grab `FluxLimiter-rust-windows` from the latest
[CI run](https://github.com/mo3gza39/FluxLimiter/actions) (or build it
yourself, below) and run `fluxlimiter.exe`.

- Per-app usage needs the ETW session, which needs elevation for now:
  **Run as administrator** to see the DOWN/UP columns fill in. Without
  it the app runs normally and simply marks per-app usage as off. (The
  service, running as SYSTEM, takes this over on the roadmap.)
- Blocking an app asks for one UAC confirmation per actual change —
  and only then; the app checks the existing rules first.

## How it works

| Area | Module | Notes |
|---|---|---|
| GUI | `src/main.rs` | eframe/egui, one shared apps table for Dashboard + Applications |
| Per-app bytes | `src/etw.rs` | Real-time ETW session; data events only (TCP 10/11, 26/27; UDP 42/43, 58/59); `PID` + `size` read via TDH; attribution uses the payload PID, not the header |
| Monitor | `src/monitor.rs` | Interface counters for global speeds; folds ETW totals per exe path; keeps the session app list |
| Connections | `src/win_tables.rs` | IP Helper extended TCP/UDP tables; canonical-path resolution for protected processes |
| Firewall | `src/firewall.rs` | Elevated `netsh` under `cmd`, output captured, rules verified by read-back polling (the firewall service commits asynchronously) |
| Taskbar dock | `src/taskbar_dock.rs` | `WS_POPUP` window parented to `Shell_TrayWnd`, layered color-key transparency set *before* parenting, classical GDI paint; balloon and menu are separate layered windows |
| Rules / stats | `src/rules.rs`, `src/stats.rs` | JSON stores with atomic writes; one rule per exe path; an all-empty rule deletes itself |
| Rate limiter | `src/rate_limiter.rs` | One shared token bucket per app and direction, binary KB/s — ready for the enforcement engine |
| Service | `src/service.rs`, `src/protocol.rs` | Protocol v1 framing (1 MiB frames) and dispatch; pipe ACL denies network callers |

One protocol divergence to know about: the earlier C# service spoke a
smaller dialect (pipe `FluxLimiter.Service.v1`, 64 KiB frames, only
`ping` / `status.get` / `driver.status`). This Rust line follows the
project's written v1 spec instead, so the two services are not
drop-in pipe replacements for each other.

## Roadmap

- ~~**Step 4** — persist per-app usage per day and rank Top
  Applications by real measured data.~~ **Shipped.**
- **Step 5** — move the ETW engine into the service (SYSTEM): the GUI
  then needs no elevation and counting survives GUI restarts; the GUI
  gets wired to the service over the pipe.
- **Enforcement engine** — make limits real: a WinDivert user-mode
  packet loop paced by `rate_limiter.rs`, or a WFP callout driver.
  The decision is deliberately last: measurement had to be proven
  first, and now it is.

## Build

```bat
cargo build --release
cargo test
```

Produces `fluxlimiter.exe` (GUI subsystem) and
`fluxlimiter-service.exe` (console). CI builds every push to `main`
and uploads the GUI as the `FluxLimiter-rust-windows` artifact.

## Lineage

FluxLimiter began as a C# / .NET 8 WinForms project (with a short
Python prototype before it). The Rust rebuild reimplemented — and
then went well past — the parts that had been verified there: the
shared rate limiter and its tests, the pipe protocol's security
requirements, the daily-stats and rules stores, and the firewall
policy. The C# code survives only as history in git.

## License

MIT — see [LICENSE](LICENSE).
