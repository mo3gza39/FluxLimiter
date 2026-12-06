# Changelog

All notable changes to FluxLimiter are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.1.0] - 2026-12-06

A new interface from top to bottom, built around the Applications page.

### Added
- Menu bar (File, Rules, Profiles, View, Tools, Help) and a status bar that shows what is monitored, the network, the active profile and whether limits are enforced.
- A collapsible pane for the selected app: its last minute of traffic against its limits, and its usage today, over 7 days and this month.
- Host names for remote addresses, from the Windows DNS cache (no extra traffic), with reverse DNS as a fallback; local addresses are tagged *This PC* or *Local network*.
- Network name chip next to the search box.
- Statistics shows the whole month by default, with a projected-month figure.
- Taskbar dock font options: face, size, bold and italic.
- Developer signature in Options > About.

### Changed
- Applications is the home page, with Limit, Block and Allow in a toolbar and four live cards.
- One sectioned sidebar (Monitor, Status, Control, Options); Profiles is a single entry that opens to list the modes.
- Vector icon set, refreshed colours for both themes, restyled menus and dialogs, and a new app icon.
- Test builds are published as pre-releases; versioned releases carry the "Latest" label.

### Removed
- The Dashboard and Flow pages, replaced by the Applications page and its app pane.

## [1.0.8] - 2026-11-28

### Fixed
- Build break from 1.0.7.

## 1.0.0 - 1.0.7

- Single-file release: the app hosts the WinDivert engine itself and carries its runtime files.
- Per-app measurement through ETW, daily history, firewall blocking, profiles, monthly quota and the taskbar dock.

[Unreleased]: https://github.com/mo3gza39/FluxLimiter/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/mo3gza39/FluxLimiter/compare/v1.0.8...v1.1.0
[1.0.8]: https://github.com/mo3gza39/FluxLimiter/releases/tag/v1.0.8
