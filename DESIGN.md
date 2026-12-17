# SAQR workstation controller

This executable is the Windows workstation component of SAQR. Its job is to preserve foreground responsiveness while approved development workers keep running. Everything in this version is local to the logged-in Windows session. There is no privileged service, web API, remote control, background data upload or OS-wide power policy.

## Decisions for 0.2

| Product or reference | Evidence | SAQR decision |
| --- | --- | --- |
| [PowerToys FancyZones](https://github.com/microsoft/PowerToys/blob/main/src/modules/fancyzones/FancyZones/FancyZonesApp.cpp) | A native module subscribes to selected WinEvents out of context and tracks its registrations. | Use one foreground subscription. Keep the callback short and release the hook on the installation thread. |
| [Microsoft WinEvent reference](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook) | Out-of-context delivery requires a pumping thread and callbacks can reenter. | Coalesce notifications and post work to the existing tray loop. Check the latest foreground executable before acting. |
| [Feral GameMode](https://github.com/FeralInteractive/gamemode/blob/master/daemon/gamemode-context.c) and [example settings](https://github.com/FeralInteractive/gamemode/blob/master/example/gamemode.ini) | A separate periodic check handles client exits and upkeep. | Keep periodic reconciliation alongside events. In SAQR, the foreground match defines the session. An uninterrupted switch between matched games keeps the policy. |
| [Bitsum Process Lasso ProBalance](https://bitsum.com/apps/process-lasso/docs/algorithms/probalance/) | Temporary priority changes depend on process load, duration and exclusions. | Keep changes one level and reversible. Protect every game path from worker eligibility. SAQR still uses an explicit worker list. It does not yet infer which workers cause contention. |
| [Microsoft Edge sleeping tabs](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-policies/sleepingtabsenabled) | Activity signals help protect background work such as audio and notifications. | For future memory management, require project-specific idle and ownership signals before reclaiming resources. A hidden window alone says little about whether work is useful. |

These are design references. No third-party product source code was imported. Windows bindings come from the existing windows-sys dependency.

## Component boundaries

- src/focus.rs owns the Windows subscription, dispatch signal and transition rules. A failed registration leaves 1.5-second polling available. An event carries no trusted application identity.
- src/policy.rs parses the lists and owns the thread handles. Games take precedence over workers, including games that are currently in the background. Pausing and leaving the recognized set restore eligible threads. External priority overrides are preserved.
- src/health.rs samples system CPU time and displays machine commit. Neither metric triggers actions. CPU is the non-idle share between samples. It is distinct from Task Manager's frequency-weighted utility metric.
- src/main.rs owns the tray and lifecycle. Menu and event processing share a single thread. The menu exposes cumulative counts since launch. The hidden window caption provides local diagnostics without listing user applications.

## Limits and next experiment

A 15-second idle timer checks for missed events. While gaming, a five-second timer checks for new workers and missed exits. Windows scheduling and a busy message loop can delay these checks. Failed restores are retried every second while inactive. A real unrelated foreground window, including some overlays, ends the game policy. The app does not identify game-specific overlays yet.

An abnormal exit can leave changed worker threads below normal until the workers end. Only normal shutdown has restoration guarantees subject to Windows access and competing changes. Keep startup optional. Prioritize recovery and direct latency measurements before expanding automatic controls.

For the next policy experiment, first observe per-worker CPU over a sustained interval and compare it with foreground frame pacing and completed background jobs. Avoid restraining idle workers or guessing project ownership. Compare on the same game route and same build workload with SAQR paused and enabled. Keep the samples local and report both interactive benefit and background cost.

## Decisions for 0.3

The controller measures system busy time with GetSystemTimes and worker CPU seconds with GetProcessTimes. A worker needs two consecutive qualifying intervals. At least 80% system busy time and 0.25 CPU of worker demand must coincide. After intervention, two intervals with the host at or below 65% or the worker at or below 0.10 CPU trigger release. This gap limits oscillation. Missing data, an exited worker or a change away from the normal process class drops eligibility. No thresholds are claimed optimal.

The foreground game set still gates the policy. Unrecognized games and generic desktop overload receive no automatic priority changes. The two standard development runtime paths remain the only configured worker paths. There is no attempt to guess an active project from command lines. A busy development worker can lose throughput. A single saturated core on an otherwise lightly loaded host will not trigger this version.

Approved process handles are cached for the current game session. Discovery occurs at entry and every ten seconds. The thread snapshot runs when a worker first qualifies, then at most once per ten seconds during continuous regulation unless a new worker qualifies. This remains a system-wide snapshot. The optimization is skipping unnecessary snapshots. Current process and thread identities are rechecked before adjustment. A popup menu uses a nested Windows message loop, so controls release the active policy before showing the menu and request fresh samples on return. Memory warnings are advisory.

## GPUI decision

Consider a separate on-demand dashboard only if it helps explain which processes are being managed, why, and at what cost. Keep the controller independent of GPU rendering and any UI build chain. A user should be able to close the dashboard while normal control continues.

[GPUI for Windows](https://gpui.rs/docs/platforms/windows/) documents MSVC, a Windows SDK, Direct3D 11 and DirectWrite. The current controller uses stable GNU Rust. [GPUI crate documentation](https://docs.rs/gpui/latest/gpui/) describes its evolving pre-1.0 API. No GPUI code or package was installed for this release. Re-evaluate with a disposable dashboard prototype when the data justifies it. Compare against the current native tray for cold start, private memory, GPU wakeups, CPU at rest, build storage, and controller-only resource use after closing the window. Test on battery and AC.

## 0.4 to 0.6

The memory meter uses GetPerformanceInfo. The aggregate session history is capped at 32 intervals, rotated at focus loss after requesting restoration. No raw process data goes into the automatic history. High memory use alone never changes priorities. The third eligible executable is Bun at the exact local path. Whole VMs, system processes and embedded runtimes remain excluded.

The new active timer is one second. Two busy readings enter regulation, four relief readings release it. The process discovery interval drops from ten to five seconds on high host CPU. ToolHelp thread scans remain demand driven. A one-second sample costs more work during recognized games. The desktop heartbeat stays at 15 seconds with a healthy hook. Use bench/V06.md for the measured tradeoff.

The separate Lab process owns NVIDIA telemetry and optional PresentMon capture. No trace service, game injection or overlay is installed. The recorder uses System32-only loading, typed optional entry points from [NVIDIA nvml.h](https://github.com/NVIDIA/go-nvml/blob/main/pkg/nvml/nvml.h) and [NVIDIA event masks](https://docs.nvidia.com/datacenter/dcgm/latest/dcgm-api/dcgm-api-field-constants.html). The legacy temperature entry point is optional. Neither missing telemetry nor a single thermal reading triggers control changes. The recorder can perturb a workload, so use it identically on both sides of a comparison.

## 0.7 to 0.9

The original Ready path did no scheduling under normal desktop load. Work mode uses the same reversible thread changes as gaming with its own exact-path list and stricter thresholds. It avoids process discovery until host saturation, samples the worker for three additional intervals and releases after two relief readings. This deliberately gives short jobs time to finish. The one-second desktop timer adds overhead. There is no sampling loop per process and no always-on GPU or PDH query.

Work mode treats a foreground change as a policy boundary. The current process and visible ancestors and descendants are excluded. Up to eight recently focused apps get two minutes of additional protection from their last sample. The shell does not enter that history. When a shared launcher like Explorer itself has focus, the conservative ancestor test can exempt many unrelated processes. Missing parent links and separate terminal hosts limit inference. A process seen only in the background can still be important. Pin it by removing its exact runtime path from desktop.txt if it must never slow during work. The tray can disable the work policy independently of gaming. The game set remains ineligible for any change.

The separate diagnostics process uses K32GetProcessMemoryInfo with a limited query handle and PROCESS_MEMORY_COUNTERS_EX2. No process memory contents are read. PDH uses English counter paths, with missing data represented by empty cells. WSL and Memory Compression are supplemental counters, not extra memory to add to totals. Private commit growth includes new processes and allocation bursts. Host attribution is a best-effort read-only grouping based on executable names and the visible parent chain. It never authorizes an action. We do not stop containers or evict RAM.
