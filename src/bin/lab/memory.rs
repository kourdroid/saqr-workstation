//! On-demand diagnostics. Aggregate by image name, never store the command line.
use super::{Memory, Result};
use saqr::counters::Counters;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const MIB: f64 = 1048576.;
use saqr::workloads::{Snapshot, snapshot};
fn fmt(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.2}")).unwrap_or_default()
}
fn ranking(before: &Snapshot, after: &Snapshot) -> String {
    let mut list: Vec<_> = after.groups.iter().collect();
    list.sort_by_key(|(_, g)| std::cmp::Reverse(g.resident));
    let mut s = format!(
        "Read {} processes, {} inaccessible or exited at end.\nPrivate RAM MiB | Private commit MiB | Commit change MiB | Count | Executable\n",
        list.iter().map(|(_, g)| g.count).sum::<usize>(),
        after.skipped
    );
    for (name, g) in list {
        let delta = before
            .groups
            .get(name)
            .map(|a| format!("{:+.1}", (g.commit as f64 - a.commit as f64) / MIB))
            .unwrap_or_else(|| "new".into());
        s.push_str(&format!(
            "{:>15.1} | {:>18.1} | {delta:>17} | {:>5} | {name}\n",
            g.resident as f64 / MIB,
            g.commit as f64 / MIB,
            g.count
        ));
    }
    s.push_str("\nNode, Python and Bun by probable host (subset of totals above, never add twice)\nPrivate RAM MiB | Private commit MiB | Count | Inferred host\n");
    for (label, g) in &after.owners {
        s.push_str(&format!(
            "{:>15.1} | {:>18.1} | {:>5} | {label}\n",
            g.resident as f64 / MIB,
            g.commit as f64 / MIB,
            g.count
        ));
    }
    s
}
pub fn run(root: &Path, secs: u64) -> Result<()> {
    if !(2..=300).contains(&secs) {
        return Err("use 2 to 300 seconds".into());
    }
    let dir = root.join("captures").join(format!(
        "memory-{}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
        std::process::id()
    ));
    fs::create_dir_all(dir.parent().unwrap())?;
    fs::create_dir(&dir)?;
    println!("{}", dir.display());
    let mut csv = File::create_new(dir.join("memory.csv"))?;
    writeln!(
        csv,
        "elapsed_ms,available_mib,commit_mib,limit_mib,pages_in_s,pages_out_s,wsl_private_mib,compressed_process_private_mib"
    )?;
    let pdh = Counters::open();
    let before = snapshot()?;
    let start = Instant::now();
    let mut low = usize::MAX;
    let mut peak = 0.0_f64;
    let mut peak_pct = 0.0_f64;
    let mut valid = 0;
    let mut pressure = 0;
    let mut peak_reads = 0.0_f64;
    let mut read_count = 0;
    let mut peaks = [None::<f64>; 2];
    for tick in 0..=secs {
        sleep(Duration::from_secs(tick).saturating_sub(start.elapsed()));
        let elapsed = start.elapsed().as_millis();
        let mem = Memory::read()
            .map(|m| {
                low = low.min(m.available_mib);
                peak = peak.max(m.commit_mib as f64);
                peak_pct = peak_pct.max(m.percent());
                valid += 1;
                pressure += usize::from(m.available_mib < 5120 || m.percent() >= 85.);
                format!("{},{},{}", m.available_mib, m.commit_mib, m.limit_mib)
            })
            .unwrap_or_else(|| ",,".into());
        let [input, output, wsl, compression] =
            pdh.as_ref().map(Counters::collect).unwrap_or([None; 4]);
        for (slot, val) in peaks.iter_mut().zip([wsl, compression]) {
            if let Some(value) = val {
                *slot = Some(slot.unwrap_or(0.).max(value / MIB));
            }
        }
        if let Some(v) = input {
            read_count += 1;
            peak_reads = peak_reads.max(v);
        }
        writeln!(
            csv,
            "{elapsed},{mem},{},{},{},{}",
            fmt(input),
            fmt(output),
            fmt(wsl.map(|v| v / MIB)),
            fmt(compression.map(|v| v / MIB))
        )?;
    }
    let after = snapshot()?;
    let mut summary = File::create_new(dir.join("summary.txt"))?;
    if valid > 0 {
        writeln!(
            summary,
            "Minimum available {low} MiB | Peak commit {peak:.0} MiB ({peak_pct:.1}%) | {pressure}/{valid} samples under pressure"
        )?;
    } else {
        writeln!(summary, "System memory unavailable")?;
    }
    for (label, peak) in ["WSL", "Memory Compression"].into_iter().zip(peaks) {
        if let Some(v) = peak {
            writeln!(
                summary,
                "{label} peak private working set {v:.1} MiB (separate Windows counter)"
            )?;
        } else {
            writeln!(summary, "{label} unavailable")?;
        }
    }
    if read_count > 0 {
        writeln!(
            summary,
            "Peak pages read from disk per second {peak_reads:.1}. Includes file-backed reads."
        )?;
    }
    writeln!(
        summary,
        "Private metrics exclude shared pages. Changes include process starts and exits. A rise alone does not establish a leak.\n{}",
        ranking(&before, &after)
    )?;
    Ok(())
}
#[test]
fn separate_commit_from_ram() {
    let mut s = Snapshot::default();
    let g = s.groups.entry("node.exe".into()).or_default();
    g.add(1048576, 2097152);
    g.add(1048576, 4194304);
    assert_eq!(g.count, 2);
    assert_eq!(g.resident, 2097152);
    let r = ranking(&s, &s);
    assert!(r.contains("6.0 |") && r.contains("+0.0"));
    assert!(fmt(None).is_empty());
    assert_eq!(fmt(Some(0.)), "0.00");
}
