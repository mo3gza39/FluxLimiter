# FluxLimiter engine bundle

Per-application bandwidth limiting on Windows with
[WinDivert 2.2](https://reqrypt.org/windivert.html), built on the
shared **`flux-engine`** library crate.

> Status: the shaping core is **runtime-tested** — on 2026-11-26
> the standalone probe held a real download (EZZO) at a set
> 500 KB/s limit, steady at ~500–510 KB/s wire rate with no
> stalls, and traffic returned to normal on Ctrl+C. Since
> **v1.0.0 the GUI hosts the engine itself** (single file, see
> below); the service host remains as an alternative. The
> in-GUI hosting is new and has **NOT been tested on a real
> machine yet.**

## What's in the bundle

| File | What it is |
| --- | --- |
| `fluxlimiter.exe` | The GUI **and** the engine in one file. It carries the WinDivert files inside itself and extracts them to `%APPDATA%\FluxLimiter\windivert` on first use. Run it as Administrator and limits enforce — nothing else is needed. |
| `fluxlimiter-service.exe` | Optional alternate engine host (long-lived, enforces even with the GUI closed). **Must run as Administrator**, with the two WinDivert files next to it. |
| `engine-probe.exe` | Standalone test CLI for the same engine (below). |
| `WinDivert.dll`, `WinDivert64.sys` | WinDivert 2.2 runtime — needed next to `fluxlimiter-service.exe` / `engine-probe.exe` (the GUI extracts its own copies). |
| `WinDivert-LICENSE.txt` | WinDivert's license (dual LGPLv3 / GPLv2). |
| `README_ENGINE.md` | This file. |

## How the pieces fit

```
fluxlimiter.exe (as Administrator)  -->  flux-engine in-process (WinDivert, loaded at runtime)
        |
        +-- fallback, when the app is not elevated and a service is running:
GUI  --(named pipe \\.\pipe\FluxLimiter.Engine)-->  fluxlimiter-service  -->  flux-engine (WinDivert)
GUI  --(named pipe \\.\pipe\FluxLimiter.Control)->  fluxlimiter-service     (rules / snapshot / stats, unchanged)
```

* With limits to enforce, the GUI first tries its **built-in
  engine**: it extracts the embedded WinDivert files, loads
  the DLL at runtime (no binary has a load-time dependency on
  it), and enforces in-process. The sidebar reports "built-in
  engine" while it runs.
* If the built-in engine cannot start (the app is not
  elevated), the GUI falls back to the **service** over the
  pipe: it sends the active profile's limits
  (`SetLimit` / `ClearLimit`) and polls `Status` once a
  second.
* Either way the GUI paints a cyan **LIMITED** tag on apps
  the engine is enforcing, the live shaped rates in the
  detail panel, and the Enforcement state in the sidebar. A
  limit no engine is enforcing keeps the amber **SAVED ONLY**
  tag.
* The service persists engine limits to
  `%APPDATA%\FluxLimiter\engine-limits.json` on every change
  and re-applies them at startup, so enforcement resumes even
  with the GUI closed. The GUI re-sends its rules whenever it
  connects, so the GUI's active profile wins while it runs.
* The engine holds **no WinDivert handles while no limit is
  set**. The first limit starts it; clearing the last one
  stops it and closes the handles.
* **Fail-open:** if the engine's host process stops or
  crashes, the handles die with it and traffic returns to
  normal immediately. With the built-in engine that host is
  the GUI itself: closing the app stops enforcement (and
  monitoring) — the service host keeps enforcing with the
  GUI closed.

## The limiting model

* One shared limit per exe path across all its PIDs and
  connections; separate download and upload token buckets.
* Rates are KB/s, 1 KB = 1024 bytes. Burst credit is one
  second of the rate.
* Packets are **delayed**, not dropped: a packet waits in a
  queue for its release time and is dropped only when the
  wait would exceed **250 ms** (`MAX_WAIT`). Dropped packets
  are *not* charged to the bucket (`try_schedule`) — charging
  them pushed the virtual clock ahead and starved the flow
  (deep sawtooth dips in the first build; the fix made the
  shaped rate a flat line).

## Running it

**Single file (the normal way):**

1. Download `fluxlimiter.exe` — from the `v1.0.0` release on,
   that one file is the whole product.
2. Run it **as Administrator**.
3. Set a download/upload limit on an app (quick-limit, detail
   panel, or dashboard dropdowns). The app's tag flips from
   SAVED ONLY to LIMITED once the engine enforces it.
4. To stop enforcement: clear the limits, or just close the
   app — traffic returns to normal either way.

**With the service instead** (enforcement continues with the
GUI closed): unzip the bundle into one folder, start
`fluxlimiter-service.exe` **as Administrator**, then start
`fluxlimiter.exe` normally (no elevation needed).

## engine-probe (standalone)

```
engine-probe.exe <process name or exe path> <download KB/s> <upload KB/s> [minutes]
engine-probe.exe chrome.exe 500 100 10
```

Run as Administrator, with `WinDivert.dll` + `WinDivert64.sys`
next to it. It prints once a second: shaped download/upload
KB/s, queued packets, dropped packets. Stop with Ctrl+C
(graceful) or wait out the minutes (default 5).

## Known limits

* A connection opened **before** its app's limit was set may
  only be learned when it reconnects — the FLOW layer reports
  flows as they are established.
* IPv6 packets with extension headers pass through unshaped
  (plain IPv6 TCP/UDP is shaped).
* Shaping is delay-based; UDP has no congestion signal, so
  very low limits on UDP-heavy apps behave roughly.
* The engine counts **wire bytes** (headers included), so an
  app's own readout (file bytes) reads slightly lower.
* WinDivert needs elevation: the GUI as Administrator for
  the built-in engine, or the service elevated when it is
  the host. If the service is later installed as a real
  Windows service under SYSTEM, its `engine-limits.json`
  lives in SYSTEM's profile — the GUI's connect-time sync
  still keeps enforcement aligned with the GUI's rules.
* This is a working integration, not a finished product:
  expect the first real-machine runs to teach us something.
