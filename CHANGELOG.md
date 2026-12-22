# Changelog

All notable changes to FluxLimiter are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.4.0] - 2026-12-22

### Fixed
- **Block no longer reports a failure when it worked.** FluxLimiter checked its firewall rules in a way that never showed which program they block, so every block ended with "could not be verified". It now reads the rules from Windows Firewall directly, which also works for folders with Arabic or other non-English names.
- **Limits that couldn't start are tried again** every 30 seconds. Before, one failed start (for example while Windows was still booting) left every limit off until you edited one.
- An app shows **Limited** only while its limit is really applied. If the engine isn't running, the app shows "Saved only" and the status bar says the limits aren't enforced.
- **Open FluxLimiter** in the taskbar strip's menu now opens the window when it is minimized or in the tray.
- Clicking the tray icon no longer shrinks a maximized window that is already open.
- The details next to the taskbar speeds show up every time you point at them, and sooner. Before, moving between the letters could restart the wait. If the taskbar is at the top of the screen, they open below it.
- The apps table's columns are the same width, and each title sits exactly above its values. A column that needs more room gets it, and the others share the rest equally.
- Clicking Block and Allow quickly always ends with your last choice.
- A limit FluxLimiter can't read (such as `abc` or `1,5 MB`) is no longer taken as Unlimited, which removed the limit. The Set limit window tells you, and Apply waits for a valid value.
- Installing the background service while FluxLimiter runs as administrator hands your limits to it right away, without a restart.
- Low upload limits slow uploads down instead of stalling them.
- Apps in folders such as `C:\WindowsApps` are no longer listed as part of Windows.
- Traffic through a VPN or a Hyper-V switch is counted once in the totals, not twice.
- The Conn. column counts IPv6 connections too, and apps that only use IPv6 are listed.
- Traffic of programs that run for a moment (such as `curl` or an updater) shows under their own name instead of System.
- FluxLimiter no longer asks Windows about programs that have ended, once a second each.
- An update check or download that stops responding ends with an error after 30 seconds instead of hanging.
- The dark title bar is never applied to another window that is also titled FluxLimiter.
- Offline, the toolbar says "No network" instead of "Checking network…" forever.
- Stopping the background service, or restarting as administrator, no longer leaves a network tracing session running in Windows.
- A damaged `network_usage.json` is kept as `network_usage.json.corrupt` instead of being overwritten.
- Daily usage is saved every 15 seconds in the background instead of every second, so a long history no longer slows the window down. Per-app detail is kept for 400 days; the daily totals are kept for good.

## [1.3.0] - 2026-12-19

Safer service, a tidier apps table, and a quiet animation in the empty corners.

### New
- **Sort by Today.** Click the Today header to see the apps that used the most data today first; click again for the least, and once more for the usual order. Download, Upload and Conn. also start with the largest first.
- **Background animation.** The empty space under Options and the gap in the toolbar show faint demo numbers, words and icons on a light grid. They are decoration, not measurements. Turn it off or pick the grid style (Halo, Dots, Faint lines) in Options › Appearance. It stops when Windows animations are off.
- After FluxLimiter updates itself, a banner offers to **update the background service** too, so both run the same version.

### Improved
- The apps table's columns are spaced more evenly. Numbers line up on the right, and the limit and status pills sit in the middle of their columns.
- Updates: if FluxLimiter sits in a folder your account can't write to (such as Program Files), the update window says so and links to the download page instead of failing on restart. A check that fails because you're offline is tried again an hour later, not the next day. A release that's missing its files is reported instead of showing "You're up to date".

### Security
- Only users signed in at the computer can talk to the background service, and the service checks that it is talking to FluxLimiter.
- The service refuses to block Microsoft Defender, as it already refused Windows itself.


## [1.2.1] - 2026-12-07

### Improved
- File paths in the app list, the app panel, Rules and Options show your own folders as `%LOCALAPPDATA%`, `%APPDATA%` or `%USERPROFILE%`, so your Windows user name doesn't appear in screenshots.
- The About page's text wraps before its buttons instead of running under them.
- The links under Tools in the app panel no longer break in the middle.

## [1.2.0] - 2026-12-07

No more administrator prompts: a small background service does the work, and FluxLimiter can start with Windows and wait in the tray.

### New
- **FluxLimiter service.** Install it once from Options › General (one administrator approval). It starts with Windows, applies your limits even before you sign in, measures each app's traffic and applies blocks, so the window itself no longer needs to run as administrator. You can remove it from the same place.
- **Tray icon.** Left-click opens FluxLimiter; right-click offers Open, Check for updates and Exit. Hover it to see your current speeds. The close button now keeps FluxLimiter running in the tray (you can turn this off).
- **Start with Windows**, hidden in the tray if you like (Options › General).
- **Updates in Options.** Turn the automatic check on or off, and get a Windows notification when a new version is out while FluxLimiter is in the tray.
- A new **About** page with the app's details, what's new, and links to the project and the developer.
- Opening FluxLimiter a second time brings the running window forward instead of starting a second copy.
- FluxLimiter checks for updates once a day. When a new version is out, it offers to download it, shows what's new, and installs it when you restart. You can also check any time from Help.
- Choose which columns the apps table shows with the gear at the end of the header.
- Your computer's name now sits at the top left of the menu bar.
- The monthly quota can be shown per network. It follows the network you're connected to, and you can switch to any other Wi-Fi network or to all networks. Days when FluxLimiter wasn't running are filled in from Windows' own record (it keeps about the last 30 days).
- Each profile has its own icon: a gamepad for Gaming, a briefcase for Work, scales for Balanced and an infinity sign for Unrestricted.

### Improved
- Clicking an app opens its panel on the right, under the toolbar. The table and cards shrink to make room, and nothing overlaps.
- The sidebar is shorter: Statistics now includes the monthly quota, and Blocked opens the Firewall page.
- The cards on the Firewall and Connections pages explain what each number means, and all have the same height.
- A proper gear icon for options.

## [1.1.0] - 2026-12-06

A fresh new look, built around one main page that shows all your apps.

### New
- A menu bar at the top, and a status bar at the bottom that tells you at a glance whether your limits are active.
- Click an app to open a panel with its last minute of traffic and how much it used today, this week and this month.
- Connections now show website names instead of bare numbers wherever possible.
- The name of the network you are on, next to the search box.
- Statistics shows the whole month, with an estimate of where the month will end up.
- Choose the font, size and style of the speeds next to the clock.

### Improved
- Applications is now the home page, with Limit, Block and Allow right at the top and live cards for speed, usage and connections.
- A cleaner sidebar, with all your profiles under one entry.
- New icons, fresher colours in both themes, nicer menus and dialogs, and a new app icon.
- Stable versions are now marked as the latest release; test builds are labelled as pre-releases.

### Fixed
- The app name in the app panel is now properly centred.
- The two speed lines next to the clock had almost no space between them. They now have room to breathe and sit in the middle of the taskbar.
- The speeds next to the clock now always get exactly the space they need.

### Removed
- The old Dashboard and Flow pages. Everything they showed now lives on the Applications page.

## [1.0.8] - 2026-11-28

### Fixed
- Version 1.0.7 was never published because its build failed; 1.0.8 is the same release, built correctly.

## 1.0.0 - 1.0.6

- FluxLimiter becomes a single exe with nothing extra to install.
- Live traffic for every app, daily history, blocking, profiles, a monthly data quota and the speeds next to the clock.

[Unreleased]: https://github.com/mo3gza39/FluxLimiter/compare/v1.4.0...HEAD
[1.4.0]: https://github.com/mo3gza39/FluxLimiter/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/mo3gza39/FluxLimiter/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/mo3gza39/FluxLimiter/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/mo3gza39/FluxLimiter/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/mo3gza39/FluxLimiter/compare/v1.0.8...v1.1.0
[1.0.8]: https://github.com/mo3gza39/FluxLimiter/tree/v1.0.8
