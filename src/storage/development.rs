//! On-demand, read-only review. Never pass a discovered path to cleanup.
use super::*;
use std::{
    collections::HashMap,
    io::Read,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
};
use windows_sys::Win32::Storage::FileSystem::*;
const CATEGORIES: [&str; 6] = [
    "C: Temporary builds",
    "C: Dependencies",
    "C: Python builds and environments",
    "D: npm tools",
    "D: npm downloads",
    "D: SAQR debug builds",
];
const MIB: u64 = 1 << 20;
const MASK: u32 = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_SYSTEM;
fn direct(path: &Path) -> bool {
    path.ancestors().all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| {
            m.is_dir()
                && m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE)
                    == 0
        })
    })
}
fn checked_file(p: &Path, n: u64) -> Option<fs::File> {
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let m = f.metadata().ok()?;
    if m.len() != n || !m.is_file() || m.file_attributes() & MASK != 0 {
        return None;
    }
    let mut path = [0u16; 1024];
    let h = f.as_raw_handle();
    unsafe {
        let len = GetFinalPathNameByHandleW(
            h,
            path.as_mut_ptr(),
            path.len() as u32,
            FILE_NAME_NORMALIZED,
        ) as usize;
        if len == 0
            || len >= path.len()
            || !r"\\?\"
                .encode_utf16()
                .chain(p.as_os_str().encode_wide())
                .eq(path[..len].iter().copied())
            || GetFileInformationByHandle(h, &mut info) == 0
            || info.nNumberOfLinks != 1
        {
            return None;
        }
    }
    Some(f)
}
#[derive(Default)]
struct Folder {
    check_copies: bool,
    bytes: u64,
    recent: bool,
    partial: bool,
}
struct Audit<'a> {
    stop: &'a AtomicBool,
    end: Instant,
    left: usize,
    read: u64,
    cutoff: SystemTime,
    partial: bool,
    first: HashMap<(String, u64), PathBuf>,
    copies: u64,
    bytes: u64,
    count: [usize; CATEGORIES.len()],
    old: [usize; CATEGORIES.len()],
    old_bytes: [u64; CATEGORIES.len()],
    sizes: [u64; CATEGORIES.len()],
}
impl<'a> Audit<'a> {
    fn new(stop: &'a AtomicBool) -> Self {
        Self {
            stop,
            end: Instant::now() + Duration::from_secs(15),
            left: 300_000,
            read: 128 * MIB,
            cutoff: SystemTime::now() - Duration::from_secs(14 * 86400),
            partial: false,
            first: HashMap::new(),
            copies: 0,
            bytes: 0,
            count: [0; CATEGORIES.len()],
            old: [0; CATEGORIES.len()],
            old_bytes: [0; CATEGORIES.len()],
            sizes: [0; CATEGORIES.len()],
        }
    }
    fn stopped(&self) -> bool {
        self.left == 0 || Instant::now() >= self.end || self.stop.load(Ordering::Acquire)
    }
    fn step(&mut self) -> bool {
        if self.stopped() {
            self.partial = true;
            return false;
        }
        self.left -= 1;
        if self.left.is_multiple_of(2048) {
            thread::sleep(Duration::from_millis(2))
        }
        true
    }
    fn compare(&mut self, p: &Path, n: u64) {
        if !(MIB..=32 * MIB).contains(&n) {
            return;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            return;
        };
        if !matches!(
            p.extension().and_then(|x| x.to_str()),
            Some(
                "exe"
                    | "dll"
                    | "js"
                    | "node"
                    | "pyd"
                    | "wasm"
                    | "rlib"
                    | "lib"
                    | "o"
                    | "map"
                    | "whl"
            )
        ) {
            return;
        }
        let key = (name.to_lowercase(), n);
        let Some(original) = self.first.get(&key) else {
            if self.first.len() < 2048 {
                self.first.insert(key, p.into());
            } else {
                self.partial = true
            }
            return;
        };
        if self.read < 2 * n {
            self.partial = true;
            return;
        }
        let (Some(mut a), Some(mut b)) = (checked_file(original, n), checked_file(p, n)) else {
            return;
        };
        let (mut x, mut y) = ([0u8; 32768], [0u8; 32768]);
        let mut left = n;
        while left != 0 {
            if self.stopped() {
                self.partial = true;
                return;
            }
            let k = left.min(32768) as usize;
            self.read -= 2 * k as u64;
            if a.read_exact(&mut x[..k]).is_err()
                || b.read_exact(&mut y[..k]).is_err()
                || x[..k] != y[..k]
            {
                return;
            }
            left -= k as u64;
        }
        self.copies += 1;
        self.bytes += n;
    }
    fn walk(&mut self, dir: &Path, depth: u8, f: &mut Folder) {
        let Ok(entries) = fs::read_dir(dir) else {
            f.partial = true;
            return;
        };
        for e in entries {
            if !self.step() {
                f.partial = true;
                return;
            }
            let Ok(e) = e else {
                f.partial = true;
                continue;
            };
            let Ok(m) = e.metadata() else {
                f.partial = true;
                continue;
            };
            if m.file_attributes() & MASK != 0 {
                f.partial = true;
                continue;
            }
            if !f.recent {
                f.recent = recent(&m, self.cutoff);
            }
            if m.is_dir() {
                if depth > 0 {
                    self.walk(&e.path(), depth - 1, f)
                } else {
                    f.partial = true
                }
            } else if m.is_file() {
                f.bytes = f.bytes.saturating_add(m.len());
                if m.len() >= MIB && f.check_copies {
                    self.compare(&e.path(), m.len())
                }
            }
        }
    }
    fn group(&mut self, p: &Path, kind: usize) {
        if self.stopped() {
            self.partial = true;
            return;
        }
        let Ok(meta) = fs::symlink_metadata(p) else {
            return;
        };
        if !meta.is_dir() || meta.file_attributes() & MASK != 0 {
            return;
        }
        self.measured_group(p, kind, &meta);
    }
    fn measured_group(&mut self, p: &Path, kind: usize, meta: &fs::Metadata) {
        let mut f = Folder {
            // Extra D: groups are an inventory only. Never open their file contents.
            check_copies: kind < 3,
            recent: recent(meta, self.cutoff),
            ..Default::default()
        };
        self.walk(p, 18, &mut f);
        self.count[kind] += 1;
        self.sizes[kind] += f.bytes;
        self.partial |= f.partial;
        if !f.partial && !f.recent && f.bytes > 0 {
            self.old[kind] += 1;
            self.old_bytes[kind] += f.bytes;
        }
    }
    fn roots(&mut self, local: &Path, npm: &Path, debug: &Path) {
        // Share one 15 s / 300k budget. Reserve time and entries for later roots
        // so that one unusually large directory cannot monopolize both drives.
        let deadline = self.end;
        let mut remaining = self.left;
        for (root, typ, reserve_seconds, reserve_entries) in [
            (debug.to_owned(), 5, 13, 250_000),
            (npm.join("_cacache"), 4, 12, 225_000),
            (npm.join("_npx"), 3, 10, 160_000),
            (local.join("npm-cache/_npx"), 1, 9, 130_000),
            (local.join("Temp"), 0, 4, 65_000),
            (local.join("uv/cache/builds-v0"), 2, 0, 0),
        ] {
            self.end = deadline - Duration::from_secs(reserve_seconds);
            self.left = remaining.saturating_sub(reserve_entries);
            remaining -= self.left;
            if self.stop.load(Ordering::Acquire) {
                self.partial = true;
                return;
            }
            if self.stopped() {
                self.partial = true;
                continue;
            }
            self.root(&root, typ);
            remaining += self.left;
        }
        self.left = remaining;
        self.end = deadline;
    }
    fn root(&mut self, root: &Path, typ: usize) {
        if self.stopped() {
            self.partial = true;
            return;
        }
        if !direct(root) {
            return;
        }
        if typ >= 4 {
            self.group(root, typ);
            return;
        }
        let Ok(entries) = fs::read_dir(root) else {
            self.partial = true;
            return;
        };
        for entry in entries {
            if !self.step() {
                return;
            }
            let Ok(e) = entry else {
                self.partial = true;
                continue;
            };
            let Ok(m) = e.metadata() else {
                self.partial = true;
                continue;
            };
            if !m.is_dir() || m.file_attributes() & MASK != 0 {
                continue;
            }
            let p = e.path();

            if typ != 0 {
                // The directory entry already carries creation and write times.
                self.measured_group(&p, typ, &m);
                continue;
            }
            if p.join("pyvenv.cfg").is_file() {
                self.measured_group(&p, 2, &m);
                continue;
            }
            if p.join("package.json").is_file() {
                self.group(&p.join("node_modules"), 1);
                self.group(&p.join(".next"), 0);
                self.group(&p.join("dist"), 0);
            }
            if p.join("Cargo.toml").is_file() {
                self.group(&p.join("target"), 0)
            }
            self.group(&p.join(".venv"), 2);
        }
    }
    fn report(&self) -> String {
        let mut s = if self.partial {
            "Partial review. Only measured folders are shown. Totals may be low."
        } else {
            "Selected folders on C: and D:"
        }
        .to_string();
        for (i, label) in CATEGORIES.iter().enumerate() {
            if self.partial && self.sizes[i] == 0 {
                continue;
            }
            let _ = write!(
                s,
                "\nd\t{label}\t{}\t{}\t{}\t{}",
                self.count[i], self.sizes[i], self.old[i], self.old_bytes[i]
            );
        }
        let _ = write!(s, "\ndup\t{}\t{}", self.copies, self.bytes);
        s
    }
}
fn recent(m: &fs::Metadata, cutoff: SystemTime) -> bool {
    m.created().ok().is_none_or(|t| t > cutoff) || m.modified().ok().is_none_or(|t| t > cutoff)
}
pub(super) fn run(stop: &AtomicBool) -> std::io::Result<String> {
    let home = std::env::home_dir()
        .filter(|p| p.parent() == Some(Path::new(r"C:\Users")))
        .ok_or(std::io::ErrorKind::NotFound)?;
    let mut a = Audit::new(stop);
    a.roots(
        &home.join("AppData/Local"),
        Path::new(r"D:\DevCache\npm"),
        Path::new(r"D:\Projects\WorkstationController\target\debug"),
    );
    if stop.load(Ordering::Acquire) {
        return Ok(String::new());
    }
    Ok(a.report())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extra_locations_are_metadata_only_and_cancel_together() {
        let root = std::env::temp_dir().join(format!("saqr-budget-{}", std::process::id()));
        let stop = AtomicBool::new(false);
        let local = root.join("local");
        let npm = root.join("npm");
        let debug = root.join("debug");
        let paths = [npm.join("_npx/tool"), npm.join("_cacache"), debug.clone()];
        for p in &paths {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("test.js"), vec![42; MIB as usize]).unwrap();
        }
        let mut a = Audit::new(&stop);
        a.roots(&local, &npm, &debug);
        assert_eq!(&a.sizes[3..], &[MIB; 3]);
        assert_eq!((a.read, a.copies), (128 * MIB, 0));
        let mut limited = Audit::new(&stop);
        limited.left = 2;
        limited.roots(&local, &npm, &debug);
        assert!(limited.partial && !limited.report().contains("D: npm"));
        assert_eq!(limited.left, 2);
        stop.store(true, Ordering::Release);
        let mut b = Audit::new(&stop);
        b.roots(&local, &npm, &debug);
        assert!(b.partial && b.sizes.iter().all(|&n| n == 0));
        for p in paths {
            fs::remove_file(p.join("test.js")).unwrap();
            fs::remove_dir(p).unwrap();
        }
        fs::remove_dir(npm.join("_npx")).unwrap();
        fs::remove_dir(npm).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn identical_content_required_and_links_ignored() {
        let root = std::env::temp_dir().join(format!("saqr-build-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let token = AtomicBool::new(false);
        let mut a = Audit::new(&token);
        for i in 0..4 {
            let dir = root.join(i.to_string());
            fs::create_dir(&dir).unwrap();
            let p = dir.join("main.js");
            if i == 3 {
                fs::hard_link(root.join("0/main.js"), &p).unwrap()
            } else {
                fs::write(&p, vec![u8::from(i == 1); MIB as usize]).unwrap()
            }
            a.group(&dir, 0);
        }
        assert_eq!((a.count[0], a.old[0], a.copies, a.bytes), (4, 0, 1, MIB));
        for i in 0..4 {
            let dir = root.join(i.to_string());
            fs::remove_file(dir.join("main.js")).unwrap();
            fs::remove_dir(dir).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
    #[test]
    #[ignore = "bounded read-only review of local development folders"]
    fn profile_development() {
        let t = Instant::now();
        println!("{}", run(&AtomicBool::new(false)).unwrap());
        println!("Elapsed {:?}", t.elapsed());
    }
}
