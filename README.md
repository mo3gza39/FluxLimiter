<div align="center">

<img src="docs/logo.png" width="96" alt="FluxLimiter logo">

# FluxLimiter

**Network monitor and per-app speed limiter for Windows. One portable exe, no installer.**

[![Build](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml/badge.svg)](https://github.com/mo3gza39/FluxLimiter/actions/workflows/rust-build.yml)
[![Latest release](https://img.shields.io/github/v/release/mo3gza39/FluxLimiter?label=release&color=4c9dff)](https://github.com/mo3gza39/FluxLimiter/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/mo3gza39/FluxLimiter/total?color=f0a14a)](https://github.com/mo3gza39/FluxLimiter/releases)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078d4)
![Rust](https://img.shields.io/badge/rust-stable-dea584)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[Download](https://github.com/mo3gza39/FluxLimiter/releases/latest) ·
[Features](#what-you-can-do) ·
[What it installs](#what-it-installs) ·
[Build](#build-from-source) ·
[Changelog](CHANGELOG.md)

</div>

<p align="center">
  <img src="docs/screenshots/applications-dark.png" width="49%" alt="The Applications page in the dark theme">
  <img src="docs/screenshots/applications-light.png" width="49%" alt="The Applications page in the light theme">
</p>

Ever wondered which app is eating your internet? FluxLimiter shows you, live, and lets you do something about it. Slow down a download that is hogging the line, block an app that should not be online at all, and see how much data you used today and this month.

It is one portable exe: no installer. To limit apps without running as administrator, you install a small background service once from inside the app (see [What it installs](#what-it-installs)).

## What you can do

- **See every app's traffic, live.** Download and upload speed for each app, updated every second, plus how much each one used today.
- **Limit any app.** Give an app a download or upload cap and it stays under it. One rule covers every window of the same app.
- **Block apps.** Cut an app off the internet completely with one click, and unblock it just as easily.
- **Look closer at one app.** Select it to see its last minute of traffic and its usage for today, the past week and this month.
- **See who apps talk to.** The Connections page lists each app's open connections, with the website names where they are known.
- **Keep an eye on your data plan.** Daily history, a monthly view, and a monthly quota that resets on the day you choose.
- **Switch setups in a click.** Profiles keep their own limits and blocks, for example one for work and one for gaming.
- **Speeds next to the clock.** A small readout on the taskbar, with today's and this month's totals when you hover over it.
- **Light and dark themes.** Both designed with care.

## Getting started

1. Download `fluxlimiter.exe` from the [latest release](https://github.com/mo3gza39/FluxLimiter/releases/latest) and run it.
2. Open **Options › General** and press **Install service**. Windows asks for administrator approval once. From then on the FluxLimiter service applies your limits from start-up, and the window runs without administrator rights.
3. Pick an app and press **Limit** or **Block**.

The status bar at the bottom always tells you whether your limits are active. FluxLimiter can start with Windows and wait in the tray (Options › General).

> Versioned releases (`v1.3.0`, …) are the stable downloads. The `nightly` pre-release is the latest test build.

> **Windows SmartScreen** may warn that the app is from an unknown publisher, because releases are not code-signed yet. Each release lists the exe's SHA-256 so you can check your download (`certutil -hashfile fluxlimiter.exe SHA256`).

**Requirements:** Windows 10 or 11 (64-bit). Installing the service needs administrator approval once. Without the service, run FluxLimiter as administrator to measure and limit apps.

Your rules, profiles and usage history stay on your PC. FluxLimiter does not send them anywhere.

## Good to know

- The total at the top and the sum of the apps can differ a little: they are measured in different ways.
- Speed limits are new and still being tested on more PCs. If something looks off, please [open an issue](https://github.com/mo3gza39/FluxLimiter/issues).
- A browser shows up as one app, so you will see the sites it connects to, not its individual tabs.

## What it installs

FluxLimiter itself is just `fluxlimiter.exe`, wherever you put it. Depending on what you turn on, it adds:

| What | Where | When |
|---|---|---|
| Your rules, profiles, usage history and settings | `%APPDATA%\FluxLimiter` | Always |
| WinDivert driver files (used to enforce limits) | `%APPDATA%\FluxLimiter\windivert` | When limits are enforced. Windows loads the driver only while limits are active. |
| The FluxLimiter service (runs as SYSTEM) | `%ProgramFiles%\FluxLimiter` and a Windows service named `FluxLimiter` | Only if you press **Install service** |
| Windows Firewall rules named `FluxLimiter Block in/out …` | Windows Firewall | One pair per app you block |
| A start-up entry | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | Only if you turn on **Start with Windows** |

## Uninstall

1. Press **Allow** on any blocked app (or open the Firewall page) so its firewall rules are removed.
2. In **Options › General**, turn off **Start with Windows** and press **Remove** next to the service.
3. Exit FluxLimiter from the tray and delete `fluxlimiter.exe`.
4. To remove your data too, delete `%APPDATA%\FluxLimiter`.

Left-over block rules can also be removed from an administrator PowerShell:

```powershell
Get-NetFirewallRule -DisplayName "FluxLimiter Block*" | Remove-NetFirewallRule
```

## Build from source

You need Windows and the stable Rust toolchain (MSVC), 1.87 or newer.

```bat
cargo build --release
```

The app ends up in `target\release\fluxlimiter.exe`. It already contains the WinDivert files it needs.

The repository is a Cargo workspace. A bare `cargo build` builds only the app; the standalone engine tools need the WinDivert 2.2 SDK:

```bat
set WINDIVERT_PATH=C:\path\to\WinDivert-2.2.2-A\x64
cargo build --release -p flux-service -p engine-probe
```

Off Windows, `cargo test --lib` runs the core tests (formats, rules, statistics, protocol, the service's checks).

## Contributing

Bug reports and ideas are welcome: use the [issue forms](https://github.com/mo3gza39/FluxLimiter/issues/new/choose). Please read [CONTRIBUTING.md](CONTRIBUTING.md) first, follow the [Code of Conduct](CODE_OF_CONDUCT.md), and report security issues privately as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © mo3gza39

Includes third-party components under their own licenses: WinDivert 2.2 (LGPLv3 or GPLv2, see `assets/windivert-license.txt`) and the Inter font (SIL Open Font License, see `assets/Inter-LICENSE.txt`).
