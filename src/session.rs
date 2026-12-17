//! One aggregate per foreground interval. Never log executable paths, PIDs or command lines.
use crate::health::Memory;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};
const HEADER: &str = "version,end_unix_s,duration_ms,cpu_samples,avg_cpu_pct,peak_cpu_pct,min_available_mib,peak_commit_pct,pressure_samples,peak_workers,peak_busy,peak_lowered,regulated_samples";
#[derive(Default, Debug, Copy, Clone)]
pub struct Changes {
    pub lowered: u64,
    pub restored: u64,
    pub ended: u64,
    pub external: u64,
}

const LIMIT: usize = 32;
fn header() -> String {
    format!("{},ended,external", previous_header())
}
fn previous_header() -> String {
    format!("{HEADER},observed_s,managed_s,low_periods,lowered,restored,complete")
}
#[derive(Default, Debug, Clone, Copy)]
pub struct Periods {
    low: bool,
    seen: bool,
    count: u64,
}
impl Periods {
    pub fn observe(&mut self, mem: Option<Memory>) {
        if let Some(m) = mem {
            let low = m.under_pressure();
            self.count += u64::from(low && !self.low);
            self.low = low;
            self.seen = true;
        }
    }
    pub fn count(self) -> Option<u64> {
        self.seen.then_some(self.count)
    }
}
#[derive(Default, Debug, Copy, Clone, PartialEq)]
pub struct Recap {
    pub seconds: u64,
    pub managed: u64,
    pub periods: Option<u64>,
    pub lowered: u64,
    pub restored: u64,
    pub complete: bool,
    pub ended: u64,
    pub external: u64,
}
impl Recap {
    pub fn encode(&self) -> String {
        format!(
            "{},{},{},{},{},{},{},{}",
            self.seconds,
            self.managed,
            self.periods.map(|n| n.to_string()).unwrap_or_default(),
            self.lowered,
            self.restored,
            self.complete,
            self.ended,
            self.external
        )
    }
    pub fn parse(row: &str) -> Option<Self> {
        let mut fields = row.split(',');
        let mut r = Self {
            seconds: fields.next()?.parse().ok()?,
            managed: fields.next()?.parse().ok()?,
            periods: match fields.next()? {
                "" => None,
                n => Some(n.parse().ok()?),
            },
            lowered: fields.next()?.parse().ok()?,
            restored: fields.next()?.parse().ok()?,
            complete: fields.next()?.parse().ok()?,
            ended: 0,
            external: 0,
        };
        if let Some(n) = fields.next() {
            let ext = fields.next()?;
            if !n.is_empty() || !ext.is_empty() {
                r.ended = n.parse().ok()?;
                r.external = ext.parse().ok()?;
            }
        }
        let settled = r.restored.checked_add(r.ended)?.checked_add(r.external)?;
        (fields.next().is_none()
            && r.managed <= r.seconds
            && settled <= r.lowered
            && (!r.complete || settled == r.lowered))
            .then_some(r)
    }
}
#[derive(Default)]
struct Timeline {
    last: Option<Instant>,
    active: bool,
    total: std::time::Duration,
    managed: std::time::Duration,
    baseline: Changes,
    inherited: bool,
    periods: Periods,
}
impl Timeline {
    fn advance(&mut self, now: Instant, active: bool) {
        if let Some(last) = self.last.replace(now) {
            let dt = now.duration_since(last);
            if dt.as_secs_f64() <= 20. {
                self.total += dt;
                if self.active {
                    self.managed += dt
                }
            }
        }
        self.active = active;
    }
    fn recap(&self, c: Changes) -> Recap {
        let lowered = c.lowered.saturating_sub(self.baseline.lowered);
        let restored = c.restored.saturating_sub(self.baseline.restored);
        Recap {
            seconds: self.total.as_secs(),
            managed: self.managed.as_secs(),
            periods: self.periods.count(),
            lowered,
            restored: restored.min(lowered),
            ended: if self.inherited {
                0
            } else {
                c.ended.saturating_sub(self.baseline.ended)
            },
            external: if self.inherited {
                0
            } else {
                c.external.saturating_sub(self.baseline.external)
            },
            complete: !self.inherited
                && lowered
                    == restored
                        + c.ended.saturating_sub(self.baseline.ended)
                        + c.external.saturating_sub(self.baseline.external),
        }
    }
}

#[derive(Default)]
struct Stats {
    timeline: Timeline,
    n: u64,
    sum: f64,
    peak: f64,
    ram: Option<usize>,
    commit: Option<f64>,
    pressure: u64,
    workers: usize,
    busy: usize,
    lowered: usize,
    regulated: u64,
}
impl Stats {
    fn observe(&mut self, cpu: Option<f64>, mem: Option<Memory>, counts: (usize, usize, usize)) {
        if let Some(c) = cpu {
            self.n += 1;
            self.sum += c;
            self.peak = self.peak.max(c);
        }
        self.timeline.periods.observe(mem);
        if let Some(m) = mem {
            self.ram = Some(self.ram.unwrap_or(usize::MAX).min(m.available_mib));
            self.commit = Some(self.commit.unwrap_or(0.).max(m.percent()));
            self.pressure += u64::from(m.under_pressure());
        }
        self.workers = self.workers.max(counts.0);
        self.busy = self.busy.max(counts.1);
        self.lowered = self.lowered.max(counts.2);
        self.regulated += u64::from(counts.2 > 0);
    }
    fn row(&self, ms: u128, end: u64) -> String {
        let cpu = |v: f64| {
            if self.n == 0 {
                String::new()
            } else {
                format!("{v:.2}")
            }
        };
        format!(
            "{},{end},{ms},{},{},{},{},{},{},{},{},{},{}",
            env!("CARGO_PKG_VERSION"),
            self.n,
            cpu(self.sum / self.n.max(1) as f64),
            cpu(self.peak),
            self.ram.map(|v| v.to_string()).unwrap_or_default(),
            self.commit.map(|v| format!("{v:.2}")).unwrap_or_default(),
            self.pressure,
            self.workers,
            self.busy,
            self.lowered,
            self.regulated
        )
    }
}
fn load(path: &Path) -> io::Result<String> {
    let mut data = String::new();
    match fs::File::open(path) {
        Ok(file) => {
            use std::io::Read;
            file.take(16385).read_to_string(&mut data)?;
            if data.len() > 16384
                || !data
                    .lines()
                    .next()
                    .is_some_and(|h| h == HEADER || h == header() || h == previous_header())
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    Ok(data)
}
pub fn reports(dir: &Path) -> io::Result<Vec<(u64, Recap)>> {
    let data = load(&dir.join("saqr-sessions.csv"))?;
    if data.lines().next() == Some(HEADER) {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    let mut lines = data.lines();
    lines.next();
    for row in lines.rev().take(LIMIT) {
        let mut parts = row.splitn(14, ',');
        let end = parts.nth(1).and_then(|s| s.parse::<u64>().ok());
        let extra = parts.nth(11).ok_or(io::ErrorKind::InvalidData)?;
        if extra == ",,,,," || extra == ",,,,,,," {
            continue;
        }
        list.push((
            end.ok_or(io::ErrorKind::InvalidData)?,
            Recap::parse(extra).ok_or(io::ErrorKind::InvalidData)?,
        ))
    }
    Ok(list)
}
fn append(path: &Path, row: &str) -> io::Result<()> {
    let data = load(path)?;
    let legacy = data.lines().next() == Some(HEADER);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        writeln!(file, "{}", header())?;
        for old in data
            .lines()
            .skip(1.max(data.lines().count().saturating_sub(LIMIT - 1)))
        {
            writeln!(
                file,
                "{old}{}",
                if legacy {
                    ",,,,,,,,"
                } else if data.lines().next() == Some(previous_header().as_str()) {
                    ",,"
                } else {
                    ""
                }
            )?;
        }
        writeln!(file, "{row}")?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub struct Sessions {
    path: PathBuf,
    current: Option<(Instant, Stats)>,
    last: String,
    pub latest: Option<(u64, Recap)>,
    pub failed: bool,
}
impl Sessions {
    pub fn new(dir: &Path) -> Self {
        Self {
            latest: reports(dir).ok().and_then(|v| v.first().copied()),
            failed: false,
            path: dir.join("saqr-sessions.csv"),
            current: None,
            last: "No completed focus interval".into(),
        }
    }
    pub fn sample(
        &mut self,
        baseline: (Changes, usize),
        cpu: Option<f64>,
        mem: Option<Memory>,
        counts: (usize, usize, usize),
    ) {
        // The first CPU delta includes desktop time before focus.
        let active = self.current.is_some();
        let (_, s) = self
            .current
            .get_or_insert_with(|| (Instant::now(), Stats::default()));
        if !active {
            s.timeline.baseline = baseline.0;
            s.timeline.inherited = baseline.1 != 0;
        }
        s.timeline.advance(Instant::now(), counts.2 > 0);
        s.observe(if active { cpu } else { None }, mem, counts);
    }
    pub fn live(&self, changes: Changes) -> Option<Recap> {
        self.current
            .as_ref()
            .map(|(_, s)| s.timeline.recap(changes))
    }
    pub fn finish(&mut self, changes: Changes) {
        let Some((start, mut s)) = self.current.take() else {
            return;
        };
        s.timeline.advance(Instant::now(), false);
        let recap = s.timeline.recap(changes);
        let elapsed = start.elapsed();
        if recap.seconds < 2 && recap.lowered == 0 {
            return;
        }
        let end = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.latest = Some((end, recap));
        self.last = format!(
            "Last game {}s | {}s managing background work",
            recap.seconds, recap.managed
        );
        self.failed = append(
            &self.path,
            &format!("{},{}", s.row(elapsed.as_millis(), end), recap.encode()),
        )
        .is_err();
        if self.failed {
            self.last.push_str(" | save failed");
        }
    }
    pub fn label(&self) -> String {
        self.last.clone()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregates_missing_and_peak() {
        let mut s = Stats::default();
        assert!(s.row(0, 0).contains(",0,0,0,,,,,0,"));
        for (c, ram, n) in [(90., 3000, 5), (70., 6000, 0)] {
            s.observe(
                Some(c),
                Some(Memory {
                    available_mib: ram,
                    commit_mib: 78,
                    limit_mib: 100,
                }),
                (10, 2, n),
            );
        }
        assert!(
            s.row(4000, 4)
                .ends_with(",2,80.00,90.00,3000,78.00,1,10,2,5,1")
        );
    }
    #[test]
    fn bounded_history_preserves_unknown_files() {
        let dir = std::env::temp_dir().join(format!("saqr-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let p = dir.join("sessions.csv");
        for i in 0..36 {
            append(&p, &i.to_string()).unwrap();
        }
        let data = fs::read_to_string(&p).unwrap();
        assert_eq!(data.lines().count(), 33);
        assert_eq!(data.lines().nth(1), Some("4"));
        assert_eq!(data.lines().last(), Some("35"));
        fs::write(&p, "other data").unwrap();
        assert!(append(&p, "new").is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "other data");
        fs::remove_file(p).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

#[test]
fn separate_periods_and_outcomes() {
    let mut t = Timeline::default();
    let start = Instant::now();
    assert_eq!(t.periods.count(), None);
    for (i, free) in [6000, 3000, 3000, 0, 3000, 6000, 3000, 6000, 3000]
        .into_iter()
        .enumerate()
    {
        t.advance(
            start + std::time::Duration::from_secs(i as u64),
            (1..5).contains(&i),
        );
        t.periods.observe((free != 0).then_some(Memory {
            available_mib: free,
            commit_mib: 50,
            limit_mib: 100,
        }));
    }
    t.advance(start + std::time::Duration::from_secs(600), false);
    let mut c = Changes {
        lowered: 7,
        restored: 6,
        ended: 1,
        ..Default::default()
    };
    let r = t.recap(c);
    assert_eq!(
        (r.seconds, r.managed, r.periods, r.complete),
        (8, 4, Some(3), true)
    );
    assert_eq!(Recap::parse(&r.encode()), Some(r));
    c.restored = 7;
    c.ended = 0;
    assert!(t.recap(c).complete);
    assert!(Recap::parse("1,2,0,7,6,true").is_none());
    t.inherited = true;
    assert!(!t.recap(c).complete);
}
#[test]
fn old_rows_survive_without_fabricating_a_recap() {
    let dir = std::env::temp_dir().join(format!("saqr-legacy-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let p = dir.join("saqr-sessions.csv");
    let old = Stats::default().row(3000, 10);
    fs::write(&p, format!("{HEADER}\n{old}\n")).unwrap();
    assert!(reports(&dir).unwrap().is_empty());
    let next = Recap {
        seconds: 7200,
        managed: 1080,
        periods: Some(3),
        lowered: 16,
        restored: 16,
        complete: true,
        ended: 0,
        external: 0,
    };
    append(
        &p,
        &format!("{},{}", Stats::default().row(7200000, 20), next.encode()),
    )
    .unwrap();
    assert_eq!(reports(&dir).unwrap(), vec![(20, next)]);
    assert!(fs::read_to_string(&p).unwrap().contains(&old));
    fs::remove_file(p).unwrap();
    fs::remove_dir(dir).unwrap();
}
