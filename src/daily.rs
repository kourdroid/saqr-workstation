//! Bounded local aggregates. No file names, process names, command lines or PIDs.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
const HEADER: &str = "local_day,observed_s,gaming_s,pressure_s,managed_s,interventions,lowered,restored,peak_cpu_pct,min_free_mib";
const LIMIT: usize = 14;
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Day {
    pub date: String,
    pub observed: u64,
    pub gaming: u64,
    pub pressure: u64,
    pub managed: u64,
    pub runs: u64,
    pub lowered: u64,
    pub restored: u64,
    pub peak: Option<u8>,
    pub free: Option<usize>,
}
impl Day {
    fn parse(line: &str) -> Option<Self> {
        let mut v = line.split(',');
        let date = v.next()?;
        if date.len() != 10
            || !date.bytes().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            return None;
        }
        let mut day = Self {
            date: date.into(),
            ..Default::default()
        };
        for n in [
            &mut day.observed,
            &mut day.gaming,
            &mut day.pressure,
            &mut day.managed,
            &mut day.runs,
            &mut day.lowered,
            &mut day.restored,
        ] {
            *n = v.next()?.parse().ok()?;
            if *n > 1_000_000_000 {
                return None;
            }
        }
        let peak = v.next()?;
        if !peak.is_empty() {
            let n = peak.parse().ok()?;
            if n > 100 {
                return None;
            }
            day.peak = Some(n)
        }
        let free = v.next()?;
        if !free.is_empty() {
            day.free = Some(free.parse().ok()?)
        }
        v.next().is_none().then_some(day)
    }
    fn write(&self, file: &mut File) -> io::Result<()> {
        writeln!(
            file,
            "{},{},{},{},{},{},{},{},{},{}",
            self.date,
            self.observed,
            self.gaming,
            self.pressure,
            self.managed,
            self.runs,
            self.lowered,
            self.restored,
            self.peak.map(|v| v.to_string()).unwrap_or_default(),
            self.free.map(|v| v.to_string()).unwrap_or_default()
        )
    }
}
pub fn read(dir: &Path) -> io::Result<Vec<Day>> {
    let file = match File::open(dir.join("saqr-daily.csv")) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut data = String::new();
    file.take(16385).read_to_string(&mut data)?;
    let mut lines = data.lines();
    if data.len() > 16384 || lines.next() != Some(HEADER) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut days = Vec::new();
    for line in lines {
        let day = Day::parse(line).ok_or(io::ErrorKind::InvalidData)?;
        if days.len() == LIMIT || days.iter().any(|x: &Day| x.date == day.date) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        days.push(day);
    }
    Ok(days)
}
fn local_day() -> String {
    let mut t = Default::default();
    unsafe { GetLocalTime(&mut t) }
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}
#[derive(Default, Copy, Clone)]
pub struct Reading {
    pub gaming: bool,
    pub pressure: bool,
    pub managing: bool,
    pub lowered: u64,
    pub restored: u64,
    pub free: Option<usize>,
    pub cpu: Option<f64>,
}
pub struct Journal {
    dir: PathBuf,
    days: Vec<Day>,
    prior: Reading,
    previous: Instant,
    last_save: Instant,
    dirty: bool,
    unreadable: bool,
    pub failed: bool,
}
impl Journal {
    pub fn new(dir: &Path) -> Self {
        let history = read(dir);
        let unreadable = history.is_err();
        let now = Instant::now();
        Self {
            dir: dir.into(),
            days: history.unwrap_or_default(),
            prior: Reading::default(),
            previous: now,
            last_save: now,
            dirty: false,
            unreadable,
            failed: unreadable,
        }
    }
    fn day(&mut self, date: &str) -> &mut Day {
        if self.days.last().is_none_or(|d| d.date != date) {
            let current = self
                .days
                .iter()
                .position(|d| d.date == date)
                .map(|idx| self.days.remove(idx))
                .unwrap_or_else(|| Day {
                    date: date.into(),
                    ..Default::default()
                });
            if self.days.len() >= LIMIT {
                self.days.remove(0);
            }
            self.days.push(current);
        }
        self.days.last_mut().unwrap()
    }
    fn record(&mut self, now: Instant, date: &str, s: Reading) {
        let delta = now.duration_since(self.previous);
        let seconds = if delta > Duration::from_secs(20) {
            self.previous = now;
            0
        } else {
            let whole = delta.as_secs();
            self.previous += Duration::from_secs(whole);
            whole
        };
        let old = self.prior;
        self.prior = s;
        self.dirty = true;
        if let Some(d) = self.days.last_mut() {
            d.observed += seconds;
            if old.gaming {
                d.gaming += seconds
            }
            if old.managing {
                d.managed += seconds
            }
            if old.pressure {
                d.pressure += seconds
            }
        }
        let d = self.day(date);
        d.runs += u64::from(s.managing && !old.managing);
        d.lowered += s.lowered.saturating_sub(old.lowered);
        d.restored += s.restored.saturating_sub(old.restored);
        if let Some(free) = s.free {
            d.free = Some(d.free.unwrap_or(free).min(free))
        }
        if let Some(cpu) = s.cpu {
            d.peak = Some(d.peak.unwrap_or(0).max(cpu.round().clamp(0., 100.) as u8))
        }
    }
    pub fn observe(&mut self, s: Reading) {
        if self.unreadable {
            return;
        }
        let now = Instant::now();
        let ended = self.prior.managing && !s.managing;
        let date = local_day();
        let first = self.days.last().is_none_or(|d| d.date != date);
        self.record(now, &date, s);
        if first || ended || now.duration_since(self.last_save) >= Duration::from_secs(60) {
            self.flush();
        }
    }
    fn save(&self) -> io::Result<()> {
        let path = self.dir.join("saqr-daily.csv");
        let tmp = self
            .dir
            .join(format!("saqr-daily.{}.tmp", std::process::id()));
        let mut out = File::create_new(&tmp)?;
        let result = (|| {
            writeln!(out, "{HEADER}")?;
            for d in &self.days {
                d.write(&mut out)?
            }
            out.flush()?;
            drop(out);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
    pub fn flush(&mut self) {
        if self.dirty && !self.unreadable {
            self.failed = self.save().is_err();
            self.dirty = self.failed;
            self.last_save = Instant::now();
        }
    }
}
impl Drop for Journal {
    fn drop(&mut self) {
        self.flush()
    }
}
#[test]
fn restart_rollover_sleep_and_external_files() {
    let dir = std::env::temp_dir().join(format!("saqr-daily-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut log = Journal::new(&dir);
    let t = log.previous;
    let hot = Reading {
        managing: true,
        pressure: true,
        gaming: true,
        lowered: 7,
        free: Some(2200),
        ..Default::default()
    };
    log.record(t, "2026-12-01", hot);
    log.record(
        t + Duration::from_secs(6),
        "2026-12-02",
        Reading {
            restored: 7,
            lowered: 7,
            ..Default::default()
        },
    );
    log.record(
        t + Duration::from_secs(600),
        "2026-12-02",
        Reading {
            restored: 7,
            lowered: 7,
            ..Default::default()
        },
    );
    drop(log);
    let mut log = Journal::new(&dir);
    assert_eq!(log.days[0].managed, 6);
    assert_eq!(log.days[1].observed, 0);
    assert_eq!(log.days[1].restored, 7);
    log.record(log.previous, "2026-12-02", hot);
    assert_eq!(log.days[1].restored, 7);
    assert_eq!(log.days[1].lowered, 7);
    for day in 3..=18 {
        log.record(log.previous, &format!("2026-12-{day:02}"), hot)
    }
    drop(log);
    assert_eq!(read(&dir).unwrap().len(), LIMIT);
    let path = dir.join("saqr-daily.csv");
    fs::write(&path, "foreign data").unwrap();
    let mut log = Journal::new(&dir);
    log.observe(hot);
    drop(log);
    assert_eq!(fs::read_to_string(&path).unwrap(), "foreign data");
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
