# SAQR | Product plan

16 December 2026 · Proposal for review · Windows workstation first

## The promise

Open a game while your development work is running. Come back to working terminals and intact projects. Run an extended build without losing a responsive editor. Get an early warning before a drive fills up. At the end of the day, see what SAQR changed, what helped, what it cost and what still needs attention.

SAQR should make a workstation useful for longer. Hardware limits still apply. A quiet machine, maximum build throughput and a smooth game can compete for the same power and cooling. Choose the outcome that matters, measure the other costs and leave the machine alone when changes would add little.

## Where we are starting

The verified 0.35.1 baseline has a Rust tray controller, GPUI Studio, automatic and manual modes, selected worker priority control, memory checks, limited cache cleanup, drive alerts and a separate Lab recorder. Its release tests establish that these pieces work in the exercised cases. Sustained gains in WuWa, lower temperatures and better interactive performance during real builds remain open questions.

On 16 December the first drive check showed 5.32 GiB free on C: and 1.92 GiB on D:. Four recognized cache families on C: had nothing eligible. SAQR's own generated Rust files alone occupied several GiB on D:. A cleaner needs to explain which files can return, how expensive a rebuild will be and which drive benefits.

## What ships in the workstation V1.0

### 1. A trustworthy account of the machine

Group related processes into workloads using verified executable identity, creation time, parentage and explicit app integrations. Separate the editor, development services, compilers and user jobs. Treat a relationship as evidence to show a user, never as permission to control an unknown child. Track available RAM, commit, paging, disk space and latency, CPU, frame timings, and power or thermal readings when available.

Let users protect a workload, allow background work or prioritize completion even when another app has focus. Auto must respect overrides. Missing data stays unknown. A process that disappears cannot transfer its permissions to a replacement.

**Acceptance**. Replay two projects with identical executable names, a renderer behind a browser, a game launcher, a restarted worker and a denied process. No misidentified process may receive an action. Show why each group exists and allow corrections.

### 2. A PC that stays clean

Measure space by drive, explain recent changes and distinguish disk activity from actual growth. Start with the largest repeatable sources on the reference machine. Track build output, local package caches and SAQR's own files. Use supported tools for pruning. Respect active installs, open files and shared storage. Show scan coverage, last check, estimated bytes, expected redownload or rebuild and available alternatives.

- **Automatic** is opt-in for narrowly recognized disposable files. Preserve current opt-in and do not silently broaden it. Give each drive an independent reserve, cap, cooldown and stop condition.
- **Review first** for isolated build output, package caches, backups and expensive downloads. Explicitly identify the project, last reliable use and consequence. Offer an inspection step before permanent removal.
- **Protected** by default for source, unsaved work, personal folders, game saves and shaders, browser state, credentials, system files, app databases, Docker volumes and virtual disks. Age, name and duplicates alone never establish permission.
- Record candidates, actual file bytes removed, failures and the change in Windows free space separately. Show refill after a normal working day to reveal costly churn. Stop a policy that repeatedly causes large redownloads.

**Acceptance**. Test separate C: and D: fixtures including junction swaps, hard links, busy files, missing drives, incomplete scans and interruption. Prove that manual review is read-only. Verify reclaim and refill on a disposable workload. Exercise the low-space policy with simulated values, without filling the user's disk.

### 3. Coordinated work and gaming

Use one decision process across memory, disk, CPU and supported power controls. Protect foreground latency, maintain useful background throughput, and keep urgent memory checks available. Delay maintenance during games, recording and busy periods. Try the smallest reversible action and verify it. Prefer supported controls for compilers, containers and application-managed memory. Offer additional privileges only for a measured capability with explicit user approval.

**Acceptance**. Compare enabled and paused runs on a repeatable WuWa route with a concurrent fixed build, and a work session with a repeatable interactive task. Record background completion alongside foreground performance. If Windows denies tracing, show the missing permission and retain sensor data. No frame claim can pass on sensor data alone.

### 4. Prevention based on local history

Store bounded aggregates per workload and power mode. Establish a baseline only after repeated comparable sessions. Flag unusually fast drive growth, sustained memory growth, prolonged paging and performance regressions. Use conservative estimates with a range and an expiry. Suppress forecasts after long gaps, app changes and unstable samples. Begin with advisory predictions and measure false alarms before enabling preventive action.

**Acceptance**. Replay stable sessions, bursts, slow leaks, sleep, clock changes and missing readings. Measure warnings that led to an actual incident, missed incidents and warning time. Expose the reason and let users reset learned history.

### 5. Recovery, proof and the interface

The Home screen answers what needs attention, what changed and what to do next. Workloads holds user priorities. Storage explains growth and cleanup. Lab shows experiments. History gives a daily plain-language account linked to evidence. Keep the dark native UI and run the controller independently of the window.

Every temporary intervention records its purpose, original value, identity, intended duration and result. Recover after normal exit, interruption and restart without undoing somebody else's later change. Separate confirmed restoration, process exit, external override, access denied and unknown. A cleanup receipt must flag permanent deletion. Keep an accessible pause and recovery path.

**Acceptance**. Test crashes, reboot recovery, overlapping user changes, corrupted preferences and a full disk. Run for seven ordinary days with a daily check of unresolved changes, app stability and log growth before release.

## How we decide that an upgrade helps

1. Choose the primary outcome before tuning. Use frame times and 1% lows for games, input delay and completed builds for work, and net space retained after reuse for cleanup.
2. Alternate enabled and paused trials on the same power mode, workload, game route and settings. Separate warm and cold starts. Begin with five paired trials and repeat noisy results. Include a sustained run after the machine warms up.
3. Record the cost to background tasks, energy and temperatures when sensors are available. Check pauses, failed restores, dropped samples and controller overhead. Reject a change when the advantage is within normal variation or its tradeoff violates the selected priority.
4. Proposed idle targets for the reference machine are under 0.05% total CPU and under 10 MiB private memory for the controller over 30 minutes with Studio closed. Benchmark Studio, active reviews and Lab separately. Include monitoring-disabled controls where possible.
5. Publish the workload, inputs, raw results, uncertainty and recovery test with each meaningful capability. Preserve the previous working release. A small maintenance fix can ship without declaring a roadmap milestone.

## Order of delivery

| Decision point | Deliverable | Evidence needed before advancing |
| --- | --- | --- |
| First | Storage review and an action record | Two-drive fixtures, measured scan cost, understandable cleanup receipts |
| Second | Reliable workload identity and recovery | No unauthorized changes in identity, crash and restart tests |
| Third | Work and gaming policies | Repeated foreground improvement with declared background cost |
| Fourth | Early warnings and bounded adaptation | False-alarm results, recorded decisions and safe fallback |
| V1.0 | Complete local workstation controller | Sustained trial, reproducible benefits, rollback rehearsal and clear user controls |

**Status, 17 December 2026.** 0.37.0 connects the workload identity core: Auto reads the situation, finds games without a list and asks before it slows a new background program. Two-drive fixtures and per-drive reserves remain open in the first step. See [the 0.37 notes](docs/V037.md).

**Status, 18 December 2026.** 0.37.2 puts slowed background work on the efficiency cores while gaming. On the heavy test game, 1% lows rose from 32 to 55 FPS and missed frames fell from 20% to 0.3% with 12 background jobs. Below Normal priority alone made frames worse and is no longer the gaming lever. Next: frame times from ETW in 0.38. See [the 0.37 notes](docs/V037.md) and [the research](docs/RESEARCH-0.38.md).

Keep the next engineering cycle focused on the first two decision points. Avoid version targets based on elapsed time or feature counts.

## The larger SAQR project

The workstation controller becomes a shared local resource manager for other SAQR tools. A future task can describe what it needs, how long it can wait, how to pause safely and whether it may run on battery. The controller can admit, queue, slow or decline the request with a reason. The owner can cancel or change priority. Tools only receive the permissions they need.

1. **Local task queue** for builds, video renders, tests, indexing and approved maintenance. Start with one cooperative build and one interruptible render. Preserve progress and verify their output after resume.
2. **App integrations** for development environments, Docker, WSL, Blender and other tools with supported interfaces. Each integration declares what it can observe and change and how to recover. Disable integrations independently.
3. **Personal automation** for explicit routines such as working, gaming, recording or being away. Preview every new routine and show an action history. Manual overrides always win.
4. **Optional work across owned machines** only after local recovery and permission checks are reliable. Evaluate moving a compute-heavy job to a trusted machine against transfer time, energy, privacy and output verification. Require separate approval for remote execution and data movement.

The workstation product must remain useful by itself. Keep Rust, native GPUI, deterministic decisions, bounded local records, no LLM, no telemetry and no required cloud account. A privileged service, kernel driver or remote controller would each require a separate design decision and demonstrated need.

## Decisions for a later review

Which background jobs must always make progress while gaming? How much build delay is acceptable for smoother play? What per-drive reserves should be maintained once a week of growth is available? Which caches are worth keeping for offline work? Until those choices are made, preserve current user settings and keep new cleanup categories advisory.
