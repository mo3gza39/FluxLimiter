# engine-probe

A standalone proof-of-concept: **per-application bandwidth limiting** on
Windows with [WinDivert 2.2](https://reqrypt.org/windivert.html). It is
**not** part of the FluxLimiter app — it exists to prove (or disprove)
that the limiting approach works before any of it is integrated.

> Status: **untested on a real machine.** It compiles cleanly
> (including clippy), but nobody has run it yet. Expect the first run
> to teach us something.

## What it does

```
engine-probe.exe <process name or exe path> <download KB/s> <upload KB/s> [minutes]
engine-probe.exe chrome.exe 500 100 10
```

* A WinDivert **FLOW**-layer handle watches flow events and learns
  which flows (protocol + local/remote address and port) belong to the
  target exe. All PIDs of the exe share **one** limit.
* A WinDivert **NETWORK**-layer handle captures non-loopback TCP/UDP.
  Packets of every *other* app are reinjected immediately; the
  target's packets go through two token buckets (download / upload,
  1 KB = 1024 bytes) and a delay queue, and are reinjected at their
  release times. If a packet would have to wait more than **2
  seconds**, it is dropped instead.
* Every second it prints the shaped rates and queue state:

  ```
  down    498.2 KB/s   up     97.4 KB/s   queued    3   dropped 0
  ```

## How to run

1. Get the artifact (or build it — see below). The folder must contain:
   `engine-probe.exe`, `WinDivert.dll`, `WinDivert64.sys`,
   `WinDivert-LICENSE.txt`.
2. Open the folder in a terminal **as Administrator** (WinDivert
   refuses to load its driver otherwise).
3. Run the command above. Start the target app (or new downloads in
   it) *after* the probe is running — see the limits below.
4. Watch the per-second line: download a big file in the target app
   and compare the shaped rate with an outside measurement
   (Task Manager, the router, a second machine).

## How to stop

* **Ctrl+C** — graceful: the queue drains (≤ ~2 s), the process
  exits, traffic flows normally again. Press Ctrl+C a second time to
  exit immediately.
* **Wait** — the probe stops by itself after `[minutes]` (default 5).
* **Close the window / kill the process** — also safe: the WinDivert
  handles belong to the process, so the driver stops diverting the
  moment the process dies. Packets sitting in the delay queue at that
  instant are lost (TCP retransmits; a download should not break).

Fail-open is the design rule: there is no state in which the probe
exits and traffic stays captured.

## Build

```powershell
# WinDivert 2.2.2 binary package (for the import library at build
# time and the DLL/SYS at run time):
Invoke-WebRequest https://reqrypt.org/download/WinDivert-2.2.2-A.zip -OutFile wd.zip
Expand-Archive wd.zip -DestinationPath windivert-pkg
$env:WINDIVERT_PATH = "$PWD\windivert-pkg\WinDivert-2.2.2-A\x64"

cargo clippy -p engine-probe --target x86_64-pc-windows-msvc -- -D warnings
cargo build --release -p engine-probe --target x86_64-pc-windows-msvc
# exe: target\x86_64-pc-windows-msvc\release\engine-probe.exe
# copy WinDivert.dll + WinDivert64.sys + LICENSE next to it.
```

CI does exactly this (`.github/workflows/engine-probe.yml`) and
uploads the ready-to-run folder as the `engine-probe` artifact.

## Known limits

* **Pre-existing flows.** The FLOW layer reports flows as they are
  established. A connection that was already open when the probe
  started may not be learned (and not shaped) until it reconnects —
  restart the target app or open a new download to be sure. Whether
  WinDivert replays existing flows is one of the things the first
  test should settle.
* **The whole machine passes through the capture loop.** Only the
  target's packets are delayed, but every non-loopback TCP/UDP packet
  is captured and reinjected. The overhead is small; a probe crash is
  still fail-open (see above), but don't leave it running unattended
  for hours during the first tests.
* **Limits are wire bytes.** Packet sizes include IP/TCP headers, so
  the app-level speed you see (e.g. in a browser) reads a few percent
  below the configured limit.
* **Burst = 1 second.** Each bucket starts (and refills) with one
  second's worth of credit, so a transfer can burst at full speed for
  roughly the first second before the pace takes over.
* **IPv6 extension headers** are not parsed; such packets pass
  unshaped. Plain IPv6 TCP/UDP is shaped.
* **UDP is delay-shaped.** Delaying UDP adds jitter; real-time apps
  (voice, games) may react badly even at generous limits.
* **Loopback is never captured** (filter + per-packet check), so
  localhost traffic and local proxies are untouched — which also
  means traffic routed *through* a local proxy is attributed to the
  proxy, not the target.
* **PID reuse.** Flow entries are removed when the driver reports the
  flow deleted; a recycled PID could theoretically inherit a stale
  entry until that flow closes.
* WinDivert is **LGPLv3/GPLv2** (its license ships in the artifact).
  Fine for this personal proof-of-concept; re-check before any
  distribution.
