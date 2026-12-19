# Security policy

FluxLimiter can install a Windows service that runs as SYSTEM, and it loads a packet-filter driver (WinDivert) to enforce limits, so security reports matter.

## How it is put together

- **The window** (`fluxlimiter.exe`) runs as your normal user once the service is installed.
- **The service** (`%ProgramFiles%\FluxLimiter\FluxLimiterService.exe`, Windows service `FluxLimiter`) runs as SYSTEM. It measures traffic per app, applies limits through WinDivert and adds or removes Windows Firewall block rules.
- They talk over the named pipe `\\.\pipe\FluxLimiter.Engine`. The pipe denies network access, gives read/write only to users signed in at the computer (interactive users), and the service checks that the connecting process is FluxLimiter.
- The service refuses to block programs in the Windows folder, Microsoft Defender's folders and its own install folder.
- Without the service, the window applies firewall changes through `netsh` with a UAC prompt for each change, and limits only when run as administrator.
- **Updates** are downloaded from this repository's GitHub releases over HTTPS and checked against the release's published SHA-256 before they are installed. Releases are not code-signed yet (see [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md)).

Issues in any of these (for example a way for another program to command the service, or to make the updater run a file it did not verify) are in scope.

## Supported versions

Only the [latest release](https://github.com/mo3gza39/FluxLimiter/releases/latest) receives fixes.

## Reporting a vulnerability

Please **do not** describe it in a public issue. Report it privately from the
repository's **Security** tab with **Report a vulnerability**. If that button is not
available, open an issue that only asks for a private contact, without details.

Include the version, the steps to reproduce, and the impact you see. You can expect a first reply within a week.
