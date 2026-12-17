# SAQR 0.36.0 | Windows workstation controller

Native Rust tray app for this laptop. The C++ reference WorkstationController.exe shares its single-instance lock. Run SAQR.exe as your usual Windows user. It starts in Auto. A per-user Startup shortcut launches the controller on this PC. A second copy in the same login session exits.

[Workstation V1.0 and the larger SAQR plan](SAQR-PLAN.md) describes proposed work, success criteria and what is still unverified.

## Storage

Open **Studio > Storage** or select **Review storage** on Overview. The controller watches the fixed local drives C: and D: even with Studio closed. It checks free space once a minute, or about twice a minute if either falls below 30 GiB. The rolling 30 minute window resets on missed samples over two minutes apart. A loss of 2 GiB raises the warning level. Three consecutive intervals losing at least 64 MiB per minute can project crossing 10 GiB within an hour using the slowest decline. Estimates assume the same pace continues. Rapid loss and low space are separate reasons to check. The projection never authorizes deletion.

**Scan now** compares selected locations against the previous complete scan. The helper runs in the background at startup, roughly hourly below the reserve and every six hours otherwise. Low space and rapid loss can trigger an earlier review. Checks pause during a configured game, manual Gaming, Lab recordings and controller pause. Automatic scans yield to high CPU usage. The walk has a 60 second budget and 400,000 entry limit. Each location keeps its own last complete measurement, and an interrupted scan never overwrites one. The next scan starts with the locations tried least recently, so a slow folder cannot starve the rest. Growth is shown only between two complete measurements of the same location. Only aggregate measurements and the last cleanup result go into storage-report.txt beside SAQR. No file list is kept. Use **saqr-studio.exe --storage-report** for the local numeric feed.

The sizes are logical bytes. The biggest increase is a clue about where to look, not proof of which process wrote data. Docker’s virtual disk is attributed to its resolved drive. Code indexes, NVIDIA installer staging, history databases, Docker and SAQR recordings are monitored only. SAQR does not empty the Recycle Bin, prune containers, remove game shaders or clean arbitrary project or temporary directories.

**Automatic cleanup starts off.** Studio remembers opt-in in storage-auto.txt. If enabled, C: must have less than 10 GiB available, at least 64 MiB in candidates, two minutes without input, CPU below 75% and at least a day since the last cleanup. All four caches must have a complete measurement from the last 24 hours, or the last 10 minutes for manual cleanup. Every cleanup leaves a receipt in storage-receipts.csv, shown under Cleanup receipts in Studio. It records what was removed, whether it stopped early, and how much came back about a day later. The newest 64 are kept. The four recognized caches are Node compile output, Jest transform and index files, Go build cache entries and versioned Expo Go APK downloads. Both file creation and modification must be at least 14 days old. Removing cache files is permanent and can cause future rebuilds or downloads. Each pass is limited to 4,096 files and 1 GiB. Each file must pass exclusive handle, path, metadata and hard link checks. The last cleanup reports removed file sizes separately from the observed free space change. Other apps can write during the same interval. No automatic deletion on D: is implemented.

**Check for 5s** compares two process snapshots. SAQR also requests this check after rapid space loss or a short forecast, at most once per 15 minutes automatically. The top five names combine matching processes by executable name. Windows counts more than disk traffic in process writes. Use the separate physical disk rate and drive space changes for context. Short-lived and inaccessible processes can be missing. The controller keeps the results in memory. Use **saqr-studio.exe --storage-insights** for a local status summary.

**Review folders** inspects selected temporary build folders, npm _npx and uv builds-v0 on demand. It also checks this laptop's D:\DevCache\npm\_npx and _cacache plus D:\Projects\WorkstationController\target\debug using metadata only. The review reserves time and entries for later folders, reports partial totals and hides unmeasured zeroes when a budget is exhausted. These locations never feed the automatic cleanup list. Clearing download caches can require network access later. Clean SAQR debug builds only after development has stopped. Totals are logical file sizes. Shared files may cost less physical space. It skips linked directories and limits the walk to 300,000 entries and about 15 seconds. A folder with no recent changes can still be in use. Selected build files of matching name and size are compared against a first example with a 128 MiB read budget. This check cannot find every duplicate. Neither check deletes files.

**When SAQR waits**. Gaming, Lab recording, pause, critical memory pressure and active memory checks hold storage jobs. Automatic folder work also waits when CPU usage reaches 75%, SAQR is managing priorities, memory is tight or readings are missing. Routine automatic memory reviews yield to storage jobs, games, recording and busy CPU. Severe memory pressure (under 2 GiB available or at least 95% committed) takes priority. Lightweight free space readings continue.

See [0.36 audit and verification](bench/V036.md), [0.35 verification](bench/V035.md) and [0.31 verification](bench/V031.md).

## Game performance

Lab records physical disk read and write speeds and average response times alongside memory and paging. For a slow frame in a ten-second window it checks the nearest in-focus sensor sample within 1.1 seconds. Overlap is a clue, never proof of a cause. Windows may decline frame tracing while sensors still work.


Open **Studio > Lab**. Automatic recording is on by default. Focus a game configured by exact path in games.txt, including Wuthering Waves on this laptop. Auto, Gaming and Games only can record. Manual Gaming by itself never starts recording a desktop app. Pause, switch to Work, exit the game or disable auto recording to finish. The switch is saved in game-recording.txt next to the tray app. Manual timed tests take precedence when armed. A new automatic recording can start after a manual test ends. No overlay, game injection, screenshots, keystrokes, LLM or network calls are needed.

On Windows, the recording process needs trace access. If you just joined Performance Log Users, sign out of Windows and sign back in once. Group membership alone cannot guarantee a successful capture. A denied trace leaves system readings and a status message. Missing values are never filled using estimated FPS. The separate Lab process can wake a discrete GPU. There is no automatic change to game or display settings.

The overview links to Lab during play. Read **Average FPS** for overall pace. The **1% low** converts the average time of the slowest 1% of intervals to FPS. **0.1% low** uses the slowest 0.1%. Both round the number of intervals up and need at least 100 and 1,000 intervals respectively. The app row includes dropped presents. On screen uses available positive display-change intervals on non-dropped presents. The longest frames are paired with nearby focused system readings within 1.1 seconds. These can suggest what to investigate but do not prove why a game slowed down.

Each automatic session creates a local captures/game-* folder until you delete it. Open it from Lab using **Open timeline files**. Lab lists the ten newest reports. You can find older ones in the captures folder. The automatic recorder streams frame data into memory and writes these summaries:

- seconds.csv and windows.csv contain one-second and ten-second buckets with samples. Elapsed time and UTC Unix milliseconds refer to the start of each bucket. The slowest frame's worst_at_ms is relative to the recording start. Read the last full bucket during play and session.csv after exit for totals. A short final bucket can be partial.
- moments.csv lists the slowest app interval from each ten-second window with its UTC timestamp, system readings and priority changes. summary.txt highlights the three longest. sensors.csv has the approximately one-second CPU, GPU, RAM, paging and SAQR timeline. Page reads can include mapped files. Missing samples stay blank.
- Timing uses the Windows performance counter anchored to UTC at recording start. Focus is sampled every 250 ms. Quick focus changes can be missed. Longer switches leave gaps. The recorder excludes intervals crossing a detected return to the game and uses the busiest swap chain in each ten-second window. A capture ends after four hours and can restart if still playing. The frame parser caps each recording at four million input rows. A limit or error can leave partial windows.
- To replay a simple PresentMon v1 CSV with TimeInSeconds, run **.\saqr-lab.exe timeline .\frames.csv 1234 .\new-report** with the game process ID and a new output folder. Replays have relative time only. The live game recorder expects a controller-owned input pipe and stops when it closes.

See the [0.30 verification notes](bench/V030.md).

## Priority changes

Studio separates finished work, changes made elsewhere and outstanding changes. New game records include these counts. Older incomplete records stay marked as incomplete. A failed handle check stays pending.

## Early memory warning

SAQR watches available RAM and memory promised by Windows separately. Three consecutive windows of at least five seconds must all exceed or meet 1.5 GiB/minute and project a warning within a minute at the slowest recent rate. A warning can start a read-only review with a ten-minute cooldown. Missing data or a changed Windows limit resets the forecast.

## App memory history

Up to six successful checks contribute to a local rolling list of growing app groups. Compare private RAM, Windows commitments and helper changes separately. Starts, exits and inaccessible processes can affect totals. The Apps tab also groups compiler and runtime memory under likely launchers. These approximate family labels never authorize a scheduling change.

## Optional memory relief

After four samples, Memory may offer a single approved desktop worker that held at least 512 MiB of private RAM throughout and used at most 0.3 CPU seconds. Only a click requests a working-set trim. The offer expires after 60 seconds. SAQR checks creation time, CPU activity, process path, session, foreground family, recent desktop activity and size again. A ten-minute cooldown follows a request. Reloading pages can cause delays. This cannot reduce committed allocations. No automatic trim, process termination or WSL shutdown.

## Adaptive checks

While Studio is open, Apps and Memory refresh process totals every eight seconds with comfortable headroom and every two seconds near pressure or during a review. History refreshes every four seconds. The controller keeps its own timer. Under 2 GiB available or at least 95% committed can bring a check forward after two minutes. Another critical check requires recovery and a ten-minute gap. Activity groups released priorities by PID. A failed priority check remains pending and surfaces the Windows reason.

## Time in focus

Open History to see which kinds of apps were in front since SAQR started, how long the processor was busy and how much of that time background work ran at a lower priority. SAQR counts a busy interval when CPU use reaches the current profile threshold. It counts an adjustment only if it was already in effect during that interval. An adjustment can continue briefly while the processor cools down, so total adjustment time can be longer. The breakdown excludes pauses, disabled profiles, missing readings, gaps over three seconds and uncertain transitions. It measures focus, including time when you might be away. It cannot measure time saved or extra frames.

Only six category totals and two duration counters stay in memory. Restarting SAQR resets them. Existing game recaps and daily totals still use local files. The Studio command **--time-report** prints the current counters in milliseconds followed by the plain-language summary.

## Heat checks

In Lab, select Check for 30s to record the NVIDIA GPU once per second. The latest GPU result among the ten recent reports shows the peak observed temperature, average of valid power readings and slowdowns reported by NVIDIA. Game recordings also include this check. Missing data remains unavailable. Checks can wake the GPU. The tray does not poll GPU sensors. No CPU temperature, fan RPM or laptop-wide power estimate is inferred. No cooling settings change.

## Memory check

Open Memory and select **Check for 30s**. The tray also starts a check when at least 80% of physical RAM is in use, under 5 GiB is available, or the Windows commit level reaches 85% for 15 seconds. The 80% threshold starts inspection early. A low-memory warning still uses the latter two criteria. Automatic checks normally wait ten minutes between starts and pause with the controller. A check already started can finish after Studio closes. The latest result lives in the tray process and is cleared when the controller restarts.

The check takes four private RAM readings ten seconds apart. It checks steady growth only for groups with the same visible processes, checking process IDs and creation times. It highlights the largest increase when each interval grows by at least 1 MiB and the total grows by at least 64 MiB. It also flags the largest qualifying desktop app using at least 512 MiB with at most 0.3 seconds of processor time during the check. Low CPU use does not prove an app is safe to close. Shared pages, inaccessible processes and changing groups limit coverage. WSL and Windows compression are shown separately when counters are available. Changes in Windows available RAM reflect all workloads.

**Tray only** exits Studio while the controller stays active. Reopen Studio from the notification area or Start menu. SAQR never closes other apps, clears caches or shuts down containers. The separate Lab memory recording still writes a diagnostic to disk on explicit request.

## Plain-language recaps

Overview explains what SAQR is doing and why. During a game, the right side summarizes the current focus interval. When you switch away, SAQR shows the last completed game. Select Since startup for the full controller session. History shows the latest five recaps and 14 daily totals. Activity holds the detailed counts and scheduling rules.

Recaps come from local measurements and fixed sentences. A low-memory period starts on a warning and ends at the next healthy reading. Missing readings never count as recovery. Time is counted once across overlapping changes, ignoring sampling gaps over 20 seconds. SAQR only confirms a full restoration when every change in the interval has a recorded reversal and none were inherited or lost. Game focus can include menus, loading or shader compilation. An Alt-Tab or pause can split a session. Older rows are retained without inventing the missing counts.

## Daily history

History keeps the last 14 observed local dates in saqr-daily.csv next to the controller. The newest recorded day appears above the table. Observed time excludes gaps longer than 20 seconds. Each interval counts toward the previous sample's date and state. Game time requires a configured game in focus. Managing time requires an actual priority change still in effect. Low memory means under 5 GiB available or at least 85% committed. Durations can overlap. The peak CPU and minimum available RAM are sample extrema.

The controller saves totals at day rollover, after an intervention, about once per minute and on normal exit. A crash can lose the current unsaved interval. The daily file contains no application names or process IDs. An unreadable file at startup disables history recording and is preserved for inspection. To reset history, exit the controller from the tray and rename saqr-daily.csv before relaunching.

## Inspecting Docker and WSL

In Memory, select Inspect memory to read local Docker Desktop container stats and WSL memory counters. Refresh the snapshot to measure the change in available Windows RAM. Other workloads also affect this number. Container and Linux measurements overlap. This inspection uses the local Docker Desktop pipe and checks the running distributions before reading Linux counters. SAQR runs locally with fixed rules and uses no language model.

## Workload recognition

Overview shows the foreground executable category next to the scheduling state. Development, build tools, creative apps, terminal, browser and virtualization are groups inferred from exact executable names. A tool name alone cannot establish that a render or build is active. Only configured game paths activate automatic Gaming. Click CPU or RAM to switch the 90-second chart.

## Choosing a mode

**Auto** starts with desktop rules and switches to gaming thresholds when a configured game has focus. **Work** keeps the desktop profile even for a game. **Gaming** uses the gaming thresholds immediately for approved background workers. If no configured game has focus, Gaming keeps foreground and recent-app protection. Only a real configured game starts a game session. The tray also offers **Only when a game is focused**. Choosing a mode while paused prepares the selection for Resume. Choose Auto to hand decisions back to SAQR. Mode and session counters reset on controller restart. Closing Studio leaves the controller and its current selection running.

**What SAQR did** in Activity shows actual priority changes since controller startup. An intervention is one period when at least one thread was recorded under management. Total time is observed wall time across these periods, counted once regardless of the number of threads. A thread can be lowered more than once. Activity separates successful normal-priority restorations, threads that ended or became inaccessible, and external overrides. Changes are attributed to the current foreground context. SAQR does not claim a CPU saving or frame rate gain based on these counts.

Memory shows a warning at low RAM or high commit, and flags a drop of at least 1 GiB over a 15 to 30 second window when availability is below 8 GiB. The change is an observation. Hosts for Node, Python and Bun are inferred from executable ancestry. Memory checks do not terminate apps, force WSL to quit, or flush caches.

## SAQR Studio

Open **SAQR Studio** in the Start menu or select **Open SAQR Studio** from the tray. Launching the window a second time brings the existing instance forward. Choose **Start controller** if SAQR is offline. Closing Studio exits its process and keeps the tray controller running. Studio opens on demand. **Pause & restore** and work mode changes apply to the current controller session.

- **Overview** shows the controller state, the latest sample, and up to 90 seconds of CPU and physical RAM. The plot fills as measurements arrive. Game-only standby or pause can space samples 15 seconds apart. The right edge represents the latest sample. Managed threads are threads SAQR lowered. Tracked and busy counts refer to workers.
- **Apps** shows adjusted PIDs and private RAM or private commit grouped by executable. Restricted processes and exits are counted separately. These readings exclude shared pages. Windows counters for WSL and memory compression can overlap other readings.
- **Activity** keeps the last 64 events in controller memory. Focus changes can end a game session. Inspect activity after switching to Studio.
- **Memory** flags less than 5 GiB available or at least 85% commit. Commit is the system allocation against the Windows commit limit. It is different from physical RAM. A 30-second diagnostic records paging and memory changes.
- **Lab** arms or cancels a gaming capture, starts memory diagnostics and opens the ten most recent local summaries. An armed 60 second test runs to completion once triggered. Automatic sessions have a separate switch.

Studio reads a versioned, length-prefixed local named pipe. Both executables check their sibling's path and process identity. A worker thread exchanges snapshots and posts explicit commands to the tray. The controller owns priority changes. The dashboard skips process walks on Overview, Activity and Lab. Minimizing suspends its sampling loop. Closing the window releases the UI process. Running without Studio requires only the tray app and the configured files, with Lab optional for diagnostics.

See the [memory check benchmarks](bench/V017.md) and [recap checks](bench/V0161.md).

## Controls

Look in the notification area or its hidden icons. Hover for state, number of lowered threads and available RAM. Click the icon for Pause and restore, Resume, Open configuration folder or Exit and restore. Opening the tray can take focus away from the game. The menu shows the installed version, event or fallback mode, system CPU activity over the last sample interval, committed memory against its limit, foreground updates, cached workers, restrained processes and separate process and thread scan counters. CPU displays sampling until two samples are available. Focus updates are coalesced and do not necessarily represent every window change. No telemetry leaves this laptop. The last 32 game focus intervals of at least two observed seconds or with a recorded priority change are saved beside SAQR in saqr-sessions.csv on focus loss, pause, menu entry or normal exit. Each row has a UTC Unix end time, duration, sample mean and peak CPU, minimum available memory, peak commit percent, memory pressure sample count, peak tracked and busy workers, peak number of lowered threads and regulated sample count. Initial CPU readings spanning desktop time are excluded. Blank fields mean unavailable. Alt-tab splits sessions. These are controller measurements, not frame rates. Delete the CSV with SAQR closed to clear it.

## Record gameplay on demand

Click **Record 60s on next game focus**, then switch back to a configured game within five minutes. Click again to cancel before focus. This works while paused for a baseline. One optional hidden saqr-lab.exe runs independently to completion. It writes a new folder under captures next to the program. The tray can be closed during capture. Choose Open configuration folder and look inside captures for summary.txt and sensors.csv. Detailed captures are retained until deleted and can include the game PID and executable name. They are separate from the small automatic session history.

System CPU, target CPU as a share of the machine, available RAM, commit percent, focus and SAQR state are sampled about once per second. Missing readings are blank. Only the recorder loads the system NVIDIA library, which can wake the GPU. It requests utilization, temperature, VRAM, power and two thermal flags from NVIDIA device 0. A driver can return partial readings on this hybrid laptop. Treat isolated temperatures and flags with missing utilization as inconclusive. There is no CPU temperature sensor here. No fans or clocks are changed.

A timed capture tries the optional Intel [PresentMon 2.6.1 console](https://github.com/GameTechDev/PresentMon/releases/tag/v2.6.1) in tools, scoped to the target PID with a unique session name and input tracking disabled. The local copy matched SHA-256 809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a and had a valid Intel signature. A denied trace produces a presentmon.log and a sensor-only summary. SAQR never requests elevation, changes privileges or takes over an existing trace session.

From the app folder use **.\saqr-lab.exe sensors 10** for sensors only, **.\saqr-lab.exe capture 1234 60** for PID 1234, or **.\saqr-lab.exe analyze .\frames.csv 1234** for an existing [PresentMon v1 metrics CSV](https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md). Capture length is 2 to 300 seconds. The analyzer expects simple comma-separated fields without embedded commas or newlines. It selects the target swap chain with the most valid positive MsBetweenPresents intervals. It requires 100 intervals, skips zeros and missing values, and reports application presentation cadence including dropped presents. This differs from displayed FPS. Average FPS equals 1000 divided by mean interval in ms. The 1% low uses the mean of the slowest 1% rounded up. Percentiles use nearest rank. Reject runs that lose focus or switch modes between paused and enabled. Keep the same route and conditions across repeated, alternating trials.

## Memory diagnosis

Select **Diagnose memory for 30s** or run **.\saqr-lab.exe memory 30**. Open the configuration folder and look under captures/memory-* for summary.txt and memory.csv. This separate recorder samples available RAM, system commit and Windows performance counters, including page traffic, WSL and Memory Compression. Page input includes file-backed reads. Empty fields mean unavailable. First and last private memory snapshots group accessible processes by executable filename. A name can represent multiple installations. Changes include starts and exits. Shared memory and inaccessible processes are outside the ranking. The final section estimates the host of each Node, Python and Bun worker from its visible ancestor names. These counts overlap the main table. Exited parents, PID reuse or launcher processes can hide or misattribute ownership. The optional report stores filenames locally until deleted. It never requests process memory reads, shuts down WSL or empties working sets. No GPU or frame tracing is required.

## Normal work

With a readable foreground app outside gaming, work mode samples every second. Only exact paths in desktop.txt are eligible. The default paths cover Node, Python and Bun. An empty list disables work mode. The tray toggle lasts until restart. Pause applies to both profiles. The foreground process, its visible ancestors and descendants in the snapshot are excluded. Work mode also keeps up to eight recent foreground PIDs in memory for 120 seconds since last observed. Related processes with a visible chain remain excluded at each discovery during that grace period. The Windows shell is excluded from the grace list to avoid treating every Explorer-launched program as recently used. No desktop focus history is stored on disk. Game mode retains its independent policy. Sibling processes, detached builds and tasks behind terminal hosts can still be affected. A foreground PID change resets desktop demand and requests immediate restoration. There is no activity-based kill, suspension or RAM eviction. Only game focus is recorded in the automatic history.

Auto uses 85% for a foreground development, build, creative or virtualization tool. Other desktop apps and manual Work use 90%. Three consecutive readings at or above the selected CPU threshold and 0.5 core for the individual worker lower eligible normal threads by one level. Two readings of at most 75% host CPU or 0.2 core for the worker release them. Work mode reuses recent worker handles for up to five seconds across short CPU dips. If the list was empty, high load can trigger another scan after two seconds. No new desktop process walk starts at low load. An inaccessible foreground or a disabled profile falls back to the inactive timer.

## Game policy

SAQR checks the current foreground executable on Windows focus events. A case-insensitive full path in games.txt activates observation. While both profiles are inactive it rechecks every 15 seconds, or every 1.5 seconds if hook registration fails. It samples every second during play. Switching directly between matched games keeps the session. Leaving the set, pausing or exiting normally requests immediate restoration. Unresolved restores retry every second while inactive.

- **Game - observing** means no threads currently need adjustment. SAQR discovers approved worker processes on entry and every ten seconds (five under high CPU load), caching handles. A worker that starts between checks may take ten seconds to be found before sampling begins.
- **Game - regulating** means some worker threads have been lowered. For a process to qualify, two consecutive samples must show both at least 80% system CPU busy time and at least 0.25 logical CPU of process time. This is 250 ms of CPU per second. Decisions use the whole process. A thread in that process may itself be idle.
- Four consecutive samples at or below 65% system busy time or 0.10 CPU for that worker request restoration. Missing or stale CPU measurements clear demand. Intermediate readings preserve the current state. These initial thresholds need real workload calibration.
- A system thread snapshot is needed on intervention and about every ten seconds while regulating. Exact worker paths, a normal priority class and the same login session are required. All game paths are excluded. Individual threads with nonstandard priority are skipped. Windows handles guard against reusing an expired thread ID. SAQR respects observed changes made by other software.
- Below 5 GiB available RAM or at 85% system commit, the tray shows warnings. These readings alone never trigger a priority change or terminate work.

The worker list includes all workloads running under the specified Node, Bun and Python executables, including builds, tests and some agent tools. They can run more slowly during play. Remove any unwanted entries before running a latency-sensitive service. This policy does not cover Docker, all Python virtual environments or applications with embedded runtimes. It does not free RAM, reserve cores, control GPU scheduling, change fan behavior or guarantee higher frame rates.

## Customize

Exit via the tray, edit games.txt, desktop.txt or workers.txt as UTF-8, then relaunch. Use one full local executable path per line, without quotes. Environment variables like %LOCALAPPDATA% are expanded. Lines beginning with # are ignored. Use the actual foreground game executable, not a launcher. No wildcards. An inaccessible game process cannot activate the policy. Run without administrator rights.

## Recovery and removal

Prefer Exit and restore. Before lowering anything, SAQR writes the exact threads to saqr-lowered.txt. After a crash or forced termination, the next start restores those threads and logs it in Activity. A thread is left alone if it ended, its ID was reused or something else changed its priority. If the file cannot be saved, SAQR lowers nothing and says so. Threads stay one step lower until SAQR starts again. No permanent CPU, registry or power settings are written. The archived v0.1 binary has a known tray menu issue. Prefer Exit and restore to disable SAQR. The original build and its sources remain in releases\0.1.0 for comparison. To roll back with SAQR closed, close Studio and restore all three executables from releases\0.35.2 to the root folder, then relaunch. To remove Studio, close it and remove saqr-studio.exe and the SAQR Studio shortcut from the per-user Start menu. To uninstall the controller, exit and remove the installed executable. Preserve the project sources.

## Work mode benchmarks

See [release evidence](bench/V09.md) before running any saturation tests. The Python scripts need assertions and psutil. Exit the installed controller first if it is managing work. The harness copies only the test binaries and generates temporary lists, so no actual development runtime is a test worker.

## Build and verification

Use Windows PowerShell from this folder. Exit the tray app before installing a build or benchmarking. The stable GNU Rust toolchain lives under D:\DevCache\rustup. Open a new terminal or run `. .\env.ps1` in an existing PowerShell window.

- Studio uses GPUI 0.3 and a separate MSVC toolchain. This laptop's build environment in studio\env.ps1 uses the local MSVC, Windows SDK, FXC and Cargo cache under D:\DevCache\saqr. Run studio\build.ps1 in a fresh PowerShell session to check and build Studio. With the UI closed, copy studio\target\release\saqr-studio.exe next to SAQR.exe and run studio\shortcut.ps1 to recreate the per-user shortcut.
- Run `.\build-saqr.ps1` for formatting, Clippy, unit tests, release build and local installation.
- To recreate the fixture run `rustc --edition 2024 -O -C strip=symbols bench/load.rs -o bench/load.exe`, then for the archived comparison use `python -B bench/pressure.py` with psutil installed. This overwrites pressure.csv. Six seven-second bursts use up to 12 logical CPUs. Run `python -B bench/pressure_report.py` to regenerate [the report](bench/V03.md). The menu regression uses `python -B bench/menu.py`.
- For the older v0.6 workload matrix, use **python -B bench/round.py matrix-new.csv 0.3 0.6 off 0.6 off 0.3 off 0.3 0.6** after reading the [benchmark notes](bench/V06.md). This harness can close and relaunch the installed Ready instance. Use a fresh output filename. Do not run it during play.
- The following legacy checks use earlier releases. Run `.\build.ps1` to rebuild the C++ reference with MinGW g++.
- Compile the disposable test worker with `g++ -O2 -static -s bench\worker.cpp -o bench\fixture.exe`.
- Run `python -B bench\verify.py` for both controllers' override and restoration checks. Use Python with psutil and leave assertions enabled.
- Run `python -B bench\menu.py` to test closing a temporary menu. Use `python -B bench\versions.py --reuse-baseline` for the v0.1 and v0.2 comparison and `python -B bench\latency.py --current` for a passive focus sample. Run `python -B bench\versions_report.py` to produce the comparison table. These replace versions.csv and latency.csv. The historical C++ and Rust v0.1 results are in bench/REPORT.md. The legacy compare.py and report.py scripts overwrite those historical results if run. The harness copies the binaries to an isolated temporary directory and targets only its own disposable worker. Keep a normal accessible foreground application focused so the active case stays active. See [the release comparison](bench/V02.md) and [design research](DESIGN.md).
- Launch SAQR.exe again after testing. The installed copy and archived releases include real lists. The harness uses temporary copies with fixture-only worker lists.

To evaluate real performance, keep Lenovo Auto and AC power fixed. Repeat the same in-game route with similar background work and identical graphics settings. Compare paused and enabled runs, alternating order. Check frame-time spikes and 1% lows, CPU temperature, fan noise and remaining RAM. The controlled checks do not measure actual gaming performance.
