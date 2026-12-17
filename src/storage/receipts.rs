//! Bounded cleanup receipts. One line per clean run, newest last.
use std::{fs, io, path::Path};
const MAX: usize = 64;
const REFILL_AFTER: u64 = 20 * 3600;
const HEADER: &str = "at,trigger,outcome,files,bytes,skipped,removed_0,removed_1,removed_2,removed_3,free_before,free_after,size_0,size_1,size_2,size_3,refill_at,refill";
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Receipt {
    pub at: u64,
    pub automatic: bool,
    pub complete: bool,
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub removed: [u64; 4],
    pub before: u64,
    pub after: u64,
    pub sizes: [u64; 4],
    pub refill_at: u64,
    pub refill: u64,
}
pub fn read(dir: &Path) -> io::Result<Vec<Receipt>> {
    let text = match fs::read_to_string(dir.join("storage-receipts.csv")) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    parse(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "storage receipts"))
}
fn parse(text: &str) -> Option<Vec<Receipt>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut list = Vec::new();
    for line in lines {
        let mut f = line.split(',');
        let at = f.next()?.parse().ok()?;
        let automatic = match f.next()? {
            "auto" => true,
            "manual" => false,
            _ => return None,
        };
        let complete = match f.next()? {
            "complete" => true,
            "interrupted" => false,
            _ => return None,
        };
        let files = f.next()?.parse().ok()?;
        let bytes = f.next()?.parse().ok()?;
        let skipped = f.next()?.parse().ok()?;
        let removed = [
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
        ];
        let before = f.next()?.parse().ok()?;
        let after = f.next()?.parse().ok()?;
        let sizes = [
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
            f.next()?.parse().ok()?,
        ];
        let refill_at = f.next()?.parse().ok()?;
        let refill = f.next()?.parse().ok()?;
        if f.next().is_some() {
            return None;
        }
        list.push(Receipt {
            at,
            automatic,
            complete,
            files,
            bytes,
            skipped,
            removed,
            before,
            after,
            sizes,
            refill_at,
            refill,
        });
    }
    Some(list)
}
fn format(list: &[Receipt]) -> String {
    use std::fmt::Write;
    let mut s = String::from(HEADER);
    s.push('\n');
    for r in list {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.at,
            if r.automatic { "auto" } else { "manual" },
            if r.complete {
                "complete"
            } else {
                "interrupted"
            },
            r.files,
            r.bytes,
            r.skipped,
            r.removed[0],
            r.removed[1],
            r.removed[2],
            r.removed[3],
            r.before,
            r.after,
            r.sizes[0],
            r.sizes[1],
            r.sizes[2],
            r.sizes[3],
            r.refill_at,
            r.refill
        );
    }
    s
}
pub(super) fn record(
    dir: &Path,
    receipt: Option<&Receipt>,
    now: u64,
    all_measured: bool,
    sizes_now: [u64; 4],
) -> io::Result<()> {
    let mut list = read(dir)?;
    let mut changed = false;
    if all_measured
        && let Some(old) = list.iter_mut().rev().find(|r| r.refill_at == 0)
        && now.saturating_sub(old.at) >= REFILL_AFTER
    {
        old.refill_at = now;
        old.refill = (0..4)
            .map(|i| sizes_now[i].saturating_sub(old.sizes[i]))
            .sum();
        changed = true;
    }
    if let Some(r) = receipt {
        list.push(r.clone());
        let excess = list.len().saturating_sub(MAX);
        list.drain(..excess);
        changed = true;
    }
    if changed {
        crate::files::replace(
            &dir.join("storage-receipts.csv"),
            format(&list).as_bytes(),
            true,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("saqr-receipts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir(&p).unwrap();
        p
    }
    fn sample(at: u64) -> Receipt {
        Receipt {
            at,
            automatic: true,
            complete: false,
            files: 3,
            bytes: 100,
            skipped: 1,
            removed: [10, 20, 30, 40],
            before: 1000,
            after: 900,
            sizes: [1, 2, 3, 4],
            refill_at: 0,
            refill: 0,
        }
    }
    #[test]
    fn round_trip_and_missing_file() {
        let p = dir("round");
        assert_eq!(read(&p).unwrap(), Vec::new());
        let r = sample(500);
        record(&p, Some(&r), 500, false, [7, 8, 9, 10]).unwrap();
        assert_eq!(read(&p).unwrap(), vec![r.clone()]);
        let raw = fs::read_to_string(p.join("storage-receipts.csv")).unwrap();
        assert!(raw.starts_with(HEADER));
        let mut manual = r.clone();
        manual.at = 501;
        manual.automatic = false;
        manual.complete = true;
        record(&p, Some(&manual), 501, false, [7, 8, 9, 10]).unwrap();
        assert_eq!(read(&p).unwrap(), vec![r, manual]);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn cap_keeps_newest_64() {
        let p = dir("cap");
        for at in 1..=70 {
            record(&p, Some(&sample(at)), at, false, [0; 4]).unwrap();
        }
        let list = read(&p).unwrap();
        assert_eq!(list.len(), 64);
        assert_eq!(list.first().unwrap().at, 7);
        assert_eq!(list.last().unwrap().at, 70);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn corrupt_file_is_preserved_byte_for_byte() {
        for (name, junk) in [
            ("header", b"not,a,receipt\n".as_slice()),
            ("bytes", b"\xff\x00broken".as_slice()),
            ("row", b"at,trigger,outcome,files,bytes,skipped,removed_0,removed_1,removed_2,removed_3,free_before,free_after,size_0,size_1,size_2,size_3,refill_at,refill\nbad,row\n".as_slice()),
        ] {
            let p = dir(name);
            let file = p.join("storage-receipts.csv");
            fs::write(&file, junk).unwrap();
            assert!(read(&p).is_err());
            assert!(record(&p, Some(&sample(10)), 10, true, [0; 4]).is_err());
            assert_eq!(fs::read(&file).unwrap(), junk);
            fs::remove_dir_all(p).unwrap();
        }
    }
    #[test]
    fn refill_after_20_hours_only_once() {
        let p = dir("refill");
        let r = sample(1000);
        record(&p, Some(&r), 1000, false, [0; 4]).unwrap();
        let early = 1000 + REFILL_AFTER - 1;
        record(&p, None, early, true, [11, 22, 33, 44]).unwrap();
        assert_eq!(read(&p).unwrap()[0].refill_at, 0);
        record(&p, None, early, false, [11, 22, 33, 44]).unwrap();
        assert_eq!(read(&p).unwrap()[0].refill_at, 0);
        let due = 1000 + REFILL_AFTER;
        record(&p, None, due, true, [11, 22, 33, 44]).unwrap();
        let list = read(&p).unwrap();
        assert_eq!(list[0].refill_at, due);
        assert_eq!(list[0].refill, (11 - 1) + (22 - 2) + (33 - 3) + (44 - 4));
        record(&p, None, due + 100, true, [100; 4]).unwrap();
        assert_eq!(read(&p).unwrap()[0].refill, list[0].refill);
        // Newer unfilled records block filling older ones.
        let p2 = dir("newest");
        record(&p2, Some(&sample(1000)), 1000, false, [0; 4]).unwrap();
        record(&p2, Some(&sample(2000)), 2000, false, [0; 4]).unwrap();
        record(&p2, None, 1000 + REFILL_AFTER, true, [11; 4]).unwrap();
        let list = read(&p2).unwrap();
        assert!(list.iter().all(|r| r.refill_at == 0));
        // Saturating subtraction when the cache shrank.
        let p3 = dir("shrink");
        record(&p3, Some(&sample(1000)), 1000, false, [0; 4]).unwrap();
        record(&p3, None, 1000 + REFILL_AFTER, true, [0; 4]).unwrap();
        let list = read(&p3).unwrap();
        assert_eq!(
            (list[0].refill_at, list[0].refill),
            (1000 + REFILL_AFTER, 0)
        );
        fs::remove_dir_all(p).unwrap();
        fs::remove_dir_all(p2).unwrap();
        fs::remove_dir_all(p3).unwrap();
    }
}
