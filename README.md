<p align="center">
  <img src="docs/assets/banner.svg" alt="SAQR: workstation controller for Windows" width="100%">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20x64-0078D4.svg" alt="Platform: Windows 10/11 x64">
  <img src="https://img.shields.io/badge/Rust-stable%20%C2%B7%20edition%202024-dea584.svg" alt="Rust stable, edition 2024">
  <img src="https://img.shields.io/badge/version-0.37.2%20preview-f0bb68.svg" alt="Version 0.37.2 preview">
  <img src="https://img.shields.io/badge/telemetry-none-43d8a4.svg" alt="No telemetry">
</p>

**SAQR is an open-source Windows workstation controller written in Rust.** It keeps approved background work from stealing frame time while you game, lowers background interference on a busy CPU, warns before memory or disk space runs out, and shows you exactly what it changed and why.

No telemetry. No network calls. No language model. No overlays, injection, drivers or administrator rights.

> **Status: early public preview (v0.37.2).** SAQR is a working Windows 10/11 x64 application with a tray controller, an optional Studio dashboard and a Lab diagnostic tool. It is under active development; [the roadmap](#roadmap) lists what is still missing. Read [Measured results](#measured-results), including what did **not** work.

---

## Why SAQR is different

Most "game booster" tools either kill background apps, disable Windows services, or apply undocumented tweaks and leave you guessing. SAQR does none of that. Its approach is narrower and fully reversible:

- **Efficiency cores instead of guesswork.** On hybrid CPUs, while a game is running, approved background *threads* are moved to the efficiency cores so the game keeps the performance cores. In our tests this mattered: simply lowering background priority made frame pacing *worse*, while placing those threads on efficiency cores nearly halved the test game's frame compute time.
- **Approval, not ambush.** SAQR only slows workloads whose exact executable paths you allow. A new background program that keeps using CPU while the machine is busy gets **one question** on Home. Games are never suggested, never approved and never slowed.
- **Reversible by design.** Every adjusted thread is recorded before anything changes. SAQR restores threads when the game leaves focus, when it exits, when you pause, and after a crash or forced kill on the next start. Nothing is written to the registry or to CPU, power or fan settings.
- **Honest measurements.** The project publishes negative results, separates synthetic benchmarks from real games, and labels unverified claims as unverified. See [What did not work](#what-did-not-work).
- **Quiet by default.** No telemetry leaves the machine, no network calls are made, no LLM or overlay is involved. Runtime state is plain local CSV/TXT files you can inspect or delete.

## Measured results

These are the numbers from the shipped v0.37.2 benchmark ([docs/V037.md](docs/V037.md)). Read the caveats before quoting them.

**Setup.** A synthetic heavy test game (12 ms of work per 16.7 ms frame, not a commercial title), against background worker jobs on a hybrid CPU laptop (Intel Core i5-12450H, 4 P-cores + 4 E-cores, 32 GB RAM, NVIDIA RTX 3050 Laptop GPU). 5 alternating SAQR-off / SAQR-on pairs per load, machine otherwise idle.

| Background jobs | Average FPS off → on | 1% low off → on | Missed frames off → on | Game compute per frame off → on | Background work done with SAQR on |
| --- | --- | --- | --- | --- | --- |
| 8 | 59.80 → **60.00** | 39.66 → **58.19** | 2.9% → **0%** | 11.85 → **5.57 ms** | 41% less |
| 12 | 53.20 → **60.00** | 31.91 → **55.49** | 20.2% → **0.3%** | 15.91 → **7.17 ms** | 53% less |

**What the numbers mean.** With SAQR on, the test game's worst frames improved sharply and missed frames dropped to near zero, while the background jobs still finished but did less work in the same time.

**What to keep in mind:**

- The test game is synthetic. **SAQR has not yet been measured on a real game.** v0.38 adds frame-based measurements in Studio.
- The background jobs are deliberately slowed, so the reduced background throughput is the expected cost, not a side effect to hide.
- The machine ran slower overall that afternoon than in an earlier morning run, so compare off and on **within a row**, not across rows.
- Raw benchmark files are kept by the maintainer and are not in this repository.

### Controller cost

| What | Measured | Target | Result |
| --- | --- | --- | --- |
| Idle cost (60 s sample, Studio closed) | 0.059% of machine CPU, 13.3 MiB working set (3.9 MiB private) | < 0.05% CPU, < 10 MiB | Missed slightly |
| Listing 575 processes | 8–13 ms in Windows (~0.1 ms in SAQR), every other second and only at ≥ 45% CPU or while regulating | 3 ms | Not achievable with this Windows API |
| One million Auto decisions | 151–367 ms total | n/a | n/a |

## What did not work

We are keeping the failures in the open because they explain the design:

- **Lowering priority alone hurt heavy load.** In the v0.37.1 heavy test, setting background threads to *Below Normal* made the game's 1% low worse (54.3 → 49.7 at 8 jobs; 54.2 → 39.8 at 12 jobs) and raised the game's own compute time, because Windows moved game threads onto the slower efficiency cores.
- **A lever test isolated the cause.** With 12 background jobs, no change gave a 55.8 1% low and 11.40 ms game compute; priority alone gave 54.4 and 12.21 ms; **placing background threads on the efficiency cores gave 57.9 and 6.63 ms**. v0.37.2 therefore uses efficiency-core placement while gaming and keeps Below Normal only as SAQR's marker that it changed a thread.
- **No gain when the game already held 60 FPS.** The v0.37.1 paired run showed no frame-rate improvement at light load, because the test game was already at 60 FPS and there was nothing to recover. v0.37.2 stopped treating a game's core count as a signal, and v0.38 will judge by actual frames.
- **EcoQoS on top added no benefit** and is not used.

## Features

### Gaming and background workloads

- **Auto mode** reads the situation and applies different limits for gaming, coding, creative work, everyday use, reading and being away. Decisions are fixed rules. When slowing background work fails to give the foreground app more processor time three times in a row, Auto waits for a higher load before trying again.
- **Game detection without a list.** Engine files next to the program, or a full-screen program inside a Steam or Epic library, count as a game for observation. Explicit `games.txt` entries enable the full policy and automatic recording.
- **Efficiency-core placement while gaming.** On hybrid CPUs, slowed threads are placed on efficiency cores via `SetThreadSelectedCpuSets`. Restore, focus change and crash recovery clear the placement. Threads that chose their own core affinity are left alone.
- **Fast recognition.** A new foreground window is checked every second for 10 seconds, so a game that goes fullscreen shortly after taking focus is recognised quickly (before v0.37.2 this could take up to 15 seconds).
- **Background advisor.** A background program that keeps using the processor while the PC is busy gets one question on Home. **Allow** adds its exact path to `workers.txt` and `desktop.txt` (both saved or neither). **Not now** hides it for 30 days. Games are never suggested and Allow refuses anything that looks like a game.
- **Crash recovery.** Before lowering anything, SAQR writes the exact threads to `saqr-lowered.txt`. After a crash or forced kill, the next start restores those threads and logs it in Activity. If the file cannot be saved, nothing is lowered.

### Memory

- **Early warning** when available RAM or Windows commit stays low, using separate forecasts for each so a warning can appear before performance drops.
- **30-second memory check** that samples private RAM four times and flags app groups that keep growing, plus qualifying desktop apps holding ≥ 512 MiB with almost no CPU use. Low CPU use is not proof that an app is safe to close.
- **Memory diagnosis** (Lab) records page traffic, commit, WSL and Memory Compression counters to local CSV/TXT reports.
- **Optional relief: one click, one worker.** After four samples, SAQR may offer to trim the working set of a single approved idle desktop worker (≥ 512 MiB held, ≤ 0.3 CPU-seconds used). The offer expires in 60 seconds, re-checks the process before acting, and has a 10-minute cooldown. SAQR never trims automatically, never kills processes and never shuts down WSL.

### Storage

- **Always watching free space** on fixed local drives (C: and D: on the reference machine) once a minute, or about twice a minute below 30 GiB. Alerts on rapid loss and projects crossing 10 GiB within an hour from recent decline.
- **Scan now** compares locations against the previous complete measurement. Growth is only shown between two complete measurements; interrupted scans never overwrite a good baseline. Only aggregates and the last cleanup result are written to `storage-report.txt`; no file lists are kept.
- **Cleanup receipts.** Every cleanup appends what was removed, whether it stopped early, and how much space came back about a day later, to `storage-receipts.csv` (newest 64 kept).
- **Opt-in automatic cleanup, off by default.** Only when C: has < 10 GiB free, the machine has been idle for 2 minutes, CPU is below 75%, and all four recognised cache types have a fresh complete measurement. It handles four cache types only (Node compile output, Jest transform/index files, Go build cache entries and versioned Expo Go APK downloads) and requires files to be at least 14 days old by both creation and modification time, and caps each pass at 4,096 files and 1 GiB. Every file passes exclusive-handle, path, metadata and hard-link checks. Nothing is ever deleted on D:. SAQR does not empty the Recycle Bin, prune containers, remove shaders or clean project folders.
- **Review folders** (on demand, metadata only, never deleted) inspects selected temporary build folders plus `%LOCALAPPDATA%\npm-cache` and `target\debug`. The full list of what is and is not touched is in [the manual](docs/MANUAL.md#storage).

### File search (preview)

[`find/`](find/README.md) is a standalone file-name index and CLI, not yet wired into the controller or Studio. It walks NTFS drives without administrator rights, skips junctions and symlinks, and keeps every name in flat arrays. On a drive with 5.4 million files and folders it built the index in about 61 seconds, uses about 46 bytes per entry in RAM, loads in about 0.4 seconds and answers most multi-term queries in about 1 ms (up to about 4 ms for very broad ones). Matching is case-insensitive for accented letters too. Saved indexes are checksummed and replaced atomically. A like-for-like comparison against Everything has not been run yet.

### Lab, history and explanations

- **Frame recording for your games.** Automatic recording for configured games writes `seconds.csv`, `windows.csv`, `moments.csv`, `sensors.csv`, `session.csv` and `summary.txt` to a `captures/game-*` folder. Read **Average FPS**, **1% low** and **0.1% low**, dropped presents and on-screen cadence.
- **Context around slow frames.** The slowest frames are paired with nearby focused system readings within 1.1 seconds. That is a clue for what to investigate, never proof of a cause.
- **Replay existing captures.** `saqr-lab.exe timeline .\frames.csv <pid> .\new-report` replays a PresentMon v1 CSV; `saqr-lab.exe analyze` works on PresentMon output directly.
- **Heat checks** (NVIDIA device 0, 30 s, on demand) for peak temperature, average power and reported slowdowns. No CPU temperature, fan RPM or machine-wide power is inferred, and no cooling settings are changed.
- **Plain-language recaps and history.** Overview says what SAQR is doing and why. History keeps the latest 5 recaps and 14 daily totals in `saqr-daily.csv`: durations and counters only, no application names or process IDs.
- **Docker and WSL inspection** reads local Docker Desktop container stats and WSL memory counters on request.
- **Modes:** Auto, Work, Gaming, Only when a game is focused, plus Pause & restore and Resume from the tray.

### SAQR Studio

The optional dashboard is a native Rust UI built with GPUI 0.3. It shows Overview (controller state, live CPU/RAM chart), Apps, Activity (last 64 events), Memory, Storage (growth, receipts, cleanup) and Lab. Studio talks to the controller over a versioned local named pipe; both sides verify the other's path and process identity. Closing Studio leaves the controller running. The tray app works fully without Studio.

## How it works

```
┌──────────────────────┐   local named pipe    ┌──────────────────────┐
│  saqr.exe  (tray)    │◄─────────────────────►│  saqr-studio.exe     │
│  the controller      │                       │  optional GPUI UI    │
└──────────┬───────────┘                       └──────────────────────┘
           │ Win32 process & thread APIs
           ▼
  approved background threads ──► efficiency cores while gaming
           │
           ▼
  saqr-lab.exe   optional frame / sensor / memory recorder
```

- **The controller owns every change.** Studio only reads snapshots and posts explicit commands. A single-instance mutex prevents two controllers (including the legacy C++ reference `controller.cpp`) from managing threads at once.
- **Only exact paths are eligible.** `games.txt` lists game executables; `desktop.txt` lists work-mode workloads; `workers.txt` lists approved background workloads. Files are UTF-8, one full local path per line, no quotes, `%ENV%` variables expanded, `#` starts a comment. No wildcards.
- **Protection around the foreground.** The foreground process, its visible ancestors and descendants, and recent foreground PIDs (120 seconds) are excluded. The Windows shell is not treated as "recently used".
- **Sampling is adaptive.** Process lists are read every other second and only when CPU is at 45% or higher or something is already slowed. Decisions use hardware readings and whole-process CPU time; demand thresholds differ by mode and profile, and missing or stale readings clear demand rather than guess.
- **Everything local.** Configuration and state live beside the executable: `games.txt`, `desktop.txt`, `workers.txt`, `saqr-lowered.txt`, `saqr-daily.csv`, `saqr-sessions.csv`, `storage-report.txt`, `storage-receipts.csv`, `captures\`.

The full rules, thresholds and file formats are documented in the [operating manual](docs/MANUAL.md).

## Quick start

### Requirements

- Windows 10 or 11, x64.
- A recent stable [Rust](https://rustup.rs/) toolchain (edition 2024; tested with Rust 1.100).
- Visual Studio Build Tools with the **Desktop development with C++** workload (MSVC linker).
- No administrator rights are required at runtime. Optional: membership in the built-in **Performance Log Users** group for frame tracing (sign out and back in once after joining).

### Build and test

From PowerShell in the repository folder:

```powershell
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked --release
```

This produces `target\release\saqr.exe` (tray controller) and `target\release\saqr-lab.exe` (optional diagnostics and frame tool). `.\build-saqr.ps1` runs the same checks and copies both beside the existing installation; exit the tray app first.

### Run

Launch `saqr.exe` as your usual Windows user. It starts in **Auto** and lives in the notification area. Right-click the tray icon for Pause and restore, Resume, Open configuration folder and Exit and restore.

1. Optional: create a Startup shortcut so the controller launches when you sign in.
2. Optional: add your game's actual foreground executable (not its launcher) to `games.txt`, for example:

```text
# One full local path per line. %ENV% variables are expanded. # starts a comment.
%ProgramFiles(x86)%\Steam\steamapps\common\Example Game\Binaries\Win64\Example-Win64-Shipping.exe
```

3. Optional: add or review background workloads in `workers.txt` and work-mode apps in `desktop.txt`. The default lists cover Node, Python and Bun. Use **Open configuration folder** from the tray, edit, then relaunch the controller.

Verify the build with `.\saqr-lab.exe sensors 10` or `.\saqr-lab.exe memory 30` from the app folder.

### Studio (optional UI)

Studio is a separate Cargo project using GPUI 0.3 and the same MSVC toolchain:

```powershell
.\studio\build.ps1
```

`studio\env.ps1` locates Visual Studio Build Tools and the Windows SDK automatically. Copy `studio\target\release\saqr-studio.exe` next to `saqr.exe`, then run `.\studio\shortcut.ps1` to create a per-user Start menu shortcut.

> No prebuilt binaries or releases are published yet. Build from source for now.

## Privacy and safety

- **No telemetry and no network calls.** SAQR makes no outbound connections and has no analytics, accounts or update check.
- **No language model.** Every decision is fixed, reviewable code.
- **No invasive hooks.** No overlays, no game injection, no screenshots, no keystroke capture.
- **Local files only, minimal by design.** Storage scans keep aggregates, not file lists. Daily history has no app names or process IDs. Detailed Lab captures stay in `captures\` until you delete them and are separate from the small automatic history.
- **Reversible.** No permanent CPU, registry or power settings are written. Exit and restore, or remove the executable to uninstall. `controller.cpp` is a legacy C++ reference and is not part of the Rust build.

Found a security issue? Please report it privately. See [SECURITY.md](SECURITY.md).

## Roadmap

SAQR's larger plan is described in [SAQR-PLAN.md](SAQR-PLAN.md). The next milestones:

- **v0.38: judge by frames.** Use real FPS and 1% lows recorded in Studio to decide whether tuning helped, instead of CPU share.
- **v0.39: harder limits.** CPU caps for background jobs, plus disk and memory priority.
- **v0.40: work mode and Dev Drive.** Deeper build/workload tuning and storage guidance.
- **Later:** live file-index updates, a search box in Studio and storage suggestions. The file-name index itself is already in [`find/`](find/README.md) as a preview library and CLI.

These are proposals, not shipped features. The current release is **v0.37.2**.

## Documentation

- [Operating manual](docs/MANUAL.md): every feature, threshold, file format and limitation.
- [v0.37 changes and measurements](docs/V037.md): what changed in 0.37, benchmark tables and known debt.
- [v0.36 audit and verification](docs/V036.md): independent review findings and fixes.
- [Product plan](SAQR-PLAN.md): the longer-term vision, success criteria and open questions.
- [Design notes](DESIGN.md): prior art and platform references.
- [0.38 research notes](docs/RESEARCH-0.38.md): what production tools do and what SAQR might take from them.

## Contributing

Contributions are welcome: code, documentation, testing on other Windows machines and honest benchmark reports are all valuable. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.

If SAQR is useful to you, **a star helps other people find it** ⭐

## License

[MIT](LICENSE) © SAQR contributors.
