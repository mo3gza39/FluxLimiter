# Code signing policy

> **Status: planned, not active yet.** Current releases of FluxLimiter are **not code-signed**, so Windows SmartScreen may warn about an unknown publisher. Each release lists the exe's SHA-256 so you can check your download. This page describes how signing will work once it is set up with [SignPath.io](https://about.signpath.io) (certificate by [SignPath Foundation](https://signpath.org)).

## What is signed

Only the official Windows release file of FluxLimiter will be signed:, `fluxlimiter.exe`, as published on the [Releases](https://github.com/mo3gza39/FluxLimiter/releases) page of this repository. The `nightly` test builds will not be signed.

Every signed file is built from the source code in this repository by GitHub Actions (`.github/workflows/release.yml`). Nothing is built or signed on a personal computer, and no file from outside this repository is signed.

## Team and roles

| Role | Who |
|---|---|
| Committers and reviewers | [mo3gza39](https://github.com/mo3gza39) |
| Approvers (approve each signing request) | [mo3gza39](https://github.com/mo3gza39) |

All team members use multi-factor authentication for GitHub and SignPath.

## Third-party components

`fluxlimiter.exe` is built entirely from this repository's source, with these open-source components:

| Component | License | How it is included |
|---|---|---|
| Rust crates listed in `Cargo.lock` | MIT / Apache-2.0 and similar | Compiled from source by the release workflow |
| [WinDivert](https://github.com/basil00/WinDivert) 2.2 (`WinDivert.dll`, `WinDivert64.sys`) | LGPLv3 or GPLv2 ([license](assets/windivert-license.txt)) | The official x64 release files, unchanged, embedded and written to disk at run time |
| [Inter](https://rsms.me/inter/) font | SIL Open Font License 1.1 ([license](assets/Inter-LICENSE.txt)) | Embedded unchanged |

SHA-256 of the embedded WinDivert files:

- `WinDivert.dll`: `c1e060ee19444a259b2162f8af0f3fe8c4428a1c6f694dce20de194ac8d7d9a2`
- `WinDivert64.sys`: `8da085332782708d8767bcace5327a6ec7283c17cfb85e40b03cd2323a90ddc2`

## What FluxLimiter does on your PC

FluxLimiter monitors network traffic per application and can limit or block it. It only does this on the PC it runs on, and only for the rules you set.

- With your approval (one administrator prompt) it installs a Windows service named *FluxLimiter* that applies your limits and blocks. You can remove it at any time from Options › General.
- It can add itself to Windows start-up for your user account when you turn that on.
- It uses the WinDivert driver to shape traffic and Windows Firewall rules to block apps.
- It checks GitHub for new versions once a day (you can turn this off) and downloads an update only when you ask for it.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it, with these exceptions, both of which carry no personal data:

- **Update check.** Once a day it asks `api.github.com` for the latest release of this repository. It can be turned off in Options › General. An update is downloaded from GitHub only when you choose to install it.
- **Host names.** To show names instead of bare addresses in the connection lists, it asks your normal DNS server for the names of addresses your apps are already connected to (reverse DNS).

Your rules, profiles and usage history stay on your PC.
