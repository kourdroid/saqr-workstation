//! Join each slow frame to the closest focused system sample. Coincidence is not causation.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
fn stamp(t: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        t / 3600000 % 24,
        t / 60000 % 60,
        t / 1000 % 60,
        t % 1000
    )
}
fn number(row: &[&str], i: usize) -> Option<f64> {
    row.get(i)?.parse::<f64>().ok().filter(|x| x.is_finite())
}
fn describe(row: &[&str]) -> String {
    let mut s = Vec::new();
    for (i, label) in [(5, "CPU"), (9, "GPU"), (6, "game CPU")] {
        if let Some(n) = number(row, i) {
            s.push(format!("{label} {n:.0}%"));
        }
    }
    if let Some(m) = number(row, 7) {
        s.push(format!("{:.2} GiB free", m / 1024.));
    }
    if let Some(n) = number(row, 15) {
        s.push(format!("{n:.0} pages read/s"));
    }
    if let (Some(r), Some(w)) = (number(row, 17), number(row, 18)) {
        s.push(format!("Disk {:.1} MiB/s read, {:.1} MiB/s written", r, w));
    }
    if let Some(ms) = latency(row) {
        s.push(format!("Longest average disk response {ms:.1} ms"));
    }
    if let Some(n) = number(row, 4) {
        s.push(
            if n > 0. {
                "I lowered background priority"
            } else {
                "No active priority changes"
            }
            .into(),
        );
    }
    s.join(" • ")
}
fn latency(row: &[&str]) -> Option<f64> {
    [19, 20]
        .into_iter()
        .filter_map(|idx| number(row, idx))
        .reduce(f64::max)
}
#[derive(Default)]
struct Overlap {
    slow: usize,
    paired: usize,
    ram: usize,
    low: usize,
    disk: usize,
    wait: usize,
    paging: usize,
    pages: usize,
}
impl Overlap {
    fn observe(&mut self, dt: f64, near: Option<&[&str]>) {
        if dt <= 50. {
            return;
        }
        self.slow += 1;
        let Some(row) = near else { return };
        self.paired += 1;
        if let Some(v) = number(row, 7) {
            self.ram += 1;
            self.low += usize::from(v < 5120.)
        }
        if let Some(v) = latency(row) {
            self.disk += 1;
            self.wait += usize::from(v >= 20.)
        }
        if let Some(v) = number(row, 15) {
            self.paging += 1;
            self.pages += usize::from(v > 0.)
        }
    }
    fn describe(&self) -> String {
        if self.slow == 0 {
            return "No recorded frame exceeded 50 ms.".into();
        }
        if self.paired == 0 {
            return "Frames exceeded 50 ms, but I had no nearby readings in focus.".into();
        }
        let mut info = vec![format!(
            "{} ten-second windows had a frame over 50 ms. I matched {} to system readings.",
            self.slow, self.paired
        )];
        for (n, total, label) in [
            (self.low, self.ram, "under 5 GiB available"),
            (self.pages, self.paging, "memory pages read"),
            (
                self.wait,
                self.disk,
                "disk reads or writes averaging 20 ms or more",
            ),
        ] {
            if total > 0 {
                info.push(format!("{n}/{total} with {label}"))
            }
        }
        info.join("  •  ")
    }
}
fn closest<'a>(samples: &'a [(u64, Vec<&'a str>)], at: u64) -> Option<&'a [&'a str]> {
    let i = samples.partition_point(|(t, _)| *t < at);
    let (t, v) = samples[i.saturating_sub(1)..(i + 1).min(samples.len())]
        .iter()
        .min_by_key(|(t, _)| t.abs_diff(at))?;
    (t.abs_diff(at) <= 1100 && v.get(2) == Some(&"true")).then_some(v.as_slice())
}
pub fn summarize(folder: &Path, base: u64, report: &mut impl Write) -> io::Result<()> {
    let text = fs::read_to_string(folder.join("sensors.csv"))?;
    let samples: Vec<_> = text
        .lines()
        .skip(1)
        .filter_map(|s| {
            Some((
                s.split(',').next()?.parse::<u64>().ok()?,
                s.split(',').collect::<Vec<_>>(),
            ))
        })
        .collect();
    if let Some((m, t)) = samples
        .iter()
        .filter(|(_, s)| s.get(2) == Some(&"true"))
        .filter_map(|(t, s)| Some((s.get(7)?.parse::<u64>().ok()?, *t)))
        .min()
    {
        writeln!(
            report,
            "Memory minimum | {} • {m} MiB available",
            stamp(base + t)
        )?;
    }
    let path = folder.join("windows.csv");
    if !path.exists() {
        return Ok(());
    }
    let text = fs::read_to_string(path)?;
    let mut events: Vec<_> = text
        .lines()
        .skip(1)
        .filter_map(|s| {
            let row: Vec<_> = s.split(',').collect();
            Some((number(&row, 9)?, row.get(10)?.parse::<u64>().ok()?, row))
        })
        .collect();
    events.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut file = File::create_new(folder.join("moments.csv"))?;
    writeln!(
        file,
        "utc,unix_ms,elapsed_ms,frame_ms,window_fps,window_low_1,nearest_sensor_ms,cpu_pct,game_cpu_pct,available_mib,commit_pct,gpu_pct,gpu_c,vram_mib,pages_in_sec,mode,lowered,pages_out_sec,disk_read_mib_s,disk_write_mib_s,disk_read_ms,disk_write_ms"
    )?;
    let mut context_summary = Overlap::default();
    for (rank, (dt, at, row)) in events.iter().enumerate() {
        let utc = stamp(base + at);
        let nearby = closest(&samples, *at);
        context_summary.observe(*dt, nearby);
        let sensors = [0, 5, 6, 7, 8, 9, 10, 11, 15, 3, 4, 16, 17, 18, 19, 20]
            .map(|i| nearby.and_then(|v| v.get(i)).copied().unwrap_or_default())
            .join(",");
        writeln!(
            file,
            "{utc},{},{at},{dt:.3},{},{},{sensors}",
            base + at,
            row[4],
            row[5]
        )?;
        if rank < 3 {
            let context = nearby
                .map(describe)
                .unwrap_or_else(|| "No nearby focused reading".into());
            writeln!(report, "Moment | {utc} • {dt:.1} ms | {context}")?;
        }
    }
    if !events.is_empty() {
        writeln!(report, "Slow windows | {}", context_summary.describe())?;
    }
    Ok(())
}
#[test]
fn unmatched_samples_do_not_imply_no_pressure() {
    let mut summary = Overlap::default();
    summary.observe(50., None);
    summary.observe(51., None);
    summary.observe(99., Some(&["", "", "true", "", "", "", "", "2000"]));
    assert_eq!(
        (
            summary.slow,
            summary.paired,
            summary.ram,
            summary.low,
            summary.disk
        ),
        (2, 1, 1, 1, 0)
    );
    assert!(!summary.describe().contains("disk reads"));
}
#[test]
fn no_cross_focus_or_stale_context() {
    let v = vec![
        (0, vec!["", "", "true"]),
        (1000, vec!["", "", "false"]),
        (2000, vec!["", "", "true"]),
    ];
    assert!(closest(&v, 300).is_some());
    assert!(closest(&v, 950).is_none());
    assert!(closest(&v, 3300).is_none());
    assert!(closest(&[], 200).is_none());
    assert_eq!(stamp(86401234), "00:00:01.234 UTC");
}
#[test]
fn aligns_the_worst_interval_to_the_nearest_sample() {
    let dir = std::env::temp_dir().join(format!("saqr-moments-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("sensors.csv"),"head\n0,0,true,observing,0,10,5,5400\n1010,1010,true,regulating,6,97,33,800,70,99,76,3100,19,false,false,800,90,1500,300,22,1\n").unwrap();
    fs::write(
        dir.join("windows.csv"),
        "head\n0,0,0,250,55,20,,10,20,151,940\n",
    )
    .unwrap();
    let mut result = Vec::new();
    summarize(&dir, 0, &mut result).unwrap();
    let s = String::from_utf8(result).unwrap();
    assert!(
        s.contains("00:00:00.940 UTC")
            && s.contains("CPU 97%")
            && s.contains("0.78 GiB")
            && s.contains("800 pages")
            && s.contains("1/1 with disk reads")
            && s.contains("1/1 with under 5 GiB")
            && s.contains("1/1 with memory pages")
    );
    for name in ["sensors.csv", "windows.csv", "moments.csv"] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
