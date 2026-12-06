<div align="center">

<img src="docs/logo.png" width="96" alt="FluxLimiter logo">

# FluxLimiter

**Network monitor and per-app speed limiter for Windows, in one small exe.**

[![Build](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml/badge.svg)](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml)
[![Latest release](https://img.shields.io/github/v/release/mo3gza39/FluxLimiter?label=release&color=4c9dff)](https://github.com/mo3gza39/FluxLimiter/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/mo3gza39/FluxLimiter/total?color=f0a14a)](https://github.com/mo3gza39/FluxLimiter/releases)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078d4)
![Rust](https://img.shields.io/badge/rust-stable-dea584)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[Download](https://github.com/mo3gza39/FluxLimiter/releases/latest) ·
[Features](#features) ·
[How it works](#how-it-works) ·
[Build](#build-from-source) ·
[Changelog](CHANGELOG.md)

</div>

<p align="center">
  <img src="docs/screenshots/applications-dark.png" width="49%" alt="The Applications page in the dark theme">
  <img src="docs/screenshots/applications-light.png" width="49%" alt="The Applications page in the light theme">
</p>

FluxLimiter shows which apps use your network, how fast and how much, and lets you cap or block any of them. It is written in Rust, needs no installer and no runtime, and limits traffic with its own built-in engine.

It shows only what it measures. When a value cannot be measured yet, the app says so; it never fills the gap with a guess.

## Features

| | |
|---|---|
| **Live per-app traffic** | Download and upload speed for every app, every second, read from Windows' own network events (ETW). |
| **Speed limits** | Cap any app's download and upload in KB/s. One rule covers every process of the same exe. The built-in WinDivert engine enforces them. |
| **Blocking** | Block an app in Windows Firewall, both directions, then read the rules back to confirm. Works for the System process too. |
| **App pane** | Select an app to open its last minute of traffic against its limits, with its usage today, this week and this month. |
| **Connections** | Every open TCP and UDP socket with its app, state and PID. Addresses show the site they belong to, taken from the Windows DNS cache, with reverse DNS as a fallback. |
| **History** | Per-app usage is saved day by day and survives restarts. Statistics shows the whole month; Monthly Usage tracks a quota with your own cycle day. |
| **Profiles** | Each profile keeps its own limits and blocks; switching applies them everywhere at once. |
| **Taskbar dock** | Live speeds next to the clock, with today's and this month's totals on hover. Font, size, bold and italic are yours to pick. |
| **Light and dark** | Both themes are designed, not inverted. |

<p align="center">
  <img src="docs/screenshots/statistics-light.png" alt="Daily usage chart in the light theme">
</p>

## Getting started

1. Download `fluxlimiter.exe` from the [latest release](https://github.com/mo3gza39/FluxLimiter/releases/latest).
2. Run it **as administrator**. Per-app measurement and limits both need it; without it the app still runs and marks those parts as off.
3. Select an app and use **Limit** or **Block** in the toolbar, the menu bar or the right-click menu.

The status bar at the bottom always shows whether limits are being enforced. Blocking asks for one UAC prompt per change.

> **Releases:** versioned releases (`v1.1.0`, …) are the stable downloads. The `build-N` pre-releases are automatic test builds of each change.

### Requirements

- Windows 10 or 11, 64-bit
- Administrator rights for measurement and limits

## How it works

```
┌──────────────────────────── fluxlimiter.exe ────────────────────────────┐
│  egui UI ── Applications · Connections · Statistics · Rules · Profiles  │
│     │                                                                   │
│     ├── etw.rs ──────────── per-app bytes from kernel network events     │
│     ├── monitor.rs ──────── adapter counters, process list              │
│     ├── win_tables.rs ───── TCP / UDP socket tables                     │
│     ├── rdns.rs ─────────── DNS-cache and reverse-DNS host names        │
│     ├── firewall.rs ─────── netsh rules, verified by reading back       │
│     └── flux-engine ─────── WinDivert 2.2 shaper (embedded, in-process) │
└─────────────────────────────────────────────────────────────────────────┘
```

- **Measurement** comes from an ETW session that attributes network events to processes. Loopback traffic is skipped.
- **Limits** run in `flux-engine`, a WinDivert 2.2 shaper. The exe carries the WinDivert files and extracts them on first use. The engine holds no WinDivert handle while no limit is set, and if the process exits, traffic returns to normal.
- **A headless service** (`fluxlimiter-service.exe`) can host the same engine instead, over the pipe `\\.\pipe\FluxLimiter.Control`. See [engine-probe/README_ENGINE.md](engine-probe/README_ENGINE.md).
- **Data** (rules, profiles, daily usage, settings) lives in `%APPDATA%\FluxLimiter` as JSON.

### Repository layout

| Path | Contents |
|---|---|
| `src/` | The app: UI pages, measurement, firewall, storage |
| `flux-engine/` | The WinDivert shaping engine (library) |
| `flux-service/` | Optional service host for the engine |
| `engine-probe/` | Command-line test tool for the engine |
| `assets/` | Icon, font and the embedded WinDivert runtime |
| `tests/` | Integration tests |

## Known issues

- Per-app rates come from ETW and the adapter totals from interface counters. They are different sources, so the apps' sum can differ from the adapter total.
- Enforcement has had limited testing on real machines. The status bar shows whether the engine is running.
- Windows reports no per-tab or per-socket byte counts, so a browser's connections show the servers it talks to, not its tabs.

## Roadmap

- Move ETW measurement into the service (runs as SYSTEM), so measuring needs no elevated GUI and survives GUI restarts.
- Harden enforcement on more machines.

## Build from source

Requires the stable Rust toolchain with the MSVC target, on Windows.

```bat
cargo build --release
cargo test
```

The app builds to `target\release\fluxlimiter.exe`. The service builds with `cargo build --release -p flux-service`.

CI builds and tests every push to `main` and publishes a pre-release. Pushing a `vX.Y.Z` tag publishes the official release with its notes from [CHANGELOG.md](CHANGELOG.md).

## Contributing

Bug reports and ideas are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first, and report security issues as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © mo3gza39

WinDivert is licensed separately (LGPLv3 / GPLv2), see `assets/windivert-license.txt`. The Inter font is under the SIL Open Font License, see `assets/Inter-LICENSE.txt`.
