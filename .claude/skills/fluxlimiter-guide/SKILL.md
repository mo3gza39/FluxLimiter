---
name: fluxlimiter-guide
description: Full project guide for FluxLimiter (Rust/egui per-app network monitor and speed limiter for Windows). Load it before any work on this repository - code changes, UI design, releases, CI, docs, repo settings or answering questions about how the app works - and whenever the user (who writes Egyptian Arabic) asks to continue earlier FluxLimiter work.
---

# FluxLimiter: the project guide

Everything a new session needs to keep working the way the earlier sessions did: who the user is, how the app is built, the decisions already made, how to ship a release, and what this environment does not allow.

## 1. Working with this user

- **Reply in Arabic, Egyptian dialect**, plain and direct ("رد بالعربي"). Code, commit messages, PRs, CHANGELOG, README and UI text stay in **English**.
- The user is the owner and maintainer (`mo3gza39`). They decide; you recommend one option, not a survey.
- Short questions get short answers. Before a big change, say in one line what you will do.
- When they send a screenshot with no text, work out what it shows (usually "is this right?") and explain it; don't start changing code unless they ask.
- They like a design canvas (artifact) to agree on looks before code. For UI ideas, mock it first, then implement.
- Never claim something was tested on Windows when it was only checked on Linux. Say exactly what ran.

## 2. What the app is

FluxLimiter shows each app's live download/upload speed and lets you **limit** or **block** it. Windows 10/11, x64, one portable `fluxlimiter.exe` (no installer).

- **Measuring**: ETW per-process network events (`src/etw.rs`), plus the OS interface counters for the total (`src/monitor.rs`). Per-app speeds need admin or the service.
- **Limiting**: the WinDivert 2.2.2 driver through `flux-engine` (token-bucket shaper). The driver files are embedded as `assets/windivert_dll.b85` / `assets/windivert_sys.b85`, which are byte-identical to the official `WinDivert-2.2.2-A.zip` x64 files. They are extracted to `%APPDATA%\FluxLimiter\windivert`.
- **Blocking**: Windows Firewall rules named `FluxLimiter Block in|out <djb2 hash of path>` (`src/firewall.rs`). netsh runs elevated, and paths with `" & | % ^ < >` or control characters are refused.
- **Service** (since 1.2.0): the same exe installs itself as the Windows service `FluxLimiter` in `%ProgramFiles%\FluxLimiter\FluxLimiterService.exe`, running as SYSTEM (`src/winsvc.rs`). The window then runs unelevated and talks to the service over the pipe `\\.\pipe\FluxLimiter.Engine`.
- **Data**: `%APPDATA%\FluxLimiter` (rules.json, stats, settings.json). Autostart is `HKCU\...\Run`.
- **Updater** (`src/updater.rs`): reads GitHub `releases/latest`, downloads `fluxlimiter.exe` and checks it against `fluxlimiter.exe.sha256` (both release assets are required). The exe is staged in `%APPDATA%\FluxLimiter\update`, and on restart the running exe is renamed to `.exe.old` and swapped. ureq 2 + native-tls.

## 3. Code map

Workspace (`Cargo.toml`; one version in `[workspace.package]`, currently **1.3.0**; `rust-version = 1.87`). A bare `cargo build` builds only the app.

| Crate | What |
|---|---|
| `.` (`fluxlimiter`) | The GUI app + the service mode (eframe/egui 0.29, windows crate 0.58) |
| `flux-engine/` | WinDivert shaping engine (loaded at run time, never linked) |
| `flux-service/` | Standalone service binary; `engine_service.rs` is also compiled into the app via `#[path]` in `winsvc.rs` |
| `engine-probe/` | CLI test tool for the engine (needs `WINDIVERT_PATH`) |

Library modules (`src/lib.rs`, cross-platform, tested on Linux): `format` (units; KB/s binary by default), `rules`, `stats`, `protocol`, `rate_limiter`, `monitor`, `connections`, `firewall`, `rdns`, `guard` (service safety checks), `idle_decor` (decor layout/timing), `pressure`, `service`, `app_icons`, `shell_actions`. Windows-only: `etw`, `svc_link`, `etw_spike`, `win_tables`.

Binary modules (`src/main.rs` declares them; Windows only):
- `main.rs` (~2.8k lines): the `FluxApp` state, `Settings` (serde, `#[serde(default)]`, saved by `persist_settings()`), palette tokens (`tok()`, `tone()`, `pal()`, `down_col()`, `up_text()`, `text2()`…), the sidebar, and `update()`.
- `apps_page.rs`: the Applications home page (toolbar, KPI cards, table). Columns are `COLS` + `APP_W`, alignment comes from `col_align()`, sorting from `SortCol` in main.rs.
- `pages.rs`: every other page, the menu/status bar, the update window and `update_tick`.
- `about_page.rs`: Options › General/About, the service install/remove (`run_svc_job`), `onoff()`.
- `decor.rs`: paints the idle decor.
- Others: `winsvc.rs`, `engine_client.rs`, `updater.rs`, `tray.rs`, `taskbar_dock.rs` (speeds next to the clock), `icons.rs` (24-unit SVG-path stroke icons: `icons::paint(painter, name, rect, color, width)`), `net_usage.rs`, `gate.rs`.

Conventions: comments explain *why*; small focused commits; match surrounding style; the repo is **not** rustfmt-formatted, so never run `cargo fmt` on whole files. UI rules from CONTRIBUTING: show only measured values (the decor's demo numbers are the documented exception), fail safe (traffic must keep flowing if the engine stops), Windows first.

## 4. Decisions already made (don't reopen without being asked)

- **Security (1.3.0)**: pipe SDDL `D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGW;;;IU)`. The service checks the client via `GetNamedPipeClientProcessId` → `guard::pipe_client_allowed` (file name starts with `fluxlimiter`, ends `.exe`). `SetBlocked` refuses `guard::ProtectedRoots` (Windows dir, Defender under ProgramData and Program Files, the install dir). Locks use `unwrap_or_else(|e| e.into_inner())`.
- **Updater (1.3.0)**:
  - a newer tag with a missing exe or sha is an *error*, not "up to date";
  - `can_replace_exe()` is checked before downloading;
  - a staged update that fails is cleared and reported once (`take_startup_error`);
  - a failed auto-check retries after 1 h (`upd_try`, `upd_auto_pending`);
  - a service-version mismatch shows the "Update service" banner on the Applications page.
- **Apps table**:
  - weights App 2.8, Download 1, Upload 1, Limit In 0.8, Limit Out 0.8, Today 1, Conn. 0.55, Status 0.85, `END_PAD` 22;
  - numbers right-aligned, pills centred;
  - Today is sortable;
  - number columns sort largest first, then smallest, then default; Name sorts A→Z first.
- **Idle decor**:
  - placement: only the sidebar space under Options and the toolbar gap between Firewall and the network chip. The user **rejected** "behind the cards" and the whole-page version;
  - numbers are **demo only**, with no units;
  - numbers, arrows and icons sit dead centre in one grid cell and shrink to fit with 5 px each side; words (DOWNLOAD UPLOAD LIMIT BLOCK ALLOW RULES FIREWALL STATISTICS) are free;
  - mix: 35% arrow+number, 15% number, 10% arrow, 20% word, 20% icon (`limit block allow rules stats fw`);
  - timing: 5.5–10.5 s cycle, rise over the first 12%, hold to 55%, fade by 68%;
  - grid styles: Halo (default), Dots, Faint lines (keep the lines exactly as they are);
  - 20 fps only while visible, off when Windows animations are off;
  - settings: Options › Appearance › Background animation (`decor_on`, `decor_grid`).
  - Design canvas: https://claude.ai/artifact/T6AjjG8FEAnfZjfKmHtfDx (board "v3 · on the real Applications page").
- **Docs**:
  - releases are **not code-signed**, so the README must not claim SignPath (CODE_SIGNING_POLICY.md says "planned");
  - the README has "What it installs" and "Uninstall" sections;
  - SECURITY.md describes the service model.
- **Releases**: only versioned `vX.Y.Z` releases. Old `build-N` / `engine-probe-build-N` releases were deleted. Test builds go to one rolling `nightly` pre-release (and `engine-nightly` for the engine bundle). Tags v1.0.0–v1.2.1 exist without release pages; v1.3.0 is the only release (Latest). There is no v1.0.7 (its build failed; 1.0.8 replaced it).

## 5. Build, test, CI

On Linux (this container):
```bash
cargo test --lib
```
```bash
cargo clippy --lib -- -D warnings
```
```bash
rustup target add x86_64-pc-windows-msvc
```
```bash
cargo clippy --target x86_64-pc-windows-msvc -p fluxlimiter --all-targets -- -D warnings
```
`cargo check` and `cargo clippy` for the Windows target work on Linux (no linking). `cargo build` and `cargo test` of the binary do **not**: the bin is Windows-only. Off Windows, the core tests run inside the lib through `#[cfg(all(test, not(windows)))] #[path = "../tests/core_tests.rs"]` in `lib.rs`.

CI (`.github/workflows/`):
- `rust-build.yml`: on push to main and on PRs (src/assets/tests/Cargo/build.rs paths only). Steps: clippy `-D warnings --locked`, then test, then build. Pushes to main also publish `fluxlimiter.exe` to the rolling `nightly` pre-release. Logs stay in the run (no Actions artifacts: the account's artifact quota is exhausted).
- `release.yml`: runs on a `v*.*.*` tag push or **workflow_dispatch on main**. Dispatch reads the first `version = "…"` in Cargo.toml (the `[workspace.package]` one), makes tag `vX.Y.Z` on that commit, then clippy, test, build. Notes come from the `## [X.Y.Z]` section of CHANGELOG.md plus the exe's SHA-256. It publishes `fluxlimiter.exe` + `fluxlimiter.exe.sha256` as Latest. It fails if the release already exists.
- `engine-probe.yml`: WinDivert zip from `github.com/basil00/WinDivert/releases/download/v2.2.2/WinDivert-2.2.2-A.zip`, pinned SHA-256 `63cb41763bb4b20f600b6de04e991a9c2be73279e317d4d82f237b150c5f3f15`. Publishes to `engine-nightly`.

The style lints this codebase skips are allowed in `[lints.clippy]` in Cargo.toml; everything else must be clean.

## 6. Shipping a release (the procedure that worked)

1. Change the code on the session branch, bump `[workspace.package] version` in Cargo.toml, and add a `## [X.Y.Z] - YYYY-MM-DD` section to CHANGELOG.md in the house voice (user-facing, plain English, sections New / Improved / Fixed / Security), plus its compare link at the bottom.
2. Check on Linux as in §5, commit, push the branch, open a PR with `gh api repos/mo3gza39/FluxLimiter/pulls` using `.github/pull_request_template.md` (What this changes / How it was tested / Checklist), and say honestly that Windows was not run locally.
3. **The user merges** (never merge yourself).
4. Release: dispatch `release.yml` on main. The user had to approve this command:
   ```bash
   gh api -X POST repos/mo3gza39/FluxLimiter/actions/workflows/release.yml/dispatches -f ref=main
   ```
   Then watch the run (`gh api repos/mo3gza39/FluxLimiter/actions/runs/<id>`) in a background loop.
5. Verify: download the exe from the release, `sha256sum` it, and compare with the `.sha256` asset (the updater does the same check).
6. Tell the user. The in-app "Check for updates" on older versions should now offer it.

## 7. What this environment does and doesn't allow

- `git push` works **only to the session's `claude/…` branch**. Pushing tags or main gets 403.
- Through the GitHub proxy, these are refused: **creating/editing/deleting releases**, **repository settings** (description, homepage, topics, features), and deleting branches. Give the user ready commands instead (PowerShell + `gh`), for example:
  ```powershell
  gh repo edit mo3gza39/FluxLimiter --description "…" --homepage "…" --add-topic a,b
  ```
  ```powershell
  gh release delete <tag> -R mo3gza39/FluxLimiter --cleanup-tag --yes
  ```
- Use `gh api` (REST) only; `gh pr` / GraphQL are refused. Opening a PR: `gh api repos/mo3gza39/FluxLimiter/pulls -f title=… -f head=<branch> -f base=main -F body=@file.md`.
- After a PR is merged (the user often squash-merges), restart the branch from `origin/main` before new work: `git fetch origin main && git checkout -B <branch> FETCH_HEAD`.
- The Windows app cannot be run here. Visual checks happen in a design-canvas artifact (mock) or by the user on Windows.
- End commits with the session's attribution lines, and never put a model name in commits or PRs.

## 8. Current state (2026-12-21) and open items

- main = 1.3.0 + repo polish (PR #27, squash-merged as `a9522f7`). v1.3.0 is published, its SHA-256 verified.
- The repo description and topics are set; the homepage field is still empty. Old branches were renamed `archive/*`.
- Open, optional:
  - screenshots of the 1.3.0 UI (decor, new table) for the README (from Windows);
  - a 1280×640 social preview image;
  - dependabot PRs (ureq 3 needs code changes; sha2 0.11, ctrlc, checkout);
  - splitting `main.rs` / `pages.rs`;
  - verifying a signature in the updater once signing exists;
  - WinDivert as plain assets instead of `.b85`.
