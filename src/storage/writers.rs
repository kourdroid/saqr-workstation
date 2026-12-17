//! Windows process I/O also includes pipes and network traffic.
use super::*;
use crate::{
    counters::Counters,
    workloads::{Writes, writes},
};
use std::collections::BTreeMap;
fn compare(old: &Writes, new: &Writes) -> (Vec<(String, u64)>, usize) {
    let mut sums = BTreeMap::new();
    let mut pairs = 0;
    for (id, (name, n)) in new {
        let Some((old_name, prev)) = old.get(id) else {
            continue;
        };
        if old_name != name {
            continue;
        }
        let Some(delta) = n.checked_sub(*prev) else {
            continue;
        };
        pairs += 1;
        if delta > 0 {
            *sums.entry(name.clone()).or_insert(0u64) += delta;
        }
    }
    let mut top: Vec<_> = sums.into_iter().collect();
    top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    top.truncate(5);
    (top, pairs)
}
pub(super) fn run(stop: &AtomicBool) -> std::io::Result<String> {
    let counters = Counters::disk();
    let _ = counters.as_ref().map(Counters::collect);
    let start = Instant::now();
    let free = [disk(b'C'), disk(b'D')];
    let (first, _) = writes()?;
    while start.elapsed() < Duration::from_secs(5) {
        if stop.load(Ordering::Acquire) {
            return Ok(String::new());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let (last, skipped) = writes()?;
    let elapsed = start.elapsed().as_secs_f64();
    let (top, pairs) = compare(&first, &last);
    let mut out = format!(
        "Over {elapsed:.1}s I compared {pairs} processes. {skipped} were inaccessible at the end."
    );
    if let Some([_, Some(rate), _, _]) = counters.as_ref().map(Counters::collect) {
        let _ = write!(out, "  •  Disk writes {:.1} MiB/s", rate / 1048576.);
    }
    for (i, d) in free.iter().enumerate() {
        let end = disk(b'C' + i as u8);
        if d.total > 0 && d.total == end.total && d.free.saturating_sub(end.free) >= 1 << 20 {
            let _ = write!(
                out,
                "  •  {}: lost {:.1} MiB",
                ["C", "D"][i],
                (d.free - end.free) as f64 / 1048576.
            );
        }
    }
    for (name, n) in top {
        let label: String = name.chars().filter(|c| !c.is_control()).take(48).collect();
        let _ = write!(out, "\nw\t{label}\t{n}");
    }
    Ok(out)
}
#[test]
fn reused_pid_disappearing_and_new_processes_do_not_count() {
    let old = Writes::from([
        ((1, 1), ("a".into(), 50)),
        ((2, 1), ("b".into(), 4)),
        ((3, 1), ("a".into(), 8)),
        ((4, 1), ("c".into(), 12)),
    ]);
    let new = Writes::from([
        ((1, 1), ("a".into(), 60)),
        ((2, 2), ("b".into(), 600)),
        ((3, 1), ("a".into(), 88)),
        ((5, 1), ("d".into(), 900)),
    ]);
    assert_eq!(compare(&old, &new), (vec![("a".into(), 90)], 2));
}
#[test]
#[ignore = "live write sample"]
fn profile_writers() {
    let now = Instant::now();
    for _ in 0..10 {
        std::hint::black_box(writes().unwrap());
    }
    println!("10 samples {:?}", now.elapsed());
    let report = run(&AtomicBool::new(false)).unwrap();
    println!("{report}");
    assert!(report.contains("Disk writes"));
}
