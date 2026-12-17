//! PresentMon v1 CSV, one process at a time. Only application present intervals.
use std::{collections::BTreeMap, io::BufRead};

#[derive(Debug)]
pub struct Report {
    pid: u32,
    chain: u64,
    others: usize,
    missing: usize,
    n: usize,
    avg: f64,
    low: f64,
    p95: f64,
    p99: f64,
    long: usize,
}
impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Application presents | PID {} | chain {:#x} | {} other chains excluded | {} unusable intervals on selected chain\n{} intervals | {:.2} average FPS | {:.2} slowest 1% FPS | p95 {:.3} ms | p99 {:.3} ms | {} above 33.33 ms",
            self.pid,
            self.chain,
            self.others,
            self.missing,
            self.n,
            self.avg,
            self.low,
            self.p95,
            self.p99,
            self.long
        )
    }
}
fn field(s: &str) -> &str {
    s.trim().trim_matches('"')
}
pub fn read(input: impl BufRead, target: u32) -> Result<Report, String> {
    let mut lines = input.lines();
    let head = lines
        .next()
        .ok_or("empty trace")?
        .map_err(|e| e.to_string())?;
    let names: Vec<_> = head
        .trim_start_matches('\u{feff}')
        .split(',')
        .map(field)
        .collect();
    if names.len() > 256 {
        return Err("unexpected number of columns".into());
    }
    let pos = |key: &str| {
        names
            .iter()
            .position(|&v| v.eq_ignore_ascii_case(key))
            .ok_or_else(|| format!("missing {key}, use PresentMon --v1_metrics"))
    };
    let (pid, chain, ms) = (
        pos("ProcessID")?,
        pos("SwapChainAddress")?,
        pos("MsBetweenPresents")?,
    );
    let mut streams = BTreeMap::<u64, (Vec<f64>, usize)>::new();

    for (i, item) in lines.enumerate() {
        if i >= 2_000_000 {
            return Err("trace exceeds two million rows".into());
        }
        let line = item.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let columns: Vec<_> = line.split(',').take(names.len() + 1).map(field).collect();
        let bad = || format!("malformed or unsupported CSV at line {}", i + 2);
        if columns.len() != names.len() {
            return Err(bad());
        }
        if columns[pid].parse::<u32>().map_err(|_| bad())? != target {
            continue;
        }
        let addr = columns[chain];
        let id = match addr.strip_prefix("0x").or_else(|| addr.strip_prefix("0X")) {
            Some(h) => u64::from_str_radix(h, 16),
            None => addr.parse::<u64>(),
        }
        .map_err(|_| bad())?;
        if streams.len() >= 1024 && !streams.contains_key(&id) {
            return Err("too many swap chains".into());
        }
        let (frames, missing) = streams.entry(id).or_default();
        let value = columns[ms];
        if matches!(value, "NA" | "N/A" | "") {
            *missing += 1;
            continue;
        }
        let dt = value.parse::<f64>().map_err(|_| bad())?;
        if !dt.is_finite() || !(0.0..=86_400_000.).contains(&dt) {
            return Err(bad());
        }
        if dt == 0. {
            *missing += 1;
        } else {
            frames.push(dt);
        }
    }
    let count = streams.len();
    let (chain, (mut frames, missing)) = streams
        .into_iter()
        .max_by_key(|(_, s)| s.0.len())
        .ok_or("target PID absent")?;
    let n = frames.len();
    if n < 100 {
        return Err(format!(
            "only {n} valid intervals on main swap chain, need at least 100"
        ));
    }
    frames.sort_unstable_by(f64::total_cmp);
    let fps = |v: &[f64]| 1000. * v.len() as f64 / v.iter().sum::<f64>();
    let pct = |p: usize| frames[(p * n).div_ceil(100) - 1];
    Ok(Report {
        pid: target,
        chain,
        others: count - 1,
        missing,
        n,
        avg: fps(&frames),
        low: fps(&frames[n - n.div_ceil(100)..]),
        p95: pct(95),
        p99: pct(99),
        long: frames.iter().filter(|&&v| v > 1000. / 30.).count(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    const H: &str = "\u{feff}ProcessID,MsBetweenPresents,SwapChainAddress\r\n";
    #[test]
    fn separates_pids_and_chains_and_excludes_missing() {
        let s = format!(
            "{H}{}{}{}4,NA,0xa\n4,0,0xa\n4,100,0xa\n",
            "4,10,0xa\n".repeat(99),
            "4,50,20\n".repeat(90),
            "5,120,0xa\n".repeat(200)
        );
        let r = read(s.as_bytes(), 4).unwrap();
        assert_eq!((r.n, r.long, r.others, r.missing), (100, 1, 1, 2));
        assert_eq!((r.low, r.p95, r.p99), (10., 10., 10.));
        assert!((r.avg - 100000. / 1090.).abs() < 0.001);
    }
    #[test]
    fn rejects_malformed_or_short() {
        for v in ["", "3,12,0xa", "4,NaN,2", "4,-9,2", "4,20,2,3", "4,4,2"] {
            assert!(read(format!("{H}{v}").as_bytes(), 4).is_err());
        }
        assert!(read("ProcessID,FrameTime\n".as_bytes(), 4).is_err());
    }
    #[test]
    fn rounds_tail_up() {
        let s = format!("{H}{}4,40,3\n4,60,3\n", "4,10,3\n".repeat(99));
        let r = read(s.as_bytes(), 4).unwrap();
        assert_eq!((r.p95, r.p99, r.low), (10., 40., 20.));
    }
}
