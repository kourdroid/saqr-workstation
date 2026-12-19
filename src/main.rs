#![windows_subsystem = "windows"]
mod bridge;
mod capture;
mod focus;
mod memory_check;
mod suggest;
use saqr::{
    brain::{Brain, Decision, Front, Reading},
    games::Detector,
    health,
    scene::Scene,
    workload,
};
mod policy;
mod pressure;
mod recovery;
use policy::{Paths, Policy};
use saqr::session;
use std::{
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    },
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{
                CreateMutexW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            },
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    w,
};
const LOOK_CPU: f64 = 45.;
const TRAY: u32 = WM_APP + 1;
const EXIT: u32 = WM_APP + 2;
const REFRESH: u32 = WM_APP + 3;
const READD: u32 = WM_APP + 4;
const CONTROL: u32 = WM_APP + 7;
const OPEN_MENU: u32 = WM_APP + 6;
fn tray_click(message: u32) -> bool {
    matches!(message, WM_LBUTTONUP | WM_RBUTTONUP)
}
#[test]
fn nested_tray_messages_do_not_feed_back() {
    assert_ne!(TRAY, OPEN_MENU);
    assert!(tray_click(WM_RBUTTONUP));
    assert!(tray_click(WM_LBUTTONUP));
    assert!(!tray_click(WM_MOUSEMOVE));
    assert!(!tray_click(WM_LBUTTONDOWN));
}
thread_local! {static STOP_REQUESTED:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};}
fn taskbar_message() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Auto,
    Work,
    Gaming,
    GamesOnly,
}
impl Mode {
    fn resume(value: Option<&str>) -> Self {
        match value {
            Some("--resume-gaming") => Self::Gaming,
            Some("--resume-work") => Self::Work,
            Some("--resume-games-only") => Self::GamesOnly,
            _ => Self::Auto,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Work => "Work",
            Self::Gaming => "Gaming",
            Self::GamesOnly => "Games only",
        }
    }
    fn enabled(self, matched: bool, work: bool) -> bool {
        match self {
            Self::GamesOnly => matched,
            Self::Gaming => true,
            Self::Auto => matched || work,
            Self::Work => work,
        }
    }
}
#[test]
fn manual_modes_do_not_change_game_identity() {
    assert_eq!(Mode::resume(None), Mode::Auto);
    assert_eq!(Mode::resume(Some("--resume-gaming")), Mode::Gaming);
    assert_eq!(Mode::resume(Some("--resume-work")), Mode::Work);
    assert_eq!(Mode::resume(Some("--resume-games-only")), Mode::GamesOnly);
    assert!(!Mode::GamesOnly.enabled(false, true));
    assert!(Mode::Gaming.enabled(false, false));
    assert!(!Mode::Work.enabled(true, false));
}
struct App {
    icon: NOTIFYICONDATAW,
    games: Paths,
    policy: Policy,
    active: bool,
    desktop: Option<u32>,
    mode: Mode,
    gaming: bool,
    brain: Brain,
    detector: Detector,
    scene: Scene,
    suggest: suggest::Suggest,
    started: std::time::Instant,
    watch: focus::Watch,
    interval: u32,
    front_window: (isize, Option<std::time::Instant>),
    meter: health::Meter,
    sessions: session::Sessions,
    journal: saqr::daily::Journal,
    storage: saqr::storage::Monitor,
    review: memory_check::Check,
    capture: capture::Capture,
    bridge: bridge::Bridge,
    state: &'static str,
    events: u64,
    ticks: u64,
    paused: bool,
    closing: bool,
    recovered: u64,
}
impl App {
    fn refresh(&mut self, add: bool, tick: bool) {
        focus::acknowledge();
        let mut manual = false;
        let mut approved = Vec::new();
        let mut trim = None;
        while let Ok((cmd, target)) = self.bridge.controls.try_recv() {
            match cmd {
                b'B' | b'D' | b'S' | b'H' | b'I' | b'J' => self.storage.command(cmd),
                b'P' => self.paused = true,
                b'R' => self.paused = false,
                b'A' => self.mode = Mode::Auto,
                b'W' => self.mode = Mode::Work,
                b'G' => self.mode = Mode::Gaming,
                b'O' => self.mode = Mode::GamesOnly,
                b'L' => trim = Some(target),
                b'K' => {
                    let detector = &self.detector;
                    let listed = &self.games;
                    let (path, note) = self.suggest.allow(target, |p| {
                        policy::matches(listed, &p.encode_utf16().collect::<Vec<_>>(), false)
                            || detector.could_be_game(p)
                    });
                    self.bridge.log("Suggestion", &note);
                    approved.extend(path);
                }
                b'Q' => {
                    let note = self.suggest.dismiss(target);
                    self.bridge.log("Suggestion", &note);
                }
                b'V' => manual = true,
                b'F' => self.capture.set_frames(true),
                b'N' => self.capture.set_frames(false),
                b'T' => self.capture.heat(),
                b'M' => self.capture.memory(),
                b'C' if !self.capture.armed() => self.capture.toggle(),
                b'X' if self.capture.armed() => self.capture.toggle(),
                _ => {}
            }
        }
        for path in approved {
            self.policy.approve(&path);
        }
        if tick {
            self.ticks += 1;
            self.meter.update();
        }
        let (window, pid, front) = policy::foreground_window();
        if self.front_window.0 != window {
            self.front_window = (window, Some(std::time::Instant::now()));
        }
        let listed = policy::matches(&self.games, &front, false);
        let path = String::from_utf16_lossy(&front);
        let found = (!listed).then(|| self.detector.check(&path, window));
        let matched = listed || found.flatten().is_some();
        self.capture
            .refresh(pid, listed, !self.paused && self.mode != Mode::Work);
        let foreground =
            String::from_utf16_lossy(front.rsplit(|&c| c == 92).next().unwrap_or_default())
                .replace(['\t', '\r', '\n'], " ");
        let kind = workload::front(&foreground, self.mode.name(), matched);
        let gaming = kind == Front::Game;
        let eligible = !self.paused
            && pid != 0
            && !front.is_empty()
            && self.mode.enabled(matched, self.policy.desktop_enabled());
        // A forced gaming profile still protects the foreground tree outside a known game.
        let desktop = (eligible && (!matched || !gaming)).then_some(pid);
        if self.desktop != desktop || self.gaming != gaming {
            self.gaming = gaming;
            self.policy.restore();
            self.sessions.finish(self.policy.changes);
            self.active = false;
            self.desktop = desktop;
        }
        let memory = health::Memory::read();
        let mut games: Vec<String> = self
            .games
            .iter()
            .map(|p| String::from_utf16_lossy(p))
            .collect();
        games.extend(self.detector.found().map(str::to_owned));
        if eligible && desktop.is_some() {
            self.policy.touch(pid);
        }
        let decision = self.decide(pid, kind, tick && eligible, gaming, &games);
        match focus::decide(self.active, eligible, tick, self.policy.count() > 0) {
            focus::Action::Scan => {
                if !self.active && !tick {
                    self.meter.update();
                }
                let baseline = (self.policy.changes, self.policy.count());
                match decision.tuning {
                    Some(tuning) => self.policy.sample(
                        self.meter.cpu(),
                        &tuning,
                        &mut self.scene,
                        policy::Focus {
                            pid,
                            gaming,
                            waiting: matches!(kind, Front::Terminal | Front::Build),
                            games: &games,
                        },
                    ),
                    None => self.policy.restore(),
                }
                if matched {
                    self.sessions.sample(
                        baseline,
                        self.meter.cpu(),
                        memory,
                        (
                            self.policy.tracked(),
                            self.policy.busy(),
                            self.policy.count(),
                        ),
                    );
                }
            }
            focus::Action::Restore => {
                self.policy.restore();
                self.sessions.finish(self.policy.changes);
            }
            focus::Action::Keep => {}
        }
        self.active = eligible;
        let load = saqr::coordination::Load {
            paused: self.paused,
            playing: matched || self.mode == Mode::Gaming,
            recording: self.capture.running(),
            cpu: self.meter.cpu(),
            regulating: self.policy.count() > 0,
            memory,
        };
        self.review.update(
            memory,
            !self.paused,
            manual,
            &self.policy,
            trim,
            load.defer_review(self.storage.active()),
        );
        self.storage.update(load.storage(self.review.running()));
        let interval = focus::interval(
            self.watch.live(),
            self.active,
            self.policy.count() > 0
                || self.review.running()
                || self.storage.active()
                || focus::settling(self.front_window.1, std::time::Instant::now()),
        );
        if self.interval != interval {
            if unsafe { SetTimer(self.icon.hWnd, 1, interval, None) } == 0 {
                self.closing = true;
                unsafe {
                    PostMessageW(self.icon.hWnd, EXIT, 0, 0);
                }
            } else {
                self.interval = interval;
            }
        }
        let state = if !self.active && self.policy.count() > 0 {
            "Restoring"
        } else if self.paused {
            "Paused"
        } else if eligible && !gaming && self.policy.count() > 0 {
            "Work - regulating"
        } else if eligible && !gaming {
            "Work - observing"
        } else if self.active && self.policy.count() > 0 {
            "Game - regulating"
        } else if self.active {
            "Game - observing"
        } else if self.games.is_empty() {
            "No games configured"
        } else {
            "Ready"
        };
        self.state = state;
        self.record_day(matched, memory);
        self.bridge.publish(bridge::Update {
            storage: &self.storage,
            review: &self.review,
            focus: eligible.then(|| {
                saqr::activity::Focus::new(
                    &foreground,
                    matched,
                    decision.tuning.map_or(90., |t| t.enter_cpu),
                )
            }),
            decision: &decision,
            suggest: &self.suggest,
            history_error: self.journal.failed,
            sessions: &self.sessions,
            state,
            mode: self.mode.name(),
            foreground: &foreground,
            game: matched,
            paused: self.paused,
            frames_enabled: self.capture.frames_enabled(),
            recorder_id: self.capture.recorder_id(),
            lab: if self.capture.recording() {
                "frames"
            } else if self.capture.running() {
                "running"
            } else if self.capture.armed() {
                "armed"
            } else if self.capture.failed() {
                "failed"
            } else {
                "idle"
            },
            policy: &self.policy,
            cpu: self.meter.cpu(),
            memory,
            tick,
        });
        // Read-only diagnostics on the hidden window. No paths, process IDs or logs.
        let caption: Vec<u16> = format!(
            "SAQR {} | {state} | {} | events={} ticks={} scans={} lookups={} workers={} busy={} lowered={} recovered={} mode={}",
            env!("CARGO_PKG_VERSION"),
            if self.watch.live() {
                "events"
            } else {
                "polling"
            },
            self.events,
            self.ticks,
            self.policy.scans,self.policy.discoveries,self.policy.tracked(),self.policy.busy(),self.policy.count(),self.recovered,self.mode.name()
        )
        .encode_utf16()
        .chain([0])
        .collect();
        unsafe {
            SetWindowTextW(self.icon.hWnd, caption.as_ptr());
        }
        let ram = memory.map(health::Memory::tip).unwrap_or_default();
        let mut tip = format!("SAQR {}", self.headline(state));
        if !ram.is_empty() {
            tip.push_str(&format!("\nMemory: {ram}"));
        }
        let c = self.storage.view.disks[0];
        if c.low() {
            tip.push_str(&format!("\nC: {} free", saqr::text::size(c.free)));
        }
        let mut buf = [0u16; 128];
        for (dst, ch) in buf.iter_mut().take(127).zip(tip.encode_utf16()) {
            *dst = ch;
        }
        if !add && self.icon.szTip == buf && self.storage.notice.is_none() {
            return;
        }
        self.icon.szTip = buf;
        unsafe {
            self.icon.hIcon = LoadIconW(
                null_mut(),
                if !self.active {
                    IDI_APPLICATION
                } else {
                    IDI_INFORMATION
                },
            );
            if Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &self.icon) == 0 {
                self.icon.szTip[0] = 0;
            }
        }
        if let Some(msg) = &self.storage.notice {
            let mut info = self.icon;
            info.uFlags = NIF_INFO;
            info.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND;
            for (d, c) in info
                .szInfoTitle
                .iter_mut()
                .zip("Low disk space".encode_utf16())
            {
                *d = c
            }
            for (d, c) in info.szInfo.iter_mut().zip(msg.encode_utf16()) {
                *d = c
            }
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &info);
            }
        }
    }
    fn headline(&self, state: &str) -> String {
        match state {
            "Paused" => "Paused".into(),
            "Restoring" => "Restoring your apps".into(),
            _ if self.policy.count() > 0 => format!(
                "Slowing {} background {}",
                self.policy.adjusted().len(),
                if self.policy.adjusted().len() == 1 {
                    "app"
                } else {
                    "apps"
                }
            ),
            _ => "All clear".into(),
        }
    }
    /// The process picture costs a few milliseconds, so it is only taken while it can matter.
    fn decide(
        &mut self,
        pid: u32,
        front: Front,
        sample: bool,
        gaming: bool,
        games: &[String],
    ) -> Decision {
        let cpu = self.meter.cpu();
        let seen = sample
            && (self.policy.count() > 0 || cpu.is_some_and(|v| v >= LOOK_CPU))
            && self.scene.ensure(games, std::time::Instant::now()).is_ok();
        let decision = self.brain.decide(&Reading {
            now_ms: self.started.elapsed().as_millis() as u64,
            front,
            cpu,
            front_cores: if seen { self.scene.cores(pid) } else { None },
            input_idle_ms: health::input_idle_ms(),
            lowered: self.policy.count(),
        });
        if sample {
            let contended = seen
                && decision
                    .tuning
                    .zip(cpu)
                    .is_some_and(|(t, v)| v >= t.enter_cpu);
            let samples = if contended {
                self.scene.samples(
                    &self.policy.approved(gaming),
                    games,
                    pid,
                    &self.policy.recent(),
                )
            } else {
                Vec::new()
            };
            self.suggest.observe(contended, &samples);
        }
        decision
    }
    fn record_day(&mut self, matched: bool, memory: Option<health::Memory>) {
        self.journal.observe(saqr::daily::Reading {
            gaming: matched,
            pressure: memory.is_some_and(health::Memory::under_pressure),
            managing: self.policy.count() > 0,
            lowered: self.policy.changes.lowered,
            restored: self.policy.changes.restored,
            free: memory.map(|m| m.available_mib),
            cpu: self.meter.cpu(),
        });
    }
    fn menu(&mut self, dir: &std::path::Path) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, 7, w!("Open SAQR Studio"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
            let mut status = vec![self.headline(self.state)];
            if let Some(cpu) = self.meter.cpu() {
                status.push(format!("CPU {cpu:.0}%"));
            }
            if let Some(m) = health::Memory::read() {
                status.push(format!("Memory: {}", m.tip()));
            }
            for label in status {
                let wide: Vec<_> = label.encode_utf16().chain([0]).collect();
                AppendMenuW(menu, MF_GRAYED, 0, wide.as_ptr());
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
            AppendMenuW(
                menu,
                MF_STRING,
                1,
                if self.paused {
                    w!("Resume")
                } else {
                    w!("Pause")
                },
            );
            for (id, selection, name) in [
                (8, Mode::Auto, w!("Auto")),
                (9, Mode::Work, w!("Work")),
                (10, Mode::Gaming, w!("Gaming")),
                (5, Mode::GamesOnly, w!("Games only")),
            ] {
                let flags = if self.mode == selection {
                    MF_CHECKED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, flags, id, name);
            }
            let capture_label: Vec<_> = self.capture.label().encode_utf16().chain([0]).collect();
            AppendMenuW(
                menu,
                if self.capture.running() {
                    MF_GRAYED
                } else {
                    MF_STRING
                },
                4,
                capture_label.as_ptr(),
            );
            AppendMenuW(
                menu,
                if self.capture.running() || self.capture.armed() {
                    MF_GRAYED
                } else {
                    MF_STRING
                },
                6,
                w!("Check memory"),
            );
            AppendMenuW(menu, MF_STRING, 2, w!("Open SAQR folder"));
            AppendMenuW(menu, MF_STRING, 3, w!("Exit"));
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            // TrackPopupMenu runs a nested message pump. Do not leave workers
            // restrained while the main sampling loop cannot observe relief.
            if self.active {
                self.policy.restore();
                self.sessions.finish(self.policy.changes);
                self.record_day(false, health::Memory::read());
                self.active = false;
                self.desktop = None;
            }
            SetForegroundWindow(self.icon.hWnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.icon.hWnd,
                null_mut(),
            );
            DestroyMenu(menu);
            match cmd {
                1 => {
                    self.paused = !self.paused;
                }
                2 => {
                    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
                    ShellExecuteW(
                        self.icon.hWnd,
                        w!("open"),
                        path.as_ptr(),
                        null_mut(),
                        null_mut(),
                        SW_SHOWNORMAL,
                    );
                }
                3 => self.closing = true,
                4 => self.capture.toggle(),
                6 => self.capture.memory(),
                7 => {
                    let _ = std::process::Command::new(dir.join("saqr-studio.exe")).spawn();
                }
                5 => self.mode = Mode::GamesOnly,
                8 => self.mode = Mode::Auto,
                9 => self.mode = Mode::Work,
                10 => self.mode = Mode::Gaming,
                _ => {}
            }
            // A native menu runs a nested loop that may consume queued focus notifications.
            if !self.closing {
                self.refresh(false, false);
            }
        }
    }
}
// Keep state on the event loop stack. Synchronous callbacks never alias a mutable App.
unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE | WM_QUERYENDSESSION | WM_ENDSESSION => {
                if msg != WM_ENDSESSION || wp != 0 {
                    // A nested shell/menu loop may consume the wakeup. Remember the request.
                    STOP_REQUESTED.set(true);
                    EndMenu();
                    PostMessageW(hwnd, EXIT, 0, 0);
                }
                return 1;
            }
            id if id != 0 && id == taskbar_message() => {
                PostMessageW(hwnd, READD, 0, 0);
                return 0;
            }
            TRAY => {
                // TrackPopupMenu dispatches messages itself. Never post the shell's
                // notification back under its own ID or it can loop until menu close.
                if tray_click(lp as u32) {
                    PostMessageW(hwnd, OPEN_MENU, 0, 0);
                }
                return 0;
            }
            WM_TIMER => {
                PostMessageW(hwnd, REFRESH, 0, 0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
fn main() -> std::process::ExitCode {
    let Ok(exe) = std::env::current_exe() else {
        return 2.into();
    };
    let Some(dir) = exe.parent() else {
        return 2.into();
    };
    unsafe {
        // Share the singleton with the C++ reference so both cannot change priorities.
        let raw = CreateMutexW(null_mut(), 0, w!("Local\\SAQR.WorkstationController.v1"));
        if raw.is_null() {
            return 1.into();
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let _guard = OwnedHandle::from_raw_handle(raw);
        if exists {
            return 1.into();
        }
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        let recovered = recovery::recover(dir);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: w!("SAQR"),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return 2.into();
        }
        let hwnd = CreateWindowExW(
            0,
            wc.lpszClassName,
            w!("SAQR"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            wc.hInstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return 3.into();
        }
        let icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uCallbackMessage: TRAY,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            ..Default::default()
        };
        let games = policy::read(&dir.join("games.txt"));
        let workers = policy::background_only(policy::read(&dir.join("workers.txt")), &games);
        let desktop = policy::background_only(policy::read(&dir.join("desktop.txt")), &games);
        let policy = Policy::new(workers, desktop)
            .with_ledger(dir)
            .carry_denied(&recovered.denied_entries);
        let mut app = App {
            icon,
            games,
            policy,
            desktop: None,
            mode: Mode::resume(std::env::args().nth(1).as_deref()),
            gaming: false,
            brain: Brain::default(),
            detector: Detector::new(),
            scene: Scene::default(),
            suggest: suggest::Suggest::new(dir),
            started: std::time::Instant::now(),
            active: false,
            watch: focus::Watch::start(),
            interval: 0,
            front_window: (0, None),
            meter: health::Meter::default(),
            sessions: session::Sessions::new(dir),
            journal: saqr::daily::Journal::new(dir),
            storage: saqr::storage::Monitor::new(dir),
            review: memory_check::Check::new(),
            capture: capture::Capture::new(dir),
            bridge: bridge::Bridge::start(hwnd),
            state: "",
            events: 0,
            ticks: 0,
            paused: false,
            closing: false,
            recovered: recovered.restored,
        };
        if let Some(note) = recovered.note() {
            app.bridge.log("Recovered after a crash", &note);
        }
        app.refresh(true, true);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            match msg.message {
                WM_CLOSE | EXIT => app.closing = true,
                CONTROL => app.refresh(false, false),
                REFRESH => app.refresh(app.icon.szTip[0] == 0, true),
                focus::CHANGED => {
                    app.events += 1;
                    app.refresh(app.icon.szTip[0] == 0, false);
                }
                OPEN_MENU if !app.closing => app.menu(dir),
                READD => app.refresh(true, false),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            app.closing |= STOP_REQUESTED.get();
            if app.closing {
                app.paused = true;
                app.policy.restore();
                if app.policy.count() == 0 {
                    break;
                }
            }
        }
        app.policy.restore();
        app.suggest.save();
        app.sessions.finish(app.policy.changes);
        app.record_day(false, health::Memory::read());
        KillTimer(hwnd, 1);
        Shell_NotifyIconW(NIM_DELETE, &app.icon);
        DestroyWindow(hwnd);
    }
    0.into()
}
