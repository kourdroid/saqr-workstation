use std::{
    collections::HashMap,
    fs,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::*,
    System::{
        Diagnostics::ToolHelp::*, Environment::ExpandEnvironmentStringsW,
        RemoteDesktop::ProcessIdToSessionId, Threading::*,
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId},
};

type Image = Vec<u16>;
pub type Paths = Vec<Image>;

fn same(a: &[u16], b: &[u16]) -> bool {
    !a.is_empty()
        && a.len() == b.len()
        && unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
                == CSTR_EQUAL
        }
}
pub fn matches(paths: &Paths, front: &[u16], paused: bool) -> bool {
    !paused && paths.iter().any(|p| same(p, front))
}
pub fn background_only(mut workers: Paths, games: &Paths) -> Paths {
    workers.retain(|path| !matches(games, path, false));
    workers
}
pub fn read(path: &Path) -> Paths {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let line = line.trim_start_matches('\u{feff}');
            if line.starts_with('#') || line.is_empty() || line.contains('\0') {
                return None;
            }
            let src: Vec<_> = line.encode_utf16().chain([0]).collect();
            let mut buf = [0u16; 4096];
            let n =
                unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), 4096) } as usize;
            if !(5..=buf.len()).contains(&n) || buf[1] != 58 || buf[2] != 92 {
                return None;
            }
            Some(buf[..n - 1].to_vec())
        })
        .collect()
}

// Call only with fresh owned kernel handles from Open* or CreateToolhelp32Snapshot.
unsafe fn owned(raw: HANDLE) -> Option<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}
fn alive(h: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(h.as_raw_handle(), 0) == WAIT_TIMEOUT }
}
fn image(p: &OwnedHandle) -> Image {
    let mut path = [0u16; 4096];
    let mut n = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(p.as_raw_handle(), 0, path.as_mut_ptr(), &mut n) } == 0 {
        return vec![];
    }
    path[..n as usize].to_vec()
}
pub fn foreground() -> (u32, Image) {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        let path = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))
            .as_ref()
            .map(image)
            .unwrap_or_default();
        (pid, path)
    }
}
fn priority(t: &OwnedHandle) -> i32 {
    unsafe { GetThreadPriority(t.as_raw_handle()) }
}
fn set(t: &OwnedHandle, level: i32) -> bool {
    unsafe { SetThreadPriority(t.as_raw_handle(), level) != 0 }
}

use crate::pressure::{DISCOVERY, Demand};
use saqr::workload::Profile;
use std::time::Instant;
// A cycle or an implausibly deep chain is ambiguous. Skip that candidate.
fn reaches(tree: &HashMap<u32, u32>, mut id: u32, target: u32) -> bool {
    for _ in 0..64 {
        if id == target {
            return true;
        }
        match tree.get(&id) {
            Some(&next) if next != 0 => id = next,
            _ => return false,
        }
    }
    true
}
fn protected(tree: &HashMap<u32, u32>, front: u32, pid: u32) -> bool {
    !tree.contains_key(&front)
        || !tree.contains_key(&pid)
        || reaches(tree, pid, front)
        || reaches(tree, front, pid)
}
#[test]
fn foreground_family_and_bad_snapshot() {
    let t = HashMap::from([(1, 0), (2, 1), (3, 2), (4, 3), (5, 1), (6, 7), (7, 6)]);
    for (front, pid) in [(2, 4), (4, 2), (2, 2), (9, 2), (2, 9), (2, 6)] {
        assert!(protected(&t, front, pid));
    }
    assert!(!protected(&t, 2, 5));
}
struct Worker {
    handle: OwnedHandle,
    demand: Demand,
}
use crate::health::process_ticks;
// Short, bounded grace after switching tasks. Stale IDs can only add exclusions.
#[derive(Default)]
struct Recent(Vec<(u32, Instant)>);
impl Recent {
    fn touch(&mut self, pid: u32, shell: u32, now: Instant) {
        self.0
            .retain(|&(old, t)| old != pid && now.duration_since(t).as_secs() < 120);
        // The shell is a shared launcher. Do not pin all desktop descendants after alt-tab.
        if pid == shell {
            return;
        }
        if self.0.len() >= 8 {
            self.0.remove(0);
        }
        self.0.push((pid, now));
    }
    fn protects(&self, parents: &HashMap<u32, u32>, pid: u32) -> bool {
        self.0
            .iter()
            .any(|&(front, _)| parents.contains_key(&front) && protected(parents, front, pid))
    }
}
#[test]
fn recent_ancestors_expire_and_disappear() {
    use std::time::Duration;
    let mut r = Recent::default();
    let t = Instant::now();
    let tree = HashMap::from([(1, 0), (2, 1), (3, 2), (4, 1)]);
    r.touch(1, 1, t);
    assert!(r.0.is_empty());
    r.touch(2, 1, t);
    r.touch(4, 1, t + Duration::from_secs(119));
    assert!(r.protects(&tree, 3));
    r.touch(4, 1, t + Duration::from_secs(120));
    assert!(!r.protects(&tree, 3));
    for n in 10..50 {
        r.touch(n, 1, t + Duration::from_secs(121));
    }
    assert_eq!(r.0.len(), 8);
    assert!(!r.protects(&tree, 3));
}
pub use saqr::session::Changes;
pub struct Policy {
    pub changes: Changes,
    pub retry: Option<(u32, u32)>,
    pub released: std::collections::BTreeMap<u32, Changes>,
    recent: Recent,
    workers: Paths,
    desktop: Paths,
    names: Paths,
    candidates: HashMap<u32, Worker>,
    discovery: Option<Instant>,
    thread_refresh: Option<Instant>,
    changed: HashMap<u32, (u32, OwnedHandle)>,
    overrides: HashMap<u32, OwnedHandle>,
    pub discoveries: u64,
    pub scans: u64,
}
impl Policy {
    pub fn new(workers: Paths, desktop: Paths) -> Self {
        let names = workers
            .iter()
            .chain(&desktop)
            .map(|p| p.rsplit(|&x| x == 92).next().unwrap_or_default().to_vec())
            .collect();
        Self {
            workers,
            changes: Changes::default(),
            retry: None,
            released: Default::default(),
            desktop,
            names,
            candidates: HashMap::new(),
            recent: Recent::default(),
            discovery: None,
            thread_refresh: None,
            changed: HashMap::new(),
            overrides: HashMap::new(),
            discoveries: 0,
            scans: 0,
        }
    }
    pub fn count(&self) -> usize {
        self.changed.len()
    }
    pub fn adjusted(&self) -> std::collections::BTreeMap<u32, usize> {
        let mut groups = std::collections::BTreeMap::new();
        for (pid, _) in self.changed.values() {
            *groups.entry(*pid).or_default() += 1;
        }
        groups
    }
    pub fn worker_label(&self, pid: u32) -> String {
        self.candidates
            .get(&pid)
            .map(|p| {
                let path = image(&p.handle);
                String::from_utf16_lossy(path.rsplit(|&x| x == 92).next().unwrap_or_default())
                    .replace(['\t', '\r', '\n'], " ")
                    .chars()
                    .take(48)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn tracked(&self) -> usize {
        self.candidates.len()
    }
    pub fn busy(&self) -> usize {
        self.candidates
            .values()
            .filter(|p| p.demand.restrained)
            .count()
    }
    pub fn restore(&mut self) {
        self.candidates.clear();
        self.discovery = None;
        self.thread_refresh = None;
        self.reconcile();
        self.overrides.clear();
    }
    fn reconcile(&mut self) {
        self.overrides.retain(|_, t| alive(t));
        let mut external = Vec::new();
        self.retry = None;
        self.changed.retain(|&id, (pid, t)| {
            let wait = unsafe { WaitForSingleObject(t.as_raw_handle(), 0) };
            if wait == WAIT_FAILED {
                self.retry = Some((*pid, unsafe { GetLastError() }));
                return true;
            }
            if wait == WAIT_OBJECT_0 {
                self.released.entry(*pid).or_default().ended += 1;
                self.changes.ended += 1;
                return false;
            }
            match priority(t) {
                THREAD_PRIORITY_BELOW_NORMAL => {
                    let keep = self
                        .candidates
                        .get(pid)
                        .is_some_and(|p| p.demand.restrained);
                    if keep {
                        return true;
                    }
                    if set(t, THREAD_PRIORITY_NORMAL) {
                        self.released.entry(*pid).or_default().restored += 1;
                        self.changes.restored += 1;
                        false
                    } else {
                        self.retry = Some((*pid, unsafe { GetLastError() }));
                        true
                    }
                }
                i32::MAX => {
                    self.retry = Some((*pid, unsafe { GetLastError() }));
                    true
                }
                _ => {
                    external.push(id);
                    true
                }
            }
        });
        // Remember outside changes for the entire game session, including relief periods.
        for id in external {
            if let Some((pid, t)) = self.changed.remove(&id) {
                self.released.entry(pid).or_default().external += 1;
                self.changes.external += 1;
                self.overrides.insert(id, t);
            }
        }
    }
    pub fn desktop_enabled(&self) -> bool {
        !self.desktop.is_empty()
    }
    pub fn sample(&mut self, host: Option<f64>, desktop: Option<u32>, profile: Profile) {
        let gaming = profile == Profile::Gaming;
        if let Some(pid) = desktop {
            let mut shell = 0;
            unsafe {
                GetWindowThreadProcessId(GetShellWindow(), &mut shell);
            }
            self.recent.touch(pid, shell, Instant::now());
        }
        let now = Instant::now();
        let age = self.discovery.map(|last| now.duration_since(last));
        let hot = host.is_some_and(|v| v >= f64::from(profile.cpu()));
        let discover = if gaming {
            age.is_none_or(|a| {
                a >= if hot {
                    std::time::Duration::from_secs(5)
                } else {
                    DISCOVERY
                }
            })
        } else {
            use crate::pressure::{DesktopScan, desktop_scan};
            match desktop_scan(age, hot, self.candidates.is_empty()) {
                DesktopScan::Discover => true,
                DesktopScan::Reuse => false,
                DesktopScan::Idle if self.count() > 0 => false,
                DesktopScan::Idle => {
                    self.candidates.clear();
                    self.discovery = None;
                    self.overrides.retain(|_, t| alive(t));
                    return;
                }
            }
        };
        self.candidates.retain(|_, p| {
            alive(&p.handle)
                && unsafe { GetPriorityClass(p.handle.as_raw_handle()) == NORMAL_PRIORITY_CLASS }
        });
        if discover {
            self.discover(desktop, profile);
            self.discovery = Some(now);
        }
        let mut entered = false;
        self.candidates.retain(|_, worker| {
            let Some(value) = process_ticks(&worker.handle) else {
                return false;
            };
            let previous = worker.demand.restrained;
            worker.demand.sample(now, value, host);
            entered |= !previous && worker.demand.restrained;
            true
        });
        self.reconcile();
        // Discovery and thread refresh must not trigger each other. A new busy
        // process needs immediate service, existing ones can share the next pass.
        if self.busy() != 0 && (entered || self.thread_refresh.is_none_or(|at| now >= at)) {
            // A slow scan may outlive a focus change.
            if desktop.is_some_and(|pid| foreground().0 != pid) {
                self.restore();
                return;
            }
            self.lower_threads();
            self.thread_refresh = Some(now + DISCOVERY);
        }
    }
    fn discover(&mut self, desktop: Option<u32>, profile: Profile) {
        let gaming = profile == Profile::Gaming;
        if self.names.is_empty() {
            return;
        }
        self.discoveries += 1;
        // Only refresh the process list. Keep validated process handles between samples.
        unsafe {
            let me = GetCurrentProcessId();
            let mut session = 0;
            if ProcessIdToSessionId(me, &mut session) == 0 {
                return;
            }
            let Some(snapshot) = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)) else {
                return;
            };
            let snap = snapshot.as_raw_handle();
            let mut pe = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut parents = HashMap::new();
            let paths = if !gaming {
                &self.desktop
            } else {
                &self.workers
            };
            let mut more = Process32FirstW(snap, &mut pe);
            while more != 0 {
                let pid = pe.th32ProcessID;
                if desktop.is_some() {
                    parents.insert(pid, pe.th32ParentProcessID);
                }
                let name = pe.szExeFile.split(|&x| x == 0).next().unwrap_or_default();
                let mut other = 0;
                if pid != me
                    && matches(&self.names, name, false)
                    && !self.candidates.contains_key(&pid)
                    && let Some(p) = owned(OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                        0,
                        pid,
                    ))
                    && ProcessIdToSessionId(pid, &mut other) != 0
                    && other == session
                    && GetPriorityClass(p.as_raw_handle()) == NORMAL_PRIORITY_CLASS
                    && matches(paths, &image(&p), false)
                    && alive(&p)
                {
                    self.candidates.insert(
                        pid,
                        Worker {
                            handle: p,
                            demand: Demand::new(profile),
                        },
                    );
                }
                more = Process32NextW(snap, &mut pe);
            }
            if let Some(front) = desktop {
                if GetLastError() != ERROR_NO_MORE_FILES {
                    self.candidates.clear();
                }
                self.candidates.retain(|&pid, _| {
                    !protected(&parents, front, pid) && !self.recent.protects(&parents, pid)
                });
            }
        }
    }
    fn lower_threads(&mut self) {
        self.scans += 1;
        // Enumerate only under sustained pressure. Validate thread ownership against
        // the original live process handle before changing any priority.
        unsafe {
            let Some(snapshot) = owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)) else {
                return;
            };
            let snap = snapshot.as_raw_handle();
            let mut te = THREADENTRY32 {
                dwSize: size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut more = Thread32First(snap, &mut te);
            while more != 0 {
                let pid = te.th32OwnerProcessID;
                let tid = te.th32ThreadID;
                if let Some(p) = self.candidates.get(&pid)
                    && p.demand.restrained
                    && !self.overrides.contains_key(&tid)
                    && !self.changed.contains_key(&tid)
                    && let Some(t) = owned(OpenThread(
                        THREAD_QUERY_INFORMATION | THREAD_SET_INFORMATION | THREAD_SYNCHRONIZE,
                        0,
                        tid,
                    ))
                    && GetProcessIdOfThread(t.as_raw_handle()) == pid
                    && alive(&p.handle)
                    && priority(&t) == THREAD_PRIORITY_NORMAL
                    && set(&t, THREAD_PRIORITY_BELOW_NORMAL)
                {
                    self.changed.insert(tid, (pid, t));
                    self.changes.lowered += 1;
                }
                more = Thread32Next(snap, &mut te);
            }
        }
    }
}
impl Drop for Policy {
    fn drop(&mut self) {
        self.restore();
    }
}

// Only review-approved identities can reach this path. Recheck before modifying the working set.
impl Policy {
    pub fn accepts_idle(&self, item: &saqr::review::Idle) -> bool {
        self.idle_handle(item, false).is_some()
    }
    fn idle_handle(&self, item: &saqr::review::Idle, apply: bool) -> Option<OwnedHandle> {
        let pid = item.pid;
        let access = PROCESS_QUERY_LIMITED_INFORMATION
            | PROCESS_SYNCHRONIZE
            | if apply { PROCESS_SET_QUOTA } else { 0 };
        unsafe {
            let me = GetCurrentProcessId();
            let (mut mine, mut other) = (0, 0);
            if pid == me
                || ProcessIdToSessionId(me, &mut mine) == 0
                || ProcessIdToSessionId(pid, &mut other) == 0
                || mine != other
            {
                return None;
            }
            let p = owned(OpenProcess(access, 0, pid))?;
            if !matches(&self.desktop, &image(&p), false)
                || GetPriorityClass(p.as_raw_handle()) != NORMAL_PRIORITY_CLASS
            {
                return None;
            }
            let (front, path) = foreground();
            if path.is_empty() {
                return None;
            }
            let snap = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))?;
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut tree = HashMap::new();
            let mut more = Process32FirstW(snap.as_raw_handle(), &mut entry);
            while more != 0 {
                tree.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                more = Process32NextW(snap.as_raw_handle(), &mut entry);
            }
            if GetLastError() != ERROR_NO_MORE_FILES
                || protected(&tree, front, pid)
                || self.recent.protects(&tree, pid)
                || foreground().0 != front
            {
                return None;
            }
            let (born, cpu) = saqr::health::identity_and_ticks(&p)?;
            if born != item.born || cpu != item.cpu || !alive(&p) {
                return None;
            }
            Some(p)
        }
    }
    pub fn trim(&self, item: &saqr::review::Idle) -> String {
        let Some(p) = self.idle_handle(item, true) else {
            return "I skipped the trim. The worker changed, became active, or Windows denied access.".into();
        };
        let Some(before) = private_mib(&p).filter(|n| *n >= 512) else {
            return "I skipped the trim. I couldn’t confirm 512 MiB of private RAM.".into();
        };
        if unsafe {
            windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(p.as_raw_handle())
        } == 0
        {
            return "Windows declined the trim. I won’t retry automatically.".into();
        }
        let app = saqr::review::display(&item.name);
        match private_mib(&p) {
            Some(after) => format!(
                "{app} (PID {}) used {before} MiB before the trim and {after} MiB just after. It can reload pages as needed.",
                item.pid
            ),
            None => format!("Windows trimmed {app}. I couldn’t measure its RAM afterward."),
        }
    }
}
fn private_mib(p: &OwnedHandle) -> Option<usize> {
    use windows_sys::Win32::System::ProcessStatus::*;
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    (unsafe {
        K32GetProcessMemoryInfo(
            p.as_raw_handle(),
            (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
            m.cb,
        )
    } != 0)
        .then_some(m.PrivateWorkingSetSize >> 20)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn games_always_win_even_if_listed_as_workers() {
        let path = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let games = vec![path(r"D:\Game.exe"), path(r"D:\Second.exe")];
        let workers = vec![
            path(r"D:\SECOND.exe"),
            path(r"D:\Game.exe"),
            path(r"D:\worker.exe"),
        ];
        assert_eq!(background_only(workers, &games), [path(r"D:\worker.exe")]);
    }
    #[test]
    fn exact_foreground() {
        let path = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let games = vec![path(r"D:\Game.exe")];
        assert!(matches(&games, &path(r"d:\GAME.exe"), false));
        assert!(!matches(&games, &path(r"C:\Game.exe"), false));
        assert!(!matches(&games, &[], false));
        assert!(!matches(&games, &games[0], true));
    }

    #[test]
    #[ignore = "explicit isolated memory benchmark"]
    fn trim_fixture() {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Command, Stdio},
        };
        if std::env::var_os("SAQR_TEST_CHILD").is_some() {
            let mut data = vec![0u8; 528 << 20];
            for page in data.chunks_mut(4096) {
                page[0] = 57;
            }
            println!("READY");
            std::io::stdout().flush().unwrap();
            let mut msg = String::new();
            std::io::stdin().read_line(&mut msg).unwrap();
            assert!(std::hint::black_box(&data).chunks(4096).all(|x| x[0] == 57));
            return;
        }
        assert!(saqr::health::Memory::read().unwrap().available_mib > 4096);
        let path = std::env::current_exe().unwrap();
        let mut child = Command::new(&path)
            .args(["trim_fixture", "--ignored", "--nocapture"])
            .env("SAQR_TEST_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.by_ref().any(|s| s.unwrap().contains("READY")));
        let pid = child.id();
        let p = unsafe { owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)).unwrap() };
        let (born, cpu) = saqr::health::identity_and_ticks(&p).unwrap();
        let mut candidate = saqr::review::Idle {
            pid,
            born,
            cpu,
            bytes: 528 << 20,
            name: "fixture.exe".into(),
        };
        assert!(!Policy::new(vec![], vec![]).accepts_idle(&candidate));
        let policy = Policy::new(
            vec![],
            vec![path.to_str().unwrap().encode_utf16().collect()],
        );
        candidate.born += 1;
        assert!(!policy.accepts_idle(&candidate));
        candidate.born -= 1;
        candidate.cpu += 1;
        assert!(!policy.accepts_idle(&candidate));
        candidate.cpu -= 1;
        assert!(policy.accepts_idle(&candidate));
        let start = Instant::now();
        let note = policy.trim(&candidate);
        println!("{note} Took {:?}", start.elapsed());
        assert!(note.contains("before the trim"));
        assert!(private_mib(&p).unwrap() < 512);
        let reload = Instant::now();
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        println!(
            "Reading back every page and exiting took {:?}",
            reload.elapsed()
        );
        assert!(!policy.accepts_idle(&candidate));
    }
}
