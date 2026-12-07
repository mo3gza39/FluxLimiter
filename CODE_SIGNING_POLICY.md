# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## What is signed

Only the official Windows release file of FluxLimiter, `fluxlimiter.exe`, published on the [Releases](https://github.com/mo3gza39/FluxLimiter/releases) page of this repository. The `build-N` test builds are not signed.

Every signed file is built from the source code in this repository by GitHub Actions (`.github/workflows/release.yml`). Nothing is built or signed on a personal computer, and no file from outside this repository is signed.

## Team and roles

| Role | Who |
|---|---|
| Committers and reviewers | [mo3gza39](https://github.com/mo3gza39) |
| Approvers (approve each signing request) | [mo3gza39](https://github.com/mo3gza39) |

All team members use multi-factor authentication for GitHub and SignPath.

## What FluxLimiter does on your PC

FluxLimiter monitors network traffic per application and can limit or block it. It only does this on the PC it runs on, and only for the rules you set.

- With your approval (one administrator prompt) it installs a Windows service named *FluxLimiter* that applies your limits and blocks. You can remove it at any time from Options › General.
- It can add itself to Windows start-up for your user account when you turn that on.
- It uses the WinDivert driver to shape traffic and Windows Firewall rules to block apps.
- It checks GitHub for new versions once a day (you can turn this off) and downloads an update only when you ask for it.

## Privacy

FluxLimiter does not send your rules, usage history or any other personal data anywhere. The network requests it makes itself are:

- the update check to `api.github.com` (once a day, can be turned off), and the update download from GitHub when you choose to install one;
- reverse DNS lookups through your normal DNS server, to show names instead of bare addresses in the connection lists.

See the [README](README.md) for details.
