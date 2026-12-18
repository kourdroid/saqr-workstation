# What production tools do, and what SAQR takes from them

Written 2026-12-18 after the 0.37.1 paired benchmark showed no frame-rate gain. This PC: Intel Core i5-12450H (4 performance cores with 2 threads each, 4 efficiency cores, 12 logical CPUs), RTX 3050 Laptop GPU, 32 GB RAM.

## What each tool does

| Tool | What it does | Source |
|---|---|---|
| Process Lasso ProBalance | Lowers a background process to Below Normal only while it monopolises the CPU, marks it Restrained in the UI and logs it. Foreground boost exists but is off by default. | bitsum.com ProBalance docs and FAQ |
| Process Lasso SmartTrim | Off by default. Trims large background working sets only when RAM is genuinely scarce. The vendor advises leaving standby-list purging off. | bitsum.com |
| Feral GameMode (Linux) | While a game runs: CPU governor to performance, game I/O priority, optional renice, GPU performance mode, screensaver inhibit. Everything is restored on exit. | gamemoded(8), FeralInteractive/gamemode |
| ananicy-cpp (Linux) | A community rule table per executable (type such as Heavy_CPU) that sets nice, I/O class and cgroup. | ananicy and CachyOS rules repos |
| scx_lavd (Linux, Steam Deck era) | A scheduler that infers how latency-critical each task is from its wake and communication pattern. No per-app lists. | scx_lavd crate docs |
| Android ADPF | The game states a target frame duration and reports the actual one. The system adjusts cores and clocks until actual meets target. | developer.android.com Performance Hint API |
| Intel APO | Per-game profiles that steer game threads to the right core type on hybrid CPUs. No frequency change. | intel.com support 000095419 |
| AMD 3D V-Cache optimizer | Detects a game through Windows Game Mode and parks the second core complex so the game stays on the cache-rich one. | AMD community, hwbusters |
| Windows CPU sets | `SetProcessDefaultCpuSets` and `SetThreadSelectedCpuSets` keep threads on a subset of cores. | learn.microsoft.com CPU sets |
| Windows job objects | `JOB_OBJECT_CPU_RATE_CONTROL` gives a hard CPU cap or a min/max rate per group of processes. | learn.microsoft.com |
| PresentMon | Per-process frame times from ETW present events. Needs administrator rights or the Performance Log Users group. | GameTechDev/PresentMon |
| Windows power modes | Best performance overlay GUID `ded574b5-45a0-4f42-8737-46345c09c238`. | learn.microsoft.com power slider docs |
| Dev Drive with Defender performance mode | Microsoft reports up to 30% faster builds against folder exclusions, on one Surface Laptop 4 setup. An independent analysis says most of that comes from performance mode, not ReFS. | blogs.windows.com, learn.microsoft.com, computingforgeeks.com |
| macOS App Nap | Never applied to the front app. Throttles timers and I/O for apps that are hidden, silent and not drawing. | Apple energy guide |

## What SAQR takes

1. **Judge by the outcome, as ADPF does.** The front app's CPU share is a weak signal for a game held at a frame cap. The real signal is frame time against the target. Done in 0.37.2: Auto stops slowing when it doesn't help and tries again later, waiting longer each time. Next: read real frame times.
2. **Frame truth through ETW present events (PresentMon's method).** This lets SAQR measure FPS and 1% lows per game session, judge each intervention by frames, and show the result in Studio. **Owner decision:** reading these events needs the user in the Performance Log Users group, which takes one administrator prompt. After that SAQR stays unprivileged.
3. **Put background work on the efficiency cores (APO and V-Cache idea, done with CPU sets).** On this 12450H, moving approved background processes to the 4 efficiency cores leaves all 4 performance cores to the game. Measured 2026-12-18 against 12 background jobs: 1% low 55.8 to 57.9, game compute 11.4 to 6.6 ms per frame, missed frames 0.21% to 0. Below Normal alone made it worse (54.4). Moved into 0.37.2.
4. **Cap, don't just lower.** A job object min/max rate keeps a background job from burning the laptop's power budget, which lowers the clocks of the game's cores. Priority alone can't do that. Adopt only with a paired benchmark win.
5. **I/O and memory priority (GameMode, Process Lasso).** Set very low I/O priority and low memory priority on slowed processes, and restore both with the same receipt. Measure with a disk-heavy background job.
6. **Best performance power mode while gaming (GameMode's governor switch).** Restore it on exit and after a crash. **Owner decision:** more heat and battery drain while gaming.
7. **Known heavy programs as suggestions, not actions (ananicy idea, inside SAQR's rule).** A small built-in table (indexers, sync clients, compilers, game launchers' downloaders) only shapes the Allow / Not now question. Nothing is slowed without approval.
8. **Restraint shown where it happens (ProBalance).** Studio lists each slowed program with how long it was slowed and what it cost the program.
9. **Developer work.** Suggest a Dev Drive for the code folders, measured against the current setup before it is recommended. Keep the editor and terminal responsive while a build runs. The open owner question about builds in an editor's terminal stays open.
10. **Skip standby-list cleaners.** No controlled evidence, and with 32 GB this PC rarely hits the case they target.

## Order

| Version | Work | Proof |
|---|---|---|
| 0.37.2 | Auto rests when slowing doesn't help. While gaming, slowed threads go to the efficiency cores | Paired benchmark at heavy load: 1% low and missed frames no worse than SAQR off |
| 0.38 | Frame truth (ETW), FPS and 1% lows per game in Studio, Auto judged by frames | Matches PresentMon on the test game within 1% |
| 0.39 | CPU caps, I/O and memory priority, each behind its own benchmark | Keep a lever only if it wins the paired test |
| 0.40 | Work mode: build-aware protection, Dev Drive suggestion, restraint list in Studio | Build-time and editor-latency runs |
| later | Instant file search, storage suggestions, two-drive reserves | |
