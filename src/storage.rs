//! Two local disks, bounded history and a background cache inventory.
mod development;
mod receipts;
mod scan;
mod writers;
pub use receipts::{Receipt, read as receipts};
use std::{
    collections::VecDeque,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW},
    System::{
        SystemInformation::GetTickCount,
        Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
            THREAD_MODE_BACKGROUND_END,
        },
        WindowsProgramming::DRIVE_FIXED,
    },
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};
pub const GIB: u64 = 1 << 30;
pub const LOW: u64 = 30 * GIB;
pub const CRITICAL: u64 = 10 * GIB;
pub const NAMES: [&str; 10] = [
    "Node compiler",
    "Jest tests",
    "Go compiler",
    "Expo downloads",
    "Code indexes",
    "NVIDIA downloads",
    "SAQR recordings",
    "Codex history",
    "OpenCode history",
    "Docker virtual disk",
];
const COUNT: usize = NAMES.len();
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Drive {
    pub free: u64,
    pub total: u64,
    pub loss: u64,
    pub minutes: u64,
    pub to_critical: u64,
}
impl Drive {
    pub fn low(self) -> bool {
        self.total > 0 && self.free < LOW
    }
    pub fn alert(self) -> u8 {
        if self.total == 0 {
            0
        } else if self.free < CRITICAL {
            3
        } else if self.loss >= 2 * GIB || self.to_critical > 0 {
            2
        } else if self.low() {
            1
        } else {
            0
        }
    }
}
fn disk(letter: u8) -> Drive {
    let path = [letter as u16, 58, 92, 0];
    let mut d = Drive::default();
    unsafe {
        if GetDriveTypeW(path.as_ptr()) != DRIVE_FIXED
            || GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut d.free,
                &mut d.total,
                std::ptr::null_mut(),
            ) == 0
        {
            return Drive::default();
        }
    }
    d
}
fn idle() -> bool {
    let mut v = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe { GetLastInputInfo(&mut v) != 0 && GetTickCount().wrapping_sub(v.dwTime) >= 120000 }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Default, Debug, Clone, PartialEq)]
struct Inventory {
    sizes: [u64; COUNT],
    eligible: [u64; 4],
    drives: [u8; COUNT],
    complete: [bool; COUNT],
    attempted: [bool; COUNT],
    removed: u64,
    removed_by: [u64; 4],
    bytes: u64,
    skipped: u64,
    interrupted: bool,
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct View {
    pub disks: [Drive; 2],
    pub auto: bool,
    pub busy: bool,
    pub clearing: bool,
    pub held: bool,
    pub error: bool,
    pub checked: u64,
    pub previous: u64,
    pub partial: bool,
    pub sizes: [u64; COUNT],
    pub drives: [u8; COUNT],
    pub growth: [u64; COUNT],
    pub measured: [u64; COUNT],
    pub eligible: [u64; 4],
    pub cleaned: u64,
    pub removed: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub before: u64,
    pub after: u64,
}
impl View {
    pub fn candidates(&self) -> u64 {
        self.eligible.iter().sum()
    }
    pub fn encode(&self) -> String {
        let mut s = format!(
            "K\t{} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            self.auto,
            self.busy,
            self.clearing,
            self.held,
            self.error,
            self.checked,
            self.previous,
            self.partial,
            self.cleaned,
            self.removed,
            self.bytes,
            self.skipped,
            self.before,
            self.after,
            COUNT
        );
        for d in self.disks {
            let _ = write!(
                s,
                " {} {} {} {} {}",
                d.free, d.total, d.loss, d.minutes, d.to_critical
            );
        }
        for i in 0..COUNT {
            let _ = write!(
                s,
                " {} {} {} {} {}",
                self.sizes[i],
                self.drives[i],
                self.growth[i],
                self.eligible.get(i).unwrap_or(&0),
                self.measured[i]
            );
        }
        s.push('\n');
        s
    }
    pub fn parse(s: &str) -> Option<Self> {
        let mut v = s.split_whitespace();
        let mut r = Self {
            auto: v.next()?.parse().ok()?,
            busy: v.next()?.parse().ok()?,
            clearing: v.next()?.parse().ok()?,
            held: v.next()?.parse().ok()?,
            error: v.next()?.parse().ok()?,
            checked: v.next()?.parse().ok()?,
            previous: v.next()?.parse().ok()?,
            partial: v.next()?.parse().ok()?,
            cleaned: v.next()?.parse().ok()?,
            removed: v.next()?.parse().ok()?,
            bytes: v.next()?.parse().ok()?,
            skipped: v.next()?.parse().ok()?,
            before: v.next()?.parse().ok()?,
            after: v.next()?.parse().ok()?,
            ..Self::default()
        };
        if v.next()?.parse::<usize>().ok()? != COUNT {
            return None;
        }
        for d in &mut r.disks {
            *d = Drive {
                free: v.next()?.parse().ok()?,
                total: v.next()?.parse().ok()?,
                loss: v.next()?.parse().ok()?,
                minutes: v.next()?.parse().ok()?,
                to_critical: v.next()?.parse().ok()?,
            };
        }
        for i in 0..COUNT {
            r.sizes[i] = v.next()?.parse().ok()?;
            r.drives[i] = v.next()?.parse().ok()?;
            if r.drives[i] > 1 {
                return None;
            }
            r.growth[i] = v.next()?.parse().ok()?;
            let amount = v.next()?.parse::<u64>().ok()?;
            if amount > r.sizes[i] || amount > 1 << 55 {
                return None;
            }
            if i < 4 {
                r.eligible[i] = amount;
            }
            r.measured[i] = v.next()?.parse().ok()?;
        }
        v.next().is_none().then_some(r)
    }
    fn finish(&mut self, result: &Inventory, at: u64, before: u64) {
        let mut previous = 0;
        let mut growth = [0; COUNT];
        for i in 0..COUNT {
            if !result.complete[i] {
                continue;
            }
            let old = self.measured[i];
            if old != 0 && self.drives[i] == result.drives[i] {
                growth[i] = result.sizes[i].saturating_sub(self.sizes[i]);
                previous = previous.max(old);
            }
            self.sizes[i] = result.sizes[i];
            self.drives[i] = result.drives[i];
            self.measured[i] = at;
            if i < 4 {
                self.eligible[i] = result.eligible[i];
            }
        }
        self.previous = previous;
        self.growth = growth;
        self.checked = at;
        self.partial = self.measured.contains(&0) || result.complete.iter().any(|c| !c);
        if self.clearing {
            self.cleaned = at;
            self.removed = result.removed;
            self.bytes = result.bytes;
            self.skipped = result.skipped;
            self.before = before;
            self.after = disk(b'C').free;
        }
    }
}
#[derive(Default)]
struct Trend(VecDeque<(u64, u64)>);
impl Trend {
    fn update(&mut self, d: &mut Drive, at: u64) {
        d.loss = 0;
        d.minutes = 0;
        d.to_critical = 0;
        if d.total == 0 || self.0.back().is_some_and(|(t, _)| at < *t || at - t > 120) {
            self.0.clear()
        }
        if d.total == 0 {
            return;
        }
        self.0.retain(|(t, _)| at - *t <= 1800);
        if let Some(&(t, free)) = self.0.front() {
            d.minutes = (at - t) / 60;
            d.loss = free.saturating_sub(d.free);
        }
        if self.0.back().is_none_or(|(t, _)| at - t >= 60) {
            self.0.push_back((at, d.free))
        }
        // Require three full intervals and use the slowest recent decline.
        if d.free > CRITICAL && self.0.len() >= 4 {
            let mut rates = self.0.iter().rev().take(4);
            let &(mut last, mut free) = rates.next().unwrap();
            let mut min = u64::MAX;
            for &(t, f) in rates {
                min = min.min(f.saturating_sub(free).saturating_mul(60) / (last - t));
                (last, free) = (t, f);
            }
            if min >= 64 << 20 && d.free <= self.0.back().unwrap().1 {
                let eta = (d.free - CRITICAL).div_ceil(min);
                if eta <= 60 {
                    d.to_critical = eta;
                }
            }
        }
    }
}
#[derive(Debug, Default)]
pub struct Insights {
    pub active: String,
    pub reason: String,
    pub development: String,
    pub reviewed: u64,
    pub folders: Vec<(String, u64, u64, u64, u64)>,
    pub duplicates: (u64, u64),
    pub writers: String,
    pub checked: u64,
    pub notes: Vec<(String, u64)>,
}
impl Insights {
    pub fn publish(&self, s: &mut String) {
        let _ = writeln!(s, "k\t{}", self.reason);
        let _ = writeln!(s, "j\t{}\t{}", self.reviewed, self.development);
        let _ = writeln!(s, "i\t{}\t{}\t{}", self.active, self.checked, self.writers);
    }
}
pub struct Monitor {
    pub insights: Insights,
    inspect: Option<thread::JoinHandle<std::io::Result<String>>>,
    request: Option<u8>,
    last_probe: u64,
    pub view: View,
    dir: PathBuf,
    next: Instant,
    due: Instant,
    trends: [Trend; 2],
    worker: Option<thread::JoinHandle<Inventory>>,
    stop: Arc<AtomicBool>,
    manual: bool,
    defer_ticks: u8,
    worker_clear: bool,
    worker_manual: bool,
    worker_before: u64,
    runs: u64,
    tried: [u64; COUNT],
    levels: [u8; 2],
    last_warning: [u64; 2],
    pub notice: Option<String>,
    pub receipts_failed: bool,
}
impl View {
    /// Every location the cleaner may touch was read to the end recently.
    pub fn fresh(&self, at: u64) -> bool {
        measured_within(self, at, 600)
    }
}
fn measured_within(v: &View, at: u64, age: u64) -> bool {
    (0..4).all(|i| v.measured[i] > 0 && at.saturating_sub(v.measured[i]) <= age)
}
fn allowed(v: &View, at: u64) -> bool {
    v.auto
        && !v.held
        && measured_within(v, at, 86400)
        && v.disks[0].total > 0
        && v.disks[0].free < CRITICAL
        && v.candidates() >= 64 << 20
        && at.saturating_sub(v.cleaned) >= 86400
}
fn pressure_stop(
    hold: bool,
    defer: bool,
    manual: bool,
    clearing: bool,
    idle: bool,
    ticks: u8,
) -> (bool, u8) {
    if hold {
        return (true, 0);
    }
    if manual {
        return (false, 0);
    }
    if clearing {
        return (defer || !idle, 0);
    }
    if defer {
        let next = ticks.saturating_add(1);
        (next >= 5, next)
    } else {
        (false, 0)
    }
}
impl Monitor {
    pub fn new(dir: &Path) -> Self {
        let mut view = fs::read_to_string(dir.join("storage-report.txt"))
            .ok()
            .and_then(|s| View::parse(s.strip_prefix("K\t")?))
            .unwrap_or_default();
        view.auto = fs::read_to_string(dir.join("storage-auto.txt")).is_ok_and(|s| s == "on");
        view.busy = false;
        view.clearing = false;
        view.error = false;
        view.disks = Default::default();
        Self {
            view,
            insights: Default::default(),
            inspect: None,
            request: None,
            last_probe: 0,
            dir: dir.into(),
            next: Instant::now(),
            due: Instant::now(),
            trends: Default::default(),
            worker: None,
            stop: Default::default(),
            manual: false,
            defer_ticks: 0,
            worker_clear: false,
            worker_manual: false,
            worker_before: 0,
            runs: 0,
            tried: [0; COUNT],
            levels: [0; 2],
            last_warning: [0; 2],
            notice: None,
            receipts_failed: receipts::read(dir).is_err(),
        }
    }
    pub fn command(&mut self, cmd: u8) {
        match cmd {
            b'I' | b'J' if !self.active() && !self.manual => self.request = Some(cmd),
            b'B' | b'D' => {
                let on = cmd == b'B';
                self.view.error = crate::files::replace(
                    &self.dir.join("storage-auto.txt"),
                    if on { b"on" } else { b"off" },
                    true,
                )
                .is_err();
                self.view.auto = on && !self.view.error;
                if !on && self.view.clearing {
                    self.stop.store(true, Ordering::Release)
                }
            }
            b'S' | b'H' if !self.active() && self.request.is_none() => {
                self.manual = true;
                self.due = Instant::now();
                self.view.clearing =
                    cmd == b'H' && self.view.fresh(now()) && self.view.candidates() > 0;
            }
            _ => (),
        }
    }
    pub fn active(&self) -> bool {
        self.worker.is_some() || self.inspect.is_some()
    }
    pub fn update(&mut self, budget: crate::coordination::Budget) {
        let hold = budget.hold;
        if self.insights.reason != budget.reason {
            self.insights.reason = budget.reason.to_owned();
        }
        self.notice = None;
        self.view.held = hold;
        let time = Instant::now();
        let at = now();
        let busy = budget.defer;
        let active = self.active();
        let idle_now = if !hold && !self.manual && self.view.clearing {
            idle()
        } else {
            true
        };
        let (cancel, ticks) = pressure_stop(
            hold,
            busy,
            self.manual,
            self.view.clearing,
            idle_now,
            self.defer_ticks,
        );
        if active {
            self.defer_ticks = ticks;
            if cancel {
                self.stop.store(true, Ordering::Release);
            }
        } else {
            self.defer_ticks = 0;
        }
        if self.inspect.as_ref().is_some_and(|j| j.is_finished()) {
            let result = match self.inspect.take().unwrap().join() {
                Ok(Ok(v)) if !v.is_empty() => v,
                Ok(Ok(_)) => "I stopped the check to make room for other work.".into(),
                _ => "Windows could not complete this check.".into(),
            };
            if self.insights.active == "development" {
                self.insights.reviewed = at;
                self.insights.development = result;
            } else {
                self.insights.checked = at;
                self.insights.writers = result;
            }
            self.manual = false;
            self.insights.active.clear();
        }
        if self.worker.as_ref().is_some_and(|t| t.is_finished()) {
            let job = self.worker.take().unwrap();
            self.view.busy = false;
            if let Ok(result) = job.join() {
                let interrupted = result.interrupted || self.stop.load(Ordering::Acquire);
                let clear = self.worker_clear;
                let automatic = !self.worker_manual;
                let before = self.worker_before;
                self.view.finish(&result, at, before);
                self.view.clearing = false;
                self.worker_clear = false;
                self.worker_manual = false;
                self.worker_before = 0;
                self.runs += 1;
                for i in (0..COUNT).filter(|&i| result.attempted[i]) {
                    self.tried[i] = self.runs;
                }
                let all = result.complete[..4].iter().all(|&c| c);
                let sizes_now = std::array::from_fn(|i| result.sizes[i]);
                if clear {
                    let receipt = Receipt {
                        at,
                        automatic,
                        complete: all,
                        files: result.removed,
                        bytes: result.bytes,
                        skipped: result.skipped,
                        removed: result.removed_by,
                        before: self.view.before,
                        after: self.view.after,
                        sizes: std::array::from_fn(|i| self.view.sizes[i]),
                        refill_at: 0,
                        refill: 0,
                    };
                    if receipts::record(&self.dir, Some(&receipt), at, all, sizes_now).is_err() {
                        self.receipts_failed = true;
                    }
                } else if all && receipts::record(&self.dir, None, at, true, sizes_now).is_err() {
                    self.receipts_failed = true;
                }
                self.next = time;
                self.due = time
                    + Duration::from_secs(if interrupted {
                        300
                    } else if self.view.disks.iter().any(|d| d.low()) {
                        3600
                    } else {
                        21600
                    });
                self.view.error = crate::files::replace(
                    &self.dir.join("storage-report.txt"),
                    self.view.encode().as_bytes(),
                    true,
                )
                .is_err();
            } else {
                if self.worker_clear {
                    let receipt = Receipt {
                        at,
                        automatic: !self.worker_manual,
                        before: self.worker_before,
                        after: disk(b'C').free,
                        sizes: std::array::from_fn(|i| self.view.sizes[i]),
                        ..Default::default()
                    };
                    self.receipts_failed |=
                        receipts::record(&self.dir, Some(&receipt), at, false, receipt.sizes)
                            .is_err();
                }
                self.worker_clear = false;
                self.worker_manual = false;
                self.worker_before = 0;
                self.view.error = true;
                self.view.clearing = false;
                self.due = time + Duration::from_secs(600)
            }
            self.manual = false;
        }
        if time >= self.next {
            self.view.disks = [disk(b'C'), disk(b'D')];
            for (i, d) in self.view.disks.iter_mut().enumerate() {
                self.trends[i].update(d, at);
                let level = d.alert();
                if level > self.levels[i] {
                    self.due = self.due.min(time + Duration::from_secs(30));
                    if !hold
                        && (level >= 2 || i == 0)
                        && (level == 3 || at.saturating_sub(self.last_warning[i]) >= 1800)
                    {
                        if level >= 2 {
                            self.last_warning[i] = at;
                        }
                        self.notice = if d.to_critical > 0 {
                            Some(format!(
                                "{}: could fall below 10 GiB free in about {} min at this pace.",
                                ["C", "D"][i],
                                d.to_critical
                            ))
                        } else {
                            Some(format!(
                                "{}: has {:.1} GiB free. Open Storage in SAQR Studio to see what grew.",
                                ["C", "D"][i],
                                d.free as f64 / GIB as f64
                            ))
                        };
                    }
                }
                if !hold
                    && !(self.levels[i] == 3 && d.free < CRITICAL + GIB)
                    && (level > 0 || d.free > LOW + 2 * GIB)
                {
                    self.levels[i] = level
                }
            }
            self.next = time
                + Duration::from_secs(if self.view.disks.iter().any(|d| d.low()) {
                    30
                } else {
                    60
                });
        }
        if self.worker.is_some() || self.inspect.is_some() {
            return;
        }
        if hold {
            self.request = None;
            self.manual = false;
            self.view.clearing = false;
            return;
        }
        let fast = self
            .view
            .disks
            .iter()
            .any(|d| d.loss >= 2 * GIB || d.to_critical > 0);
        if self.request.is_some()
            || (!self.manual && !busy && fast && at.saturating_sub(self.last_probe) >= 900)
        {
            self.manual = self.request.is_some();
            let dev = self.request.take() == Some(b'J');
            if !dev {
                self.last_probe = at;
            }
            self.stop = Arc::default();
            self.defer_ticks = 0;
            let stop = self.stop.clone();
            self.inspect = thread::Builder::new()
                .name("storage-check".into())
                .spawn(move || {
                    if dev {
                        development::run(&stop)
                    } else {
                        writers::run(&stop)
                    }
                })
                .ok();
            self.insights.active = if self.inspect.is_some() {
                if dev { "development" } else { "writes" }
            } else {
                self.view.error = true;
                ""
            }
            .into();
            return;
        }
        let auto =
            !self.manual && time < self.due && !busy && allowed(&self.view, at) && idle() && {
                let d = disk(b'C');
                d.total > 0 && d.free < CRITICAL
            };
        if !self.manual && !auto && (time < self.due || busy) {
            return;
        }
        let Some(home) =
            std::env::home_dir().filter(|h| h.parent() == Some(Path::new(r"C:\Users")))
        else {
            self.view.error = true;
            self.view.clearing = false;
            self.due = time + Duration::from_secs(3600);
            self.manual = false;
            return;
        };
        let clear = auto || self.view.clearing;
        if clear {
            self.view.disks[0] = disk(b'C');
        }
        let before = if clear { self.view.disks[0].free } else { 0 };
        let manual = self.manual;
        let order = scan::order(&self.tried, clear);
        self.stop = Arc::default();
        self.defer_ticks = 0;
        let token = self.stop.clone();
        let dir = self.dir.clone();
        self.worker = thread::Builder::new()
            .name("storage".into())
            .spawn(move || {
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
                let result = scan::run(&home, &dir, clear, &token, order);
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
                result
            })
            .ok();
        self.view.busy = self.worker.is_some();
        self.view.clearing = self.view.busy && clear;
        self.worker_clear = self.view.busy && clear;
        self.worker_manual = manual;
        self.worker_before = before;
        if !self.view.busy {
            self.view.error = true;
            self.manual = false;
            self.due = time + Duration::from_secs(300);
        }
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_round_trip_and_pause_blocks_requests() {
        let path = std::env::temp_dir().join(format!("saqr-storage-pref-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let mut m = Monitor::new(&path);
        assert!(!m.view.auto);
        m.command(b'B');
        assert!(Monitor::new(&path).view.auto);
        m.command(b'D');
        assert!(!Monitor::new(&path).view.auto);
        m.view.eligible[0] = GIB;
        m.view.checked = now();
        for m in &mut m.view.measured[..4] {
            *m = now();
        }
        m.command(b'H');
        assert!(m.view.clearing);
        m.update(crate::coordination::Budget {
            hold: true,
            defer: true,
            reason: "paused",
        });
        assert!(!m.view.clearing && m.worker.is_none());
        for m in &mut m.view.measured[..4] {
            *m = now() - 601;
        }
        m.command(b'H');
        assert!(!m.view.clearing);
        fs::remove_file(path.join("storage-auto.txt")).unwrap();
        fs::remove_dir(path).unwrap();
    }
    #[test]
    fn projection_requires_sustained_loss_and_uses_slowest_rate() {
        let mut t = Trend::default();
        let mut d = Drive {
            total: 256 * GIB,
            ..Default::default()
        };
        for (i, n) in [20, 18, 17].iter().enumerate() {
            d.free = n * GIB;
            t.update(&mut d, 60 * i as u64);
            assert_eq!(d.to_critical, 0);
        }
        d.free = 15 * GIB;
        t.update(&mut d, 180);
        assert_eq!(d.to_critical, 5);
        d.free += GIB;
        t.update(&mut d, 210);
        assert_eq!(d.to_critical, 0);
        t.update(&mut d, 240);
        assert_eq!(d.to_critical, 0);
    }
    #[test]
    fn rapid_loss_window_resets_on_gaps() {
        let mut t = Trend::default();
        let mut d = Drive {
            free: 52 * GIB,
            total: 256 * GIB,
            ..Default::default()
        };
        t.update(&mut d, 0);
        d.free -= 2 * GIB;
        t.update(&mut d, 60);
        assert_eq!(d.alert(), 2);
        assert_eq!(d.minutes, 1);
        d.loss = 0;
        t.update(&mut d, 500);
        assert_eq!(d.alert(), 0);
        d.free = LOW - 1;
        assert_eq!(d.alert(), 1);
        d.free = CRITICAL - 1;
        assert_eq!(d.alert(), 3);
        assert_eq!(Drive::default().alert(), 0);
    }
    #[test]
    fn no_automatic_clean_without_consent_low_space_and_cooldown() {
        let at = 100_000;
        let mut v = View::default();
        v.disks[0] = Drive {
            total: 256 * GIB,
            free: GIB,
            ..Default::default()
        };
        v.eligible[0] = GIB;
        v.auto = true;
        assert!(!allowed(&v, at));
        for m in &mut v.measured[..4] {
            *m = at - 100;
        }
        assert!(allowed(&v, at));
        assert_eq!(v.measured[4], 0);
        assert_eq!(v.measured[9], 0);
        v.partial = true;
        assert!(allowed(&v, at));
        v.partial = false;
        v.auto = false;
        assert!(!allowed(&v, at));
        v.auto = true;
        for i in 0..4 {
            let m = v.measured[i];
            v.measured[i] = 0;
            assert!(!allowed(&v, at));
            v.measured[i] = at - 86401;
            assert!(!allowed(&v, at));
            v.measured[i] = at - 86400;
            assert!(allowed(&v, at));
            v.measured[i] = m;
        }
        v.held = true;
        assert!(!allowed(&v, at));
        v.held = false;
        v.disks[0].total = 0;
        assert!(!allowed(&v, at));
        v.disks[0].total = 256 * GIB;
        v.disks[0].free = CRITICAL;
        assert!(!allowed(&v, at));
        v.disks[0].free = GIB;
        v.eligible = [0; 4];
        v.eligible[0] = (64 << 20) - 1;
        assert!(!allowed(&v, at));
        v.eligible[0] = 64 << 20;
        assert!(allowed(&v, at));
        v.cleaned = at - 86400 + 1;
        assert!(!allowed(&v, at));
        v.cleaned = at - 86400;
        assert!(allowed(&v, at));
    }
    #[test]
    fn growth_and_wire_format() {
        let mut v = View::default();
        let mut inv = Inventory {
            complete: [true; COUNT],
            ..Default::default()
        };
        inv.sizes[1] = GIB;
        v.finish(&inv, 10, 0);
        assert_eq!(v.growth[1], 0);
        assert_eq!(v.measured[1], 10);
        inv.sizes[1] += 100;
        v.finish(&inv, 20, 0);
        assert_eq!(v.growth[1], 100);
        assert_eq!(v.previous, 10);
        assert_eq!(View::parse(&v.encode()[2..]), Some(v.clone()));
        let short = v.encode().rsplit_once(' ').unwrap().0.to_owned();
        assert!(View::parse(&short).is_none());
        let extra = format!("{} 1", v.encode());
        assert!(View::parse(&extra).is_none());
        inv.complete[1] = false;
        inv.sizes[1] += 500;
        v.finish(&inv, 30, 0);
        assert_eq!(v.sizes[1], GIB + 100);
        assert_eq!(v.measured[1], 20);
        assert_eq!(v.checked, 30);
        assert!(v.partial);
        assert_eq!(v.previous, 20);
        assert!(View::parse("true false").is_none());
    }
    #[test]
    fn interrupted_run_keeps_previous_complete_measurements() {
        let mut v = View::default();
        let mut first = Inventory {
            complete: [true; COUNT],
            ..Default::default()
        };
        first.sizes[1] = GIB;
        first.sizes[2] = 2 * GIB;
        first.drives[2] = 1;
        first.eligible[2] = GIB;
        v.finish(&first, 100, 0);
        assert_eq!(v.measured[2], 100);
        let mut second = Inventory::default();
        second.complete[1] = true;
        second.sizes[1] = GIB + 500;
        second.eligible[1] = 50;
        second.complete[3] = true;
        second.sizes[3] = 7 * GIB;
        second.drives[3] = 1;
        v.finish(&second, 200, 0);
        assert_eq!(
            (v.sizes[1], v.measured[1], v.eligible[1]),
            (GIB + 500, 200, 50)
        );
        assert_eq!(v.growth[1], 500);
        assert_eq!(
            (v.sizes[2], v.drives[2], v.measured[2], v.eligible[2]),
            (2 * GIB, 1, 100, GIB)
        );
        assert_eq!(v.growth[2], 0);
        assert_eq!((v.sizes[3], v.measured[3]), (7 * GIB, 200));
        assert_eq!(v.previous, 100);
        assert_eq!(v.checked, 200);
        assert!(v.partial);
    }
    #[test]
    fn crashed_clean_still_leaves_an_interrupted_receipt() {
        let path = std::env::temp_dir().join(format!("saqr-storage-crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        let mut m = Monitor::new(&path);
        let worker = thread::spawn(|| -> Inventory { std::panic::resume_unwind(Box::new(())) });
        while !worker.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        m.worker = Some(worker);
        m.worker_clear = true;
        m.worker_before = GIB;
        m.update(crate::coordination::Budget {
            hold: true,
            ..Default::default()
        });
        let list = receipts::read(&path).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].automatic && !list[0].complete);
        assert_eq!((list[0].before, list[0].files), (GIB, 0));
        assert!(!m.worker_clear && !m.active());
        drop(m);
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn corrupt_receipts_are_reported_and_left_alone() {
        let path =
            std::env::temp_dir().join(format!("saqr-storage-receipt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        let file = path.join("storage-receipts.csv");
        fs::write(&file, b"not receipts").unwrap();
        let m = Monitor::new(&path);
        assert!(m.receipts_failed);
        assert_eq!(fs::read(&file).unwrap(), b"not receipts");
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn growth_requires_a_complete_measurement_on_the_same_drive() {
        let mut v = View::default();
        let mut inv = Inventory::default();
        inv.complete[2] = true;
        inv.sizes[2] = GIB;
        v.finish(&inv, 10, 0);
        assert!(v.partial);
        inv.sizes[2] = GIB + 50;
        inv.drives[2] = 1;
        v.finish(&inv, 20, 0);
        assert_eq!((v.growth[2], v.previous), (0, 0));
        inv.sizes[2] += 20;
        v.finish(&inv, 30, 0);
        assert_eq!((v.growth[2], v.previous), (20, 20));
    }
    #[test]
    fn pressure_stop_tolerates_four_defer_ticks_but_not_five_or_hold() {
        let mut ticks = 0;
        for _ in 0..4 {
            let (stop, next) = pressure_stop(false, true, false, false, true, ticks);
            assert!(!stop);
            ticks = next;
        }
        let (stop, next) = pressure_stop(false, true, false, false, true, ticks);
        assert!(stop);
        assert_eq!(next, 5);
        assert_eq!(
            pressure_stop(false, false, false, false, true, 5),
            (false, 0)
        );
        assert_eq!(pressure_stop(true, false, false, false, true, 0), (true, 0));
        assert_eq!(pressure_stop(true, false, true, true, true, 0), (true, 0));
        assert_eq!(pressure_stop(false, true, false, true, true, 0), (true, 0));
        assert_eq!(
            pressure_stop(false, false, false, true, false, 0),
            (true, 0)
        );
        assert_eq!(pressure_stop(false, true, true, false, true, 0), (false, 0));
    }
    #[test]
    #[ignore = "read-only benchmark on the installed user's folders"]
    fn storage_profile() {
        let start = Instant::now();
        for _ in 0..1000 {
            for c in b"CD" {
                std::hint::black_box(disk(*c));
            }
        }
        println!("1000 pairs {:?}", start.elapsed());
        let home = std::env::home_dir().unwrap();
        let dir = std::env::current_dir().unwrap();
        for _ in 0..3 {
            let t = Instant::now();
            let inv = scan::run(
                &home,
                &dir,
                false,
                &AtomicBool::new(false),
                scan::order(&[0; COUNT], false),
            );
            println!("{:?} {inv:?}", t.elapsed());
            assert_eq!(inv.removed, 0);
        }
    }
}
