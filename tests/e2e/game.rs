//! Tiny synthetic 60 fps game for the SAQR frame-pacing benchmark.
//!
//! Opens a visible 640x360 window ("SAQR frame test"). Each frame does a fixed amount of CPU work
//! split over the main thread and two persistent worker threads (synchronised with a barrier every
//! frame), then waits for the next 16.667 ms present deadline using a high-resolution waitable
//! timer (fallback: timeBeginPeriod(1) + Sleep(1)). Measurement stores into a preallocated Vec;
//! no allocation or I/O happens while measuring.
//!
//! Usage:
//!   game.exe --calibrate
//!   game.exe --work N --seconds S --warmup S --out file.csv
//!
//! CSV columns: t_ms,work_ms,interval_ms,fg
//!   t_ms        frame start time in ms since the measured phase began
//!   work_ms     frame compute time (main + both workers) in ms
//!   interval_ms present-to-present interval in ms
//!   fg          1 if this frame's second had the game window in the foreground, else 0
//!                (GetForegroundWindow is checked once per second of measured time)

use std::{
    env,
    ffi::c_void,
    fs::File,
    io::{BufWriter, Write},
    ptr::{null, null_mut},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Hwnd = isize;
type Handle = isize;
type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

const TITLE: &str = "SAQR frame test";
const CLASS: &str = "SaqrFrameTestGame";
const CLIENT_W: i32 = 640;
const CLIENT_H: i32 = 360;

const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_QUIT: u32 = 0x0012;
const WM_ERASEBKGND: u32 = 0x0014;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const SW_SHOW: i32 = 5;
const PM_REMOVE: u32 = 1;
const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
const IDC_ARROW: usize = 32512;

const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
const INFINITE: u32 = 0xFFFF_FFFF;

const WORKERS: u64 = 2;
const TARGET_MS: f64 = 7.0;

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    wndproc: Option<WndProc>,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn UnregisterClassW(name: *const u16, instance: Handle) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: Handle,
        instance: Handle,
        param: *mut c_void,
    ) -> Hwnd;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wp: usize, lp: isize) -> isize;
    fn PostQuitMessage(code: i32);
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    fn GetForegroundWindow() -> Hwnd;
    fn AdjustWindowRectEx(rect: *mut Rect, style: u32, menu: i32, ex_style: u32) -> i32;
    fn LoadCursorW(instance: Handle, name: *const u16) -> Handle;
    fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
    fn AttachThreadInput(attach: u32, attach_to: u32, on: i32) -> i32;
    fn BringWindowToTop(hwnd: Hwnd) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn CreateWaitableTimerExW(
        attrs: *mut c_void,
        name: *const u16,
        flags: u32,
        access: u32,
    ) -> Handle;
    fn SetWaitableTimer(
        timer: Handle,
        due: *const i64,
        period: i32,
        completion: *mut c_void,
        arg: *mut c_void,
        resume: i32,
    ) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn Sleep(ms: u32);
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

static QUIT: AtomicBool = AtomicBool::new(false);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn wndproc(hwnd: Hwnd, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match msg {
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                QUIT.store(true, Ordering::SeqCst);
                PostQuitMessage(0);
                0
            }
            WM_ERASEBKGND => 1,
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Latency-bound multiply-add chain; black_box keeps the loop from being optimised away.
#[inline(never)]
fn burn(iterations: u64, seed: u64) -> u64 {
    let mut x = seed | 1;
    for _ in 0..iterations {
        x = std::hint::black_box(
            x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407),
        );
    }
    x
}

/// Main thread plus two persistent workers, synchronised with a barrier every frame.
struct Team {
    barrier: Arc<Barrier>,
    stop: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    main_work: u64,
    main_seed: u64,
}

impl Team {
    fn new(work: u64) -> Self {
        let each = work / 3;
        let main_work = work - each * WORKERS;
        let barrier = Arc::new(Barrier::new(3));
        let stop = Arc::new(AtomicBool::new(false));
        let mut workers = Vec::with_capacity(WORKERS as usize);
        for i in 0..WORKERS {
            let barrier = barrier.clone();
            let stop = stop.clone();
            workers.push(thread::spawn(move || {
                let seed = 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(i + 2);
                loop {
                    barrier.wait();
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    std::hint::black_box(burn(each, seed));
                    barrier.wait();
                }
            }));
        }
        Self {
            barrier,
            stop,
            workers,
            main_work,
            main_seed: 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// One frame of compute: release workers, do main-thread share, wait for workers.
    fn frame(&self) {
        self.barrier.wait();
        std::hint::black_box(burn(self.main_work, self.main_seed));
        self.barrier.wait();
    }

    fn shutdown(self) {
        self.stop.store(true, Ordering::Release);
        self.barrier.wait();
        for worker in self.workers {
            let _ = worker.join();
        }
    }
}

fn ms_between(a: Instant, b: Instant) -> f64 {
    b.duration_since(a).as_secs_f64() * 1000.0
}

/// Calibrate work iterations for TARGET_MS per frame; prints the median of several runs.
fn calibrate() {
    let runs = 7usize;
    let mut probe = 2_000_000u64;
    loop {
        let team = Team::new(probe);
        for _ in 0..3 {
            team.frame();
        }
        let t0 = Instant::now();
        team.frame();
        let probe_ms = ms_between(t0, Instant::now()).max(0.001);
        if probe_ms < 2.0 && probe < 400_000_000 {
            team.shutdown();
            let scaled = (probe as f64 * 4.0 / probe_ms) as u64;
            probe = scaled.clamp(probe * 2, 400_000_000);
            continue;
        }
        let mut estimates = Vec::with_capacity(runs);
        for _ in 0..runs {
            let t0 = Instant::now();
            team.frame();
            let ms = ms_between(t0, Instant::now()).max(0.001);
            estimates.push((probe as f64 * TARGET_MS / ms).round() as u64);
        }
        team.shutdown();
        estimates.sort_unstable();
        let median = estimates[runs / 2];
        println!(
            "calibrate iterations={} target_ms={:.2} runs={} spread={}..{} probe={}",
            median,
            TARGET_MS,
            runs,
            estimates[0],
            estimates[runs - 1],
            probe
        );
        return;
    }
}

/// Wait until `deadline`. High-resolution waitable timer when available, else Sleep(1) loop.
fn wait_until(deadline: Instant, timer: Handle) -> Instant {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return now;
        }
        if timer != 0 {
            let nanos = (deadline - now).as_nanos().min(i64::MAX as u128) as i64;
            // Relative due time: negative 100 ns units, never zero (zero would cancel the timer).
            let due = -((nanos / 100).max(1));
            unsafe {
                SetWaitableTimer(timer, &due, 0, null_mut(), null_mut(), 0);
                WaitForSingleObject(timer, INFINITE);
            }
        } else {
            unsafe {
                Sleep(1);
            }
        }
    }
}

struct Args {
    work: u64,
    seconds: f64,
    warmup: f64,
    out: String,
}

fn parse_args() -> Result<Option<Args>, String> {
    let raw: Vec<String> = env::args().skip(1).collect();
    if raw.iter().any(|a| a == "--calibrate") {
        return Ok(None);
    }
    let (mut work, mut seconds, mut warmup, mut out) = (None, None, None, None);
    let mut i = 0;
    while i < raw.len() {
        let value = raw
            .get(i + 1)
            .ok_or_else(|| format!("missing value for {}", raw[i]))?;
        match raw[i].as_str() {
            "--work" => {
                work = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("bad --work value: {value}"))?,
                )
            }
            "--seconds" => {
                seconds = Some(
                    value
                        .parse::<f64>()
                        .map_err(|_| format!("bad --seconds value: {value}"))?,
                )
            }
            "--warmup" => {
                warmup = Some(
                    value
                        .parse::<f64>()
                        .map_err(|_| format!("bad --warmup value: {value}"))?,
                )
            }
            "--out" => out = Some(value.clone()),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 2;
    }
    let work = work.ok_or("missing --work N")?;
    let seconds = seconds.ok_or("missing --seconds S")?;
    let warmup = warmup.ok_or("missing --warmup S")?;
    let out = out.ok_or("missing --out file.csv")?;
    if work == 0 {
        return Err("--work must be at least 1".into());
    }
    if !(seconds.is_finite() && seconds > 0.0 && seconds <= 3600.0) {
        return Err("--seconds must be > 0 and <= 3600".into());
    }
    if !(warmup.is_finite() && (0.0..=3600.0).contains(&warmup)) {
        return Err("--warmup must be >= 0 and <= 3600".into());
    }
    Ok(Some(Args {
        work,
        seconds,
        warmup,
        out,
    }))
}

#[derive(Clone, Copy, Default)]
struct Frame {
    t_ms: f64,
    work_ms: f64,
    interval_ms: f64,
    fg: u8,
}

fn main() {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => {
            calibrate();
            return;
        }
        Err(error) => {
            eprintln!("game: {error}\nusage: game.exe --calibrate | --work N --seconds S --warmup S --out file.csv");
            std::process::exit(2);
        }
    };

    QUIT.store(false, Ordering::SeqCst);
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = wide(CLASS);
    let title = wide(TITLE);
    let class_def = WndClassW {
        style: 0,
        wndproc: Some(wndproc),
        class_extra: 0,
        window_extra: 0,
        instance,
        icon: 0,
        cursor: unsafe { LoadCursorW(0, IDC_ARROW as *const u16) },
        background: 6, // COLOR_WINDOW + 1
        menu_name: null(),
        class_name: class.as_ptr(),
    };
    let atom = unsafe { RegisterClassW(&class_def) };
    if atom == 0 {
        eprintln!("game: RegisterClassW failed");
        std::process::exit(3);
    }

    let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
    let mut rect = Rect {
        left: 0,
        top: 0,
        right: CLIENT_W,
        bottom: CLIENT_H,
    };
    unsafe {
        AdjustWindowRectEx(&mut rect, style, 0, 0);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            0,
            0,
            instance,
            null_mut(),
        )
    };
    if hwnd == 0 {
        eprintln!("game: CreateWindowExW failed");
        unsafe {
            UnregisterClassW(class.as_ptr(), instance);
        }
        std::process::exit(4);
    }
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        // One focus attempt at startup only; never repeated if the user switches away.
        // Attaching to the foreground thread's input queue lets SetForegroundWindow succeed
        // when this process was launched from a background console.
        let foreground = GetForegroundWindow();
        let me = GetCurrentThreadId();
        let foreground_thread = if foreground != 0 && foreground != hwnd {
            GetWindowThreadProcessId(foreground, null_mut())
        } else {
            0
        };
        let attached = foreground_thread != 0
            && foreground_thread != me
            && AttachThreadInput(me, foreground_thread, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(me, foreground_thread, 0);
        }
    }
    let focused_at_start = unsafe { GetForegroundWindow() } == hwnd;

    let timer = unsafe {
        CreateWaitableTimerExW(
            null_mut(),
            null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS,
        )
    };
    let high_res = timer != 0;
    if !high_res {
        unsafe {
            timeBeginPeriod(1);
        }
    }

    let team = Team::new(args.work);
    let period = Duration::from_secs_f64(1.0 / 60.0);
    let warmup = Duration::from_secs_f64(args.warmup);
    let measure_len = Duration::from_secs_f64(args.seconds);

    let start = Instant::now();
    let mut next_deadline = start + period;
    let mut last_present = start;
    let mut measuring = false;
    let mut measure_start = start;
    let mut next_fg = start;
    let mut fg_now = 0u8;
    let mut fg_true = 0u32;
    let mut fg_total = 0u32;
    let mut quit_early = false;

    let capacity = (args.seconds * 70.0) as usize + 1024;
    let mut frames: Vec<Frame> = Vec::with_capacity(capacity);
    let mut overflow = 0usize;
    let mut msg: Msg = unsafe { std::mem::zeroed() };

    loop {
        // Pump messages without blocking.
        loop {
            let got = unsafe { PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) };
            if got == 0 {
                break;
            }
            if msg.message == WM_QUIT {
                quit_early = true;
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if quit_early || QUIT.load(Ordering::SeqCst) {
            quit_early = true;
            break;
        }

        let t0 = Instant::now();
        if !measuring && t0 >= start + warmup {
            measuring = true;
            measure_start = t0;
            next_fg = t0;
        }
        if measuring {
            if t0.duration_since(measure_start) >= measure_len {
                break;
            }
            if t0 >= next_fg {
                fg_now = u8::from(unsafe { GetForegroundWindow() } == hwnd);
                fg_total += 1;
                fg_true += u32::from(fg_now);
                while next_fg <= t0 {
                    next_fg += Duration::from_secs(1);
                }
            }
        }

        team.frame();
        let t_done = Instant::now();
        let t_present = wait_until(next_deadline, timer);

        if measuring {
            let frame = Frame {
                t_ms: ms_between(measure_start, t0),
                work_ms: ms_between(t0, t_done),
                interval_ms: ms_between(last_present, t_present),
                fg: fg_now,
            };
            if frames.len() < capacity {
                frames.push(frame);
            } else {
                overflow += 1;
            }
        }
        last_present = t_present;
        next_deadline += period;
        if next_deadline <= t_present {
            next_deadline = t_present + period;
        }
    }

    team.shutdown();
    if high_res && timer != 0 {
        unsafe {
            CloseHandle(timer);
        }
    }
    if !high_res {
        unsafe {
            timeEndPeriod(1);
        }
    }
    unsafe {
        UnregisterClassW(class.as_ptr(), instance);
    }

    let mut write_error = None;
    if let Ok(file) = File::create(&args.out) {
        let mut out = BufWriter::new(file);
        let result = (|| -> std::io::Result<()> {
            writeln!(out, "t_ms,work_ms,interval_ms,fg")?;
            for f in &frames {
                writeln!(
                    out,
                    "{:.3},{:.3},{:.3},{}",
                    f.t_ms, f.work_ms, f.interval_ms, f.fg
                )?;
            }
            out.flush()
        })();
        if let Err(error) = result {
            write_error = Some(error.to_string());
        }
    } else {
        write_error = Some(format!("cannot create {}", args.out));
    }

    let span_s: f64 = frames.iter().map(|f| f.interval_ms).sum::<f64>() / 1000.0;
    let misses = frames
        .iter()
        .filter(|f| f.interval_ms > 1000.0 / 60.0 + 2.0)
        .count();
    println!(
        "game frames={} span_s={:.3} focus_seconds={}/{} misses={} overflow={} timer={} quit_early={} work={} focused_at_start={}",
        frames.len(),
        span_s,
        fg_true,
        fg_total,
        misses,
        overflow,
        if high_res { "highres" } else { "sleep-fallback" },
        u8::from(quit_early),
        args.work,
        u8::from(focused_at_start)
    );
    if let Some(error) = write_error {
        eprintln!("game: failed to write CSV: {error}");
        std::process::exit(5);
    }
}
