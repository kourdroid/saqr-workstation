//! Timed PresentMon v1 intervals. Never substitute generated frames for displayed frames.
use super::Result;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufRead, BufWriter, Write},
    path::Path,
};
const HEADER: &str = "elapsed_ms,unix_ms,chain,frames,avg_fps,low_1_fps,low_01_fps,p95_ms,p99_ms,worst_ms,worst_at_ms,over_33ms,over_50ms,dropped,display_fps,display_low_1,display_low_01,display_samples";
#[derive(Clone, Copy)]
pub struct Clock {
    pub ticks: u64,
    pub hz: u64,
    pub unix_ms: u64,
}
#[derive(Default)]
struct Samples {
    app: Vec<f32>,
    display: Vec<f32>,
    dropped: usize,
    worst: f32,
    at: u64,
}
impl Samples {
    fn push(&mut self, f: &Frame) {
        self.app.push(f.dt);
        if f.dt > self.worst {
            self.worst = f.dt;
            self.at = f.ms;
        }
        if f.dropped {
            self.dropped += 1;
        } else if let Some(dt) = f.display {
            self.display.push(dt);
        }
    }
    fn line(&mut self, ms: u64, base: Option<Clock>, chain: &str) -> String {
        self.app.sort_unstable_by(f32::total_cmp);
        self.display.sort_unstable_by(f32::total_cmp);
        let n = self.app.len();
        let pct = |p: usize| self.app[(p * n).div_ceil(100) - 1];
        let above = |x: f32| n - self.app.partition_point(|v| *v <= x);
        let unix = base
            .map(|c| (c.unix_ms + ms).to_string())
            .unwrap_or_default();
        let shown = if self.display.is_empty() {
            String::new()
        } else {
            fps(&self.display)
        };
        format!(
            "{ms},{unix},{chain},{n},{},{},{},{:.3},{:.3},{:.3},{},{},{},{},{shown},{},{},{}",
            fps(&self.app),
            low(&self.app, 100),
            low(&self.app, 1000),
            pct(95),
            pct(99),
            self.worst,
            self.at,
            above(1000. / 30.),
            above(50.),
            self.dropped,
            low(&self.display, 100),
            low(&self.display, 1000),
            self.display.len()
        )
    }
}
fn fps(v: &[f32]) -> String {
    format!(
        "{:.2}",
        1000. * v.len() as f64 / v.iter().map(|&x| x as f64).sum::<f64>()
    )
}
fn low(v: &[f32], denom: usize) -> String {
    if v.len() < denom {
        String::new()
    } else {
        fps(&v[v.len() - v.len().div_ceil(denom)..])
    }
}
struct Frame {
    ms: u64,
    dt: f32,
    display: Option<f32>,
    dropped: bool,
}
struct Log {
    seconds: BufWriter<File>,
    windows: BufWriter<File>,
    session: Samples,
    base: Option<Clock>,
    start: u64,
    chains: BTreeMap<u64, Vec<Frame>>,
    excluded: usize,
}
impl Log {
    fn flush(&mut self) -> io::Result<()> {
        let Some((chain, mut v)) = std::mem::take(&mut self.chains)
            .into_iter()
            .max_by_key(|(_, v)| v.len())
        else {
            return Ok(());
        };
        v.sort_unstable_by_key(|f| f.ms);
        let chain = format!("{chain:#x}");
        let mut block = Samples::default();
        for group in v.chunk_by(|a, b| a.ms / 1000 == b.ms / 1000) {
            let mut sec = Samples::default();
            for f in group {
                sec.push(f);
                block.push(f);
                self.session.push(f);
            }
            writeln!(
                self.seconds,
                "{}",
                sec.line(group[0].ms / 1000 * 1000, self.base, &chain)
            )?;
        }
        writeln!(
            self.windows,
            "{}",
            block.line(self.start, self.base, &chain)
        )?;
        self.windows.flush()?;
        self.seconds.flush()
    }
}
fn column(s: &str) -> &str {
    s.trim().trim_matches('"')
}
fn interval(s: &str) -> Result<Option<f32>> {
    if matches!(s, "" | "NA" | "N/A") {
        return Ok(None);
    }
    let n = s.parse::<f32>()?;
    if !(0.0..=86_400_000.).contains(&n) {
        return Err("Invalid frame interval".into());
    }
    Ok((n > 0.).then_some(n))
}
pub fn run(
    input: impl BufRead,
    pid: u32,
    out: &Path,
    base: Option<Clock>,
    mut include: impl FnMut(u64, f32) -> bool,
) -> Result<String> {
    let mut lines = input.lines();
    let head = lines.next().ok_or("No frame data")??;
    let cols: Vec<_> = head
        .trim_start_matches('\u{feff}')
        .split(',')
        .map(column)
        .collect();
    let pos = |name: &str| cols.iter().position(|v| v.eq_ignore_ascii_case(name));
    let req = |name: &str| pos(name).ok_or_else(|| format!("Missing {name}"));
    let id = req("ProcessID")?;
    let chain = req("SwapChainAddress")?;
    let ms = req("msBetweenPresents")?;
    let time = req(if base.is_some() {
        "QPCTime"
    } else {
        "TimeInSeconds"
    })?;
    let drop = pos("Dropped");
    let display = pos("msBetweenDisplayChange");
    let writer = |name: &str| -> io::Result<_> {
        let mut w = BufWriter::new(File::create_new(out.join(name))?);
        writeln!(w, "{HEADER}")?;
        Ok(w)
    };
    let mut log = Log {
        seconds: writer("seconds.csv")?,
        windows: writer("windows.csv")?,
        base,
        session: Samples::default(),
        chains: BTreeMap::new(),
        start: 0,
        excluded: 0,
    };
    for (i, line) in lines.enumerate() {
        if i >= 4_000_000 {
            return Err("Frame limit reached".into());
        }
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let r: Vec<_> = line.split(',').take(cols.len() + 1).map(column).collect();
        if r.len() != cols.len() {
            return Err(format!("Malformed row {}", i + 2).into());
        }
        if r[id].parse::<u32>()? != pid {
            continue;
        }
        let address = r[chain];
        let key = if let Some(h) = address
            .strip_prefix("0x")
            .or_else(|| address.strip_prefix("0X"))
        {
            u64::from_str_radix(h, 16)?
        } else {
            address.parse()?
        };
        let Some(dt) = interval(r[ms])? else {
            continue;
        };
        let at = if let Some(c) = base {
            let Some(delta) = r[time].parse::<u64>()?.checked_sub(c.ticks) else {
                continue;
            };
            if c.hz == 0 {
                return Err("Invalid clock".into());
            }
            delta as f64 * 1000. / c.hz as f64
        } else {
            r[time].parse::<f64>()? * 1000.
        };
        if !(0.0..=86_400_000.).contains(&at) {
            return Err("Invalid frame time".into());
        }
        let at = at.floor() as u64;
        if !include(at, dt) || at < log.start {
            log.excluded += 1;
            continue;
        }
        if at >= log.start + 10000 {
            log.flush()?;
            log.start = at / 10000 * 10000;
        }
        if log.chains.len() >= 128 && !log.chains.contains_key(&key) {
            return Err("Too many swap chains".into());
        }
        let dropped = drop.is_some_and(|n| r[n] == "1");
        let shown = if dropped {
            None
        } else {
            display
                .map(|n| interval(r[n]))
                .transpose()?
                .flatten()
                .filter(|&span| include(at, span))
        };
        log.chains.entry(key).or_default().push(Frame {
            ms: at,
            dt,
            display: shown,
            dropped,
        });
    }
    log.flush()?;
    let n = log.session.app.len();
    if n < 100 {
        return Err(format!("Only {n} usable frames. Need 100 for a 1% low.").into());
    }
    let row = log.session.line(0, base, "dominant");
    let values: Vec<_> = row.split(',').collect();
    let mut file = writer("session.csv")?;
    writeln!(file, "{row}")?;
    file.flush()?;
    let stamp = base
        .map(|c| format!("Started UTC ms | {}\n", c.unix_ms))
        .unwrap_or_default();
    let optional = |s: &str| {
        if s.is_empty() {
            "n/a".to_string()
        } else {
            s.to_string()
        }
    };
    Ok(format!(
        "{stamp}Frame report | {} FPS average • {} FPS 1% low • {} FPS 0.1% low\nDisplay changes | {} FPS average • {} FPS 1% low • {} FPS 0.1% low\nFrame timing | P95 {} ms • P99 {} ms • Worst {} ms at +{:.3}s\n{} application intervals, {} dropped, {} over 50 ms, {} excluded by focus or ordering. Display samples: {}.\n",
        values[4],
        values[5],
        optional(values[6]),
        optional(values[14]),
        optional(values[15]),
        optional(values[16]),
        values[7],
        values[8],
        values[9],
        log.session.at as f64 / 1000.,
        n,
        values[13],
        values[12],
        log.excluded,
        values[17]
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tails_have_minimum_sample_counts() {
        let mut s = Samples::default();
        for t in 0..1000 {
            s.push(&Frame {
                ms: t,
                dt: if t == 999 { 100. } else { 10. },
                display: Some(20.),
                dropped: t == 0,
            });
        }
        let row = s.line(
            1000,
            Some(Clock {
                ticks: 0,
                hz: 1000,
                unix_ms: 5000,
            }),
            "a",
        );
        let v: Vec<_> = row.split(',').collect();
        assert_eq!(
            (&v[0..2], v[5], v[6], v[10], v[13], v[14], v[16]),
            (
                &["1000", "6000"][..],
                "52.63",
                "10.00",
                "999",
                "1",
                "50.00",
                ""
            )
        );
        assert!(low(&[10.; 99], 100).is_empty());
    }
    #[test]
    fn qpc_windows_keep_the_original_clock_through_gaps() {
        let dir = std::env::temp_dir().join(format!("saqr-qpc-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut input = String::from(
            "ProcessID,SwapChainAddress,msBetweenPresents,QPCTime,Dropped,msBetweenDisplayChange\n",
        );
        for n in 1..=1400 {
            let tick = 5000000u64 + n * 100000;
            let dt = if n == 1250 { 100 } else { 10 };
            input.push_str(&format!("3,0x1,{dt},{tick},0,10\n"));
            if n % 2 == 0 {
                input.push_str(&format!("3,0x2,300,{tick},0,20\n"));
            }
        }
        let base = Clock {
            ticks: 5000000,
            hz: 10000000,
            unix_ms: 1760000000000,
        };
        run(input.as_bytes(), 3, &dir, Some(base), |t, _| {
            !(2000..4000).contains(&t)
        })
        .unwrap();
        let content = std::fs::read_to_string(dir.join("session.csv")).unwrap();
        let v: Vec<_> = content.lines().nth(1).unwrap().split(',').collect();
        assert_eq!(
            [v[3], v[5], v[6], v[10]],
            ["1200", "57.14", "18.18", "12500"]
        );
        let w = std::fs::read_to_string(dir.join("windows.csv")).unwrap();
        assert!(
            w.lines()
                .nth(2)
                .unwrap()
                .starts_with("10000,1760000010000,0x1,401,")
        );
        for name in ["session.csv", "seconds.csv", "windows.csv"] {
            std::fs::remove_file(dir.join(name)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn rejects_invalid() {
        for n in ["NaN", "-1", "inf"] {
            assert!(interval(n).is_err());
        }
    }
}
