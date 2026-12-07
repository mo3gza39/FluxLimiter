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
[Features](#what-you-can-do) ·
[Build](#build-from-source) ·
[Changelog](CHANGELOG.md)

</div>

<p align="center">
  <img src="docs/screenshots/applications-dark.png" width="49%" alt="The Applications page in the dark theme">
  <img src="docs/screenshots/applications-light.png" width="49%" alt="The Applications page in the light theme">
</p>

Ever wondered which app is eating your internet? FluxLimiter shows you, live, and lets you do something about it. Slow down a download that is hogging the line, block an app that should not be online at all, and see how much data you used today and this month.

It is one small exe: no installer, nothing extra to set up.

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

> Versioned releases (`v1.2.0`, …) are the stable downloads. The `build-N` pre-releases are test builds.

**Requirements:** Windows 10 or 11 (64-bit). Installing the service needs administrator approval once. Without the service, run FluxLimiter as administrator to measure and limit apps.

Your rules, profiles and usage history stay on your PC. FluxLimiter does not send them anywhere.

## Good to know

- The total at the top and the sum of the apps can differ a little: they are measured in different ways.
- Speed limits are new and still being tested on more PCs. If something looks off, please [open an issue](https://github.com/mo3gza39/FluxLimiter/issues).
- A browser shows up as one app, so you will see the sites it connects to, not its individual tabs.

## Build from source

You need Windows and the stable Rust toolchain (MSVC).

```bat
cargo build --release
```

The app ends up in `target\release\fluxlimiter.exe`.

## Contributing

Bug reports and ideas are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first, and report security issues as described in [SECURITY.md](SECURITY.md).

## Code signing

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org). See the [code signing policy](CODE_SIGNING_POLICY.md).

## License

[MIT](LICENSE) © mo3gza39

Includes third-party components under their own licenses: WinDivert 2.2 (LGPLv3 or GPLv2, see `assets/windivert-license.txt`) and the Inter font (SIL Open Font License, see `assets/Inter-LICENSE.txt`).
