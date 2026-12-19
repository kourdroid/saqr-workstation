//! A bounded walk of known caches. Never accept a path from Studio.
use super::*;
use std::{
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
use windows_sys::Win32::{
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::*,
};

const UNSAFE: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_SYSTEM
    | FILE_ATTRIBUTE_READONLY
    | FILE_ATTRIBUTE_DIRECTORY;
const MAX_FILES: u64 = 4096;
const MAX_BYTES: u64 = 1 << 30;
const OLD: u64 = 14 * 86400;
const CACHES: [&str; 4] = [
    r"AppData\Local\Temp\node-compile-cache",
    r"AppData\Local\Temp\jest",
    r"AppData\Local\go-build",
    r".expo\android-apk-cache",
];
fn hex(name: &str, n: usize) -> bool {
    name.len() == n && name.bytes().all(|b| b.is_ascii_hexdigit())
}
fn recognized(i: usize, rel: &Path) -> bool {
    if rel.to_str().is_none() {
        return false;
    }
    let mut it = rel.iter().filter_map(|v| v.to_str());
    let Some(a) = it.next() else { return false };
    match (i, it.next(), it.next(), it.next()) {
        (0, Some(b), None, None) => a.starts_with('v') && a.contains("-x64-") && hex(b, 8),
        (1, Some(b), Some(c), None) => {
            a.starts_with("jest-transform-cache-")
                && hex(b, 2)
                && c.strip_suffix(".map")
                    .unwrap_or(c)
                    .rsplit_once('_')
                    .is_some_and(|(_, s)| hex(s, 32) && s.starts_with(b))
        }
        (1, None, None, None) => a
            .strip_prefix("haste-map-")
            .or_else(|| a.strip_prefix("perf-cache-"))
            .is_some_and(|s| s.len() >= 65 && s.split('-').all(|h| hex(h, 32))),
        (2, Some(b), None, None) => {
            hex(a, 2)
                && b.starts_with(a)
                && b.rsplit_once('-')
                    .is_some_and(|(s, t)| hex(s, 64) && matches!(t, "a" | "d"))
        }
        (3, None, None, None) => a
            .strip_prefix("Expo-Go-")
            .and_then(|v| v.strip_suffix(".apk"))
            .is_some_and(|v| {
                v.split('.').count() == 3 && v.split('.').all(|n| n.parse::<u32>().is_ok())
            }),
        _ => false,
    }
}
fn old(m: &fs::Metadata, now: SystemTime) -> bool {
    m.file_attributes() & UNSAFE == 0
        && m.len() > 0
        && m.len() <= MAX_BYTES
        && [m.modified(), m.created()].into_iter().all(|t| {
            t.ok()
                .and_then(|v| now.duration_since(v).ok())
                .is_some_and(|age| age.as_secs() >= OLD)
        })
}
// Absolute long form of the literal path. Junctions and symlinks keep their own
// names, so a redirected path still differs from the handle's final path.
fn literal(path: &Path) -> Option<Vec<u16>> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut full = [0u16; 1024];
    let n = unsafe {
        GetFullPathNameW(
            raw.as_ptr(),
            full.len() as u32,
            full.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    if n == 0 || n >= full.len() {
        return None;
    }
    let mut long = [0u16; 1024];
    let m =
        unsafe { GetLongPathNameW(full.as_ptr(), long.as_mut_ptr(), long.len() as u32) } as usize;
    if m == 0 || m >= long.len() {
        return None;
    }
    let mut out = Vec::with_capacity(m + 4);
    if !(m >= 4 && long[..4] == ['\\' as u16, '\\' as u16, '?' as u16, '\\' as u16]) {
        out.extend(r"\\?\".encode_utf16());
    }
    out.extend_from_slice(&long[..m]);
    Some(out)
}
fn same_path(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.len() <= i32::MAX as usize
        && unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
                == CSTR_EQUAL
        }
}
// Keep the very same exclusive handle for validation and removal. Even a swapped
// parent junction must resolve to exactly the expected DOS path.
fn remove(path: &Path, expected: &fs::Metadata, now: SystemTime, stop: &AtomicBool) -> bool {
    let Some(target) = literal(path) else {
        return false;
    };
    let Ok(f) = fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    let Ok(m) = f.metadata() else { return false };
    if !old(&m, now)
        || m.len() != expected.len()
        || m.last_write_time() != expected.last_write_time()
        || m.creation_time() != expected.creation_time()
    {
        return false;
    }
    let handle = f.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut actual = [0u16; 1024];
    unsafe {
        let n = GetFinalPathNameByHandleW(
            handle,
            actual.as_mut_ptr(),
            actual.len() as u32,
            FILE_NAME_NORMALIZED,
        ) as usize;
        if n == 0
            || n >= actual.len()
            || !same_path(&target, &actual[..n])
            || GetFileInformationByHandle(handle, &mut info) == 0
            || info.nNumberOfLinks != 1
            || stop.load(Ordering::Acquire)
        {
            return false;
        }
        let flag = FILE_DISPOSITION_INFO { DeleteFile: true };
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&flag as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}
struct Walk<'a> {
    result: Inventory,
    stop: &'a AtomicBool,
    remaining: usize,
    until: Instant,
    now: SystemTime,
    clear: bool,
    incomplete: bool,
    halted: bool,
}
impl Walk<'_> {
    fn visit(&mut self, i: usize, root: &Path, dir: &Path, depth: u8) {
        let entries = match fs::read_dir(dir) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {
                self.incomplete = true;
                return;
            }
        };
        for item in entries {
            if self.remaining == 0
                || self.stop.load(Ordering::Acquire)
                || Instant::now() >= self.until
            {
                self.incomplete = true;
                self.halted = true;
                return;
            }
            self.remaining -= 1;
            if self.remaining.is_multiple_of(2048) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let Ok(e) = item else {
                self.incomplete = true;
                continue;
            };
            let Ok(m) = e.metadata() else {
                self.incomplete = true;
                continue;
            };
            if m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) != 0 {
                continue;
            }
            if m.is_dir() {
                if depth > 0 {
                    self.visit(i, root, &e.path(), depth - 1);
                    if self.halted {
                        return;
                    }
                } else {
                    self.incomplete = true
                }
                continue;
            }
            let bytes = m.len();
            if i < CACHES.len() && old(&m, self.now) {
                let path = e.path();
                if path.strip_prefix(root).is_ok_and(|r| recognized(i, r)) {
                    if self.clear
                        && self.result.removed < MAX_FILES
                        && self.result.bytes + bytes <= MAX_BYTES
                    {
                        if remove(&path, &m, self.now, self.stop) {
                            self.result.removed += 1;
                            self.result.bytes += bytes;
                            self.result.removed_by[i] += bytes;
                            continue;
                        }
                        self.result.skipped += 1;
                    }
                    self.result.eligible[i] += bytes;
                }
            }
            self.result.sizes[i] = self.result.sizes[i].saturating_add(bytes);
        }
    }
    fn tree(&mut self, i: usize, root: &Path, depth: u8) {
        for p in root.ancestors() {
            match fs::symlink_metadata(p) {
                Ok(m)
                    if m.is_dir()
                        && m.file_attributes()
                            & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE)
                            == 0 => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                _ => {
                    self.incomplete = true;
                    return;
                }
            }
        }
        self.visit(i, root, root, depth)
    }
    fn file(&mut self, i: usize, path: &Path) {
        match path.canonicalize() {
            Ok(path) => {
                let Some(s) = path.to_str() else {
                    self.incomplete = true;
                    return;
                };
                let drive = if s.starts_with(r"\\?\D:\") {
                    1
                } else if s.starts_with(r"\\?\C:\") {
                    0
                } else {
                    self.incomplete = true;
                    return;
                };
                match path.metadata() {
                    Ok(meta) => {
                        self.result.sizes[i] = meta.len();
                        self.result.drives[i] = drive;
                    }
                    Err(_) => self.incomplete = true,
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => self.incomplete = true,
        }
    }
}
#[derive(Clone)]
struct Target {
    path: PathBuf,
    depth: u8,
    file: bool,
}
impl Target {
    fn dir(path: PathBuf, depth: u8) -> Self {
        Self {
            path,
            depth,
            file: false,
        }
    }
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            depth: 0,
            file: true,
        }
    }
}
fn targets(home: &Path, dir: &Path) -> [Target; COUNT] {
    [
        Target::dir(home.join(CACHES[0]), 2),
        Target::dir(home.join(CACHES[1]), 2),
        Target::dir(home.join(CACHES[2]), 2),
        Target::dir(home.join(CACHES[3]), 2),
        // The entries below can only report sizes. Never clean these locations.
        Target::dir(home.join(".cache/codebase-memory-mcp"), 0),
        Target::dir(
            PathBuf::from(
                r"C:\ProgramData\NVIDIA Corporation\NVIDIA App\UpdateFramework\ota-artifacts",
            ),
            9,
        ),
        Target::dir(dir.join("captures"), 2),
        Target::file(home.join(".codex/thread_history_1.sqlite")),
        Target::file(home.join(".local/share/opencode/opencode.db")),
        Target::file(home.join("AppData/Local/Docker/wsl/disk/docker_data.vhdx")),
    ]
}
// Least recently tried first. A location too large to finish moves to the back instead of
// taking every later run. A cleanup starts with the locations it may clean.
pub(super) fn order(tried: &[u64; COUNT], clear: bool) -> [usize; COUNT] {
    let mut order = std::array::from_fn(|i| i);
    order.sort_by_key(|&i| (clear && i >= CACHES.len(), tried[i], i));
    order
}
pub(super) fn run(
    home: &Path,
    dir: &Path,
    clear: bool,
    stop: &AtomicBool,
    order: [usize; COUNT],
) -> Inventory {
    let targets = targets(home, dir);
    run_targets(
        &targets,
        dir,
        clear,
        stop,
        order,
        400_000,
        Duration::from_secs(60),
    )
}
fn run_targets(
    targets: &[Target; COUNT],
    dir: &Path,
    clear: bool,
    stop: &AtomicBool,
    order: [usize; COUNT],
    remaining: usize,
    limit: Duration,
) -> Inventory {
    let mut w = Walk {
        result: Inventory::default(),
        stop,
        remaining,
        until: Instant::now() + limit,
        now: SystemTime::now(),
        clear,
        incomplete: false,
        halted: false,
    };
    for i in order {
        if w.stop.load(Ordering::Acquire) || w.remaining == 0 || Instant::now() >= w.until {
            w.result.interrupted = true;
            break;
        }
        w.result.attempted[i] = true;
        w.incomplete = false;
        if targets[i].file {
            w.file(i, &targets[i].path);
        } else {
            w.tree(i, &targets[i].path, targets[i].depth);
        }
        if !w.incomplete {
            w.result.complete[i] = true;
        }
        if w.halted {
            w.result.interrupted = true;
            break;
        }
    }
    w.result.drives[6] = u8::from(dir.starts_with(r"D:\"));
    w.result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signatures() {
        assert!(recognized(0, Path::new("v26.13.0-x64-310b2ce3/000a1de6")));
        assert!(!recognized(0, Path::new("v26.13.0-x64-310b2ce3/notes.md")));
        assert!(recognized(
            1,
            Path::new(
                "jest-transform-cache-1c8c05278405742a2ffe6130c44a61a5-79ef2876fae7ca75eedb2aa53dc48338/00/instrumentContractstest_00e0250449c9268bac5f4c4b9a04c634.map"
            )
        ));
        assert!(recognized(
            2,
            Path::new(&format!("ab/ab{}-a", "1".repeat(62)))
        ));
        assert!(recognized(3, Path::new("Expo-Go-56.0.1.apk")));
        assert!(!recognized(3, Path::new("MyApp.apk")));
        assert!(!recognized(4, Path::new("Expo-Go-56.0.1.apk")));
    }
    #[test]
    fn exclusive_delete_only_for_old_unchanged_unlinked_files() {
        let p = std::env::temp_dir().join(format!("saqr-clean-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        let file = p.join("Expo-Go-56.0.1.apk");
        let hard = p.join("copy");
        let note = p.join("photo.jpg");
        fs::write(&file, b"data").unwrap();
        fs::write(&note, b"mine").unwrap();
        let now = SystemTime::now();
        let future = now + Duration::from_secs(OLD + 60);
        let token = AtomicBool::new(false);
        let inspect = |clear, now| {
            let mut walk = Walk {
                result: Inventory::default(),
                stop: &token,
                remaining: 100,
                until: Instant::now() + Duration::from_secs(3),
                now,
                clear,
                incomplete: false,
                halted: false,
            };
            walk.tree(3, &p, 0);
            walk.result
        };
        assert_eq!(inspect(true, now).removed, 0);
        assert_eq!(inspect(false, future).eligible[3], 4);
        let m = file.metadata().unwrap();
        fs::write(&file, b"modified").unwrap();
        assert!(!remove(&file, &m, future, &token));
        fs::hard_link(&file, &hard).unwrap();
        assert_eq!(inspect(true, future).skipped, 1);
        fs::remove_file(hard).unwrap();
        let lock = fs::File::open(&file).unwrap();
        assert_eq!(inspect(true, future).skipped, 1);
        drop(lock);
        token.store(true, Ordering::Release);
        assert_eq!(inspect(true, future).removed, 0);
        token.store(false, Ordering::Release);
        let result = inspect(true, future);
        assert_eq!((result.bytes, result.removed, result.sizes[3]), (8, 1, 4));
        assert!(!file.exists());
        assert_eq!(fs::read(&note).unwrap(), b"mine");
        fs::remove_file(note).unwrap();
        fs::remove_dir(p).unwrap();
    }
    #[test]
    fn refuses_redirected_cache() {
        let p = std::env::temp_dir().join(format!("saqr-redirect-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        let real = p.join("real");
        let link = p.join("junction");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("Expo-Go-56.0.1.apk"), b"data").unwrap();
        let status=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","New-Item -ItemType Junction -Path $env:SAQR_LINK -Target $env:SAQR_REAL -ErrorAction Stop | Out-Null"]).env("SAQR_LINK",&link).env("SAQR_REAL",&real).status().unwrap();
        assert!(status.success());
        let token = AtomicBool::new(false);
        let future = SystemTime::now() + Duration::from_secs(OLD + 60);
        let mut walk = Walk {
            result: Inventory::default(),
            stop: &token,
            remaining: 100,
            until: Instant::now() + Duration::from_secs(3),
            now: future,
            clear: true,
            incomplete: false,
            halted: false,
        };
        walk.tree(3, &link, 0);
        assert!(walk.incomplete);
        let path = link.join("Expo-Go-56.0.1.apk");
        assert!(!remove(&path, &path.metadata().unwrap(), future, &token));
        assert!(real.join("Expo-Go-56.0.1.apk").exists());
        fs::remove_dir(link).unwrap();
        fs::remove_file(real.join("Expo-Go-56.0.1.apk")).unwrap();
        fs::remove_dir(real).unwrap();
        fs::remove_dir(p).unwrap();
    }
    #[test]
    fn budgeted_runs_converge_to_complete_measurements() {
        let base = std::env::temp_dir().join(format!("saqr-scan-order-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir(&base).unwrap();
        let mut targets = std::array::from_fn(|i| {
            let path = base.join(format!("t{i}"));
            if i < 7 {
                fs::create_dir(&path).unwrap();
                fs::write(path.join("one"), b"x").unwrap();
                Target::dir(path, 0)
            } else {
                fs::write(&path, b"xyz").unwrap();
                Target::file(path)
            }
        });
        // Keep location 6 inside the temp tree instead of a captures subfolder.
        targets[6] = Target::dir(base.join("t6"), 0);
        let token = AtomicBool::new(false);
        // Six entries never fit in a budget of three.
        for n in 0..5 {
            fs::write(base.join(format!("t1/extra{n}")), b"x").unwrap();
        }
        let mut view = View::default();
        let mut tried = [0; COUNT];
        for at in 100..120 {
            let inv = run_targets(
                &targets,
                &base,
                false,
                &token,
                order(&tried, false),
                3,
                Duration::from_secs(5),
            );
            view.finish(&inv, at, 0);
            for i in (0..COUNT).filter(|&i| inv.attempted[i]) {
                tried[i] = at;
            }
        }
        for (i, &t) in view.measured.iter().enumerate() {
            assert_eq!(t > 0, i != 1, "location {i}");
        }
        assert!(view.partial);
        assert_eq!(order(&tried, true)[..4].iter().sum::<usize>(), 6);
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn stop_before_start_leaves_every_location_incomplete() {
        let base = std::env::temp_dir().join(format!("saqr-scan-stop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir(&base).unwrap();
        let targets = std::array::from_fn(|i| Target::dir(base.join(format!("t{i}")), 0));
        let token = AtomicBool::new(true);
        let inv = run_targets(
            &targets,
            &base,
            false,
            &token,
            order(&[0; COUNT], false),
            100,
            Duration::from_secs(5),
        );
        assert!(inv.interrupted);
        assert!(inv.complete.iter().all(|c| !c));
        fs::remove_dir_all(base).unwrap();
    }
}
