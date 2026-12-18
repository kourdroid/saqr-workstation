use crate::recovery::{self, Entry};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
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
    let (_, pid, path) = foreground_window();
    (pid, path)
}
/// The window in front with its process, read once so both always describe the same app.
pub fn foreground_window() -> (isize, u32, Image) {
    let mut pid = 0;
    unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, &mut pid);
        let path = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))
            .as_ref()
            .map(image)
            .unwrap_or_default();
        (window as isize, pid, path)
    }
}
fn priority(t: &OwnedHandle) -> i32 {
    unsafe { GetThreadPriority(t.as_raw_handle()) }
}
fn set(t: &OwnedHandle, level: i32) -> bool {
    unsafe { SetThreadPriority(t.as_raw_handle(), level) != 0 }
}

use crate::pressure::{Demand, THREADS};
use saqr::{brain::Tuning, cores, scene::Scene};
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
    born: u64,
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
    fn pids(&self, now: Instant) -> Vec<u32> {
        self.0
            .iter()
            .filter(|(_, at)| now.duration_since(*at).as_secs() < 120)
            .map(|&(pid, _)| pid)
            .collect()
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
struct Lowered {
    pid: u32,
    entry: Entry,
    handle: OwnedHandle,
    placed: bool,
}
impl Lowered {
    fn ready(&self, gaming: bool) -> bool {
        unsafe {
            WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT
                && GetProcessIdOfThread(self.handle.as_raw_handle()) == self.pid
                && priority(&self.handle) == THREAD_PRIORITY_NORMAL
                && !(gaming && !cores::selected_sets(&self.handle).is_empty())
        }
    }
}
fn apply_lowered(
    dir: Option<&Path>,
    ledger: &[Entry],
    batch: Vec<Lowered>,
    gaming: bool,
) -> Option<Vec<Lowered>> {
    if let Some(dir) = dir
        && !recovery::write_ledger(dir, ledger)
    {
        return None;
    }
    let sets = if gaming {
        cores::efficiency_sets()
    } else {
        Vec::new()
    };
    let mut applied = Vec::new();
    for mut item in batch {
        if item.ready(gaming) && set(&item.handle, THREAD_PRIORITY_BELOW_NORMAL) {
            if !sets.is_empty() && cores::select_sets(&item.handle, &sets) {
                item.placed = true;
            }
            applied.push(item);
        }
    }
    Some(applied)
}
/// The app in front, as permission checks need to know it.
pub struct Focus<'a> {
    pub pid: u32,
    pub gaming: bool,
    pub waiting: bool,
    pub games: &'a [String],
}
pub struct Policy {
    pub changes: Changes,
    pub retry: Option<(u32, u32)>,
    recent: Recent,
    workers: Paths,
    desktop: Paths,
    candidates: HashMap<u32, Worker>,
    discovery: Option<Instant>,
    thread_refresh: Option<Instant>,
    changed: HashMap<u32, Lowered>,
    carried: HashMap<(u32, u32), Entry>,
    ledger_dir: Option<PathBuf>,
    pub ledger_failed: bool,
    overrides: HashMap<u32, OwnedHandle>,
    gaming: bool,
    pub discoveries: u64,
    pub scans: u64,
}
impl Policy {
    pub fn new(workers: Paths, desktop: Paths) -> Self {
        Self {
            workers,
            changes: Changes::default(),
            retry: None,
            desktop,
            candidates: HashMap::new(),
            recent: Recent::default(),
            discovery: None,
            thread_refresh: None,
            changed: HashMap::new(),
            carried: HashMap::new(),
            ledger_dir: None,
            ledger_failed: false,
            overrides: HashMap::new(),
            gaming: false,
            discoveries: 0,
            scans: 0,
        }
    }
    pub fn with_ledger(mut self, dir: &Path) -> Self {
        self.ledger_dir = Some(dir.to_path_buf());
        self
    }
    pub fn carry_denied(mut self, entries: &[Entry]) -> Self {
        for &entry in entries {
            self.carried.insert((entry.pid, entry.tid), entry);
        }
        self
    }
    pub fn count(&self) -> usize {
        self.changed.len()
    }
    pub fn adjusted(&self) -> std::collections::BTreeMap<u32, usize> {
        let mut groups = std::collections::BTreeMap::new();
        for lowered in self.changed.values() {
            *groups.entry(lowered.pid).or_default() += 1;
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
        self.gaming = false;
    }
    fn reconcile(&mut self) {
        self.overrides.retain(|_, t| alive(t));
        let mut external = Vec::new();
        self.retry = None;
        let before = (self.changed.len(), self.carried.len());
        self.changed.retain(|&id, lowered| {
            let pid = lowered.pid;
            let t = &lowered.handle;
            let wait = unsafe { WaitForSingleObject(t.as_raw_handle(), 0) };
            if wait == WAIT_FAILED {
                self.retry = Some((pid, unsafe { GetLastError() }));
                return true;
            }
            if wait == WAIT_OBJECT_0 {
                self.changes.ended += 1;
                return false;
            }
            match priority(t) {
                THREAD_PRIORITY_BELOW_NORMAL => {
                    let keep = self
                        .candidates
                        .get(&pid)
                        .is_some_and(|p| p.demand.restrained);
                    if keep {
                        return true;
                    }
                    if lowered.placed {
                        if !cores::clear_sets(t) {
                            self.retry = Some((pid, unsafe { GetLastError() }));
                            return true;
                        }
                        lowered.placed = false;
                    }
                    if set(t, THREAD_PRIORITY_NORMAL) {
                        self.changes.restored += 1;
                        false
                    } else {
                        self.retry = Some((pid, unsafe { GetLastError() }));
                        true
                    }
                }
                i32::MAX => {
                    self.retry = Some((pid, unsafe { GetLastError() }));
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
            if let Some(lowered) = self.changed.remove(&id) {
                if lowered.placed {
                    cores::clear_sets(&lowered.handle);
                }
                self.changes.external += 1;
                self.overrides.insert(id, lowered.handle);
            }
        }
        self.carried
            .retain(|_, entry| !recovery::process_ended(entry));
        if (self.changed.len(), self.carried.len()) != before {
            self.sync_ledger();
        }
    }
    // One line per live thread ID. A carried entry whose ID was reused gives way to the
    // thread that owns it now, otherwise the ledger would contradict itself.
    fn ledger_entries(&self, batch: &[Lowered]) -> Vec<Entry> {
        let mut lines: BTreeMap<_, _> = self.carried.iter().map(|(&id, &e)| (id, e)).collect();
        for item in self.changed.values().chain(batch) {
            lines.insert((item.pid, item.entry.tid), item.entry);
        }
        lines.into_values().collect()
    }
    fn sync_ledger(&mut self) {
        let Some(dir) = self.ledger_dir.clone() else {
            return;
        };
        let entries = self.ledger_entries(&[]);
        if entries.is_empty() {
            self.ledger_failed = !recovery::remove_ledger(&dir);
        } else {
            self.ledger_failed = !recovery::write_ledger(&dir, &entries);
        }
    }
    fn lower_batch(&mut self, mut batch: Vec<Lowered>) {
        let gaming = self.gaming;
        batch.retain(|item| item.ready(gaming));
        if batch.is_empty() {
            return;
        }
        let expected = batch.len();
        let ledger = self.ledger_entries(&batch);
        let Some(applied) = apply_lowered(self.ledger_dir.as_deref(), &ledger, batch, self.gaming)
        else {
            self.ledger_failed = true;
            return;
        };
        self.ledger_failed = false;
        let applied_count = applied.len();
        for lowered in applied {
            self.carried.remove(&(lowered.pid, lowered.entry.tid));
            self.changed.insert(lowered.entry.tid, lowered);
            self.changes.lowered += 1;
        }
        // A handle that changed between ledger write and lowering leaves a stale ledger line.
        if applied_count != expected {
            self.sync_ledger();
        }
    }
    pub fn approve(&mut self, path: &str) {
        let wide: Vec<u16> = path.encode_utf16().collect();
        for list in [&mut self.workers, &mut self.desktop] {
            if !matches(list, &wide, false) {
                list.push(wide.clone());
            }
        }
    }
    pub fn approved(&self, gaming: bool) -> Vec<String> {
        let list = if gaming { &self.workers } else { &self.desktop };
        list.iter().map(|p| String::from_utf16_lossy(p)).collect()
    }
    pub fn recent(&self) -> Vec<u32> {
        self.recent.pids(Instant::now())
    }
    pub fn desktop_enabled(&self) -> bool {
        !self.desktop.is_empty()
    }
    pub fn touch(&mut self, pid: u32) {
        let mut shell = 0;
        unsafe {
            GetWindowThreadProcessId(GetShellWindow(), &mut shell);
        }
        self.recent.touch(pid, shell, Instant::now());
    }
    pub fn sample(&mut self, host: Option<f64>, tuning: &Tuning, scene: &mut Scene, front: Focus) {
        use crate::pressure::{DesktopScan, desktop_scan};
        self.gaming = front.gaming;
        if !front.gaming && self.changed.values().any(|lowered| lowered.placed) {
            self.restore();
        }
        let now = Instant::now();
        let age = self.discovery.map(|last| now.duration_since(last));
        let hot = host.is_some_and(|v| v >= tuning.enter_cpu);
        let discover = match desktop_scan(age, hot, self.candidates.is_empty()) {
            DesktopScan::Discover => true,
            DesktopScan::Reuse => false,
            DesktopScan::Idle if self.count() > 0 => false,
            DesktopScan::Idle => {
                self.candidates.clear();
                self.discovery = None;
                self.overrides.retain(|_, t| alive(t));
                return;
            }
        };
        self.candidates.retain(|_, p| {
            alive(&p.handle)
                && unsafe { GetPriorityClass(p.handle.as_raw_handle()) == NORMAL_PRIORITY_CLASS }
        });
        if discover {
            self.discover(scene, &front, now);
            self.discovery = Some(now);
        }
        let mut entered = false;
        self.candidates.retain(|_, worker| {
            let Some(value) = process_ticks(&worker.handle) else {
                return false;
            };
            let previous = worker.demand.restrained;
            worker.demand.sample(now, value, host, tuning);
            entered |= !previous && worker.demand.restrained;
            true
        });
        self.reconcile();
        // Discovery and thread refresh must not trigger each other. A new busy
        // process needs immediate service, existing ones can share the next pass.
        if self.busy() != 0 && (entered || self.thread_refresh.is_none_or(|at| now >= at)) {
            // A slow scan may outlive a focus change.
            if foreground().0 != front.pid {
                self.restore();
                return;
            }
            self.lower_threads();
            self.thread_refresh = Some(now + THREADS);
        }
    }
    fn discover(&mut self, scene: &mut Scene, front: &Focus, now: Instant) {
        let approved = self.approved(front.gaming);
        if approved.is_empty() || scene.ensure(front.games, now).is_err() {
            self.candidates.clear();
            return;
        }
        self.discoveries += 1;
        let recent = self.recent.pids(now);
        let allowed = scene.allowed(&approved, front.games, front.pid, &recent, front.waiting);
        self.candidates
            .retain(|pid, w| allowed.get(pid).is_some_and(|id| id.born == w.born));
        let paths = if front.gaming {
            &self.workers
        } else {
            &self.desktop
        };
        unsafe {
            let me = GetCurrentProcessId();
            let mut session = 0;
            if ProcessIdToSessionId(me, &mut session) == 0 {
                return;
            }
            for (&pid, id) in allowed.iter().filter(|(pid, _)| **pid != me) {
                let mut other = 0;
                if !self.candidates.contains_key(&pid)
                    && let Some(p) = owned(OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                        0,
                        pid,
                    ))
                    && ProcessIdToSessionId(pid, &mut other) != 0
                    && other == session
                    && GetPriorityClass(p.as_raw_handle()) == NORMAL_PRIORITY_CLASS
                    && matches(paths, &image(&p), false)
                    && recovery::process_creation(&p) == Some(id.born)
                    && alive(&p)
                {
                    self.candidates.insert(
                        pid,
                        Worker {
                            born: id.born,
                            handle: p,
                            demand: Demand::default(),
                        },
                    );
                }
            }
        }
    }
    fn lower_threads(&mut self) {
        self.scans += 1;
        // Enumerate only under sustained pressure. Validate thread ownership against
        // the original live process handle before changing any priority.
        let mut batch = Vec::new();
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
                        THREAD_QUERY_INFORMATION
                            | THREAD_SET_INFORMATION
                            | THREAD_QUERY_LIMITED_INFORMATION
                            | THREAD_SET_LIMITED_INFORMATION
                            | THREAD_SYNCHRONIZE,
                        0,
                        tid,
                    ))
                    && GetProcessIdOfThread(t.as_raw_handle()) == pid
                    && alive(&p.handle)
                    && priority(&t) == THREAD_PRIORITY_NORMAL
                    && let Some(pid_born) = recovery::process_creation(&p.handle)
                    && let Some(tid_born) = recovery::thread_creation(&t)
                {
                    batch.push(Lowered {
                        pid,
                        entry: Entry {
                            pid,
                            pid_born,
                            tid,
                            tid_born,
                        },
                        handle: t,
                        placed: false,
                    });
                }
                more = Thread32Next(snap, &mut te);
            }
        }
        self.lower_batch(batch);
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
            return "Nothing freed. The app is in use again.".into();
        };
        let Some(before) = private_mib(&p).filter(|n| *n >= 512) else {
            return "Nothing freed. The app uses less memory now.".into();
        };
        if unsafe {
            windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(p.as_raw_handle())
        } == 0
        {
            return "Nothing freed. Windows refused.".into();
        }
        let app = saqr::text::app(&item.name);
        match private_mib(&p) {
            Some(after) => format!(
                "{app}: {} to {}",
                saqr::text::size((before as u64) << 20),
                saqr::text::size((after as u64) << 20)
            ),
            None => format!("{app}: memory freed"),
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

    fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "saqr-policy-{}-{}-{}",
            std::process::id(),
            tag,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn own_process_born() -> u64 {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, std::process::id()) };
        assert!(!raw.is_null());
        let p = unsafe { OwnedHandle::from_raw_handle(raw) };
        recovery::process_creation(&p).unwrap()
    }

    fn open_thread(tid: u32) -> OwnedHandle {
        let raw = unsafe {
            OpenThread(
                THREAD_QUERY_INFORMATION
                    | THREAD_SET_INFORMATION
                    | THREAD_QUERY_LIMITED_INFORMATION
                    | THREAD_SET_LIMITED_INFORMATION
                    | THREAD_SYNCHRONIZE,
                0,
                tid,
            )
        };
        assert!(!raw.is_null());
        unsafe { OwnedHandle::from_raw_handle(raw) }
    }

    struct ParkedThread {
        tid: u32,
        release: Option<std::sync::mpsc::Sender<()>>,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl ParkedThread {
        fn new() -> Self {
            use std::time::Duration;
            let (tid_tx, tid_rx) = std::sync::mpsc::channel();
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let join = std::thread::spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                let _ = tid_tx.send(tid);
                let _ = wait.recv();
            });
            let tid = tid_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            Self {
                tid,
                release: Some(release),
                join: Some(join),
            }
        }
        fn pending(&self) -> Lowered {
            let handle = open_thread(self.tid);
            let pid = std::process::id();
            Lowered {
                pid,
                entry: Entry {
                    pid,
                    pid_born: own_process_born(),
                    tid: self.tid,
                    tid_born: recovery::thread_creation(&handle).unwrap(),
                },
                handle,
                placed: false,
            }
        }
    }

    impl Drop for ParkedThread {
        fn drop(&mut self) {
            drop(self.release.take());
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    #[test]
    fn ledger_failure_blocks_lowering_and_next_success_clears() {
        let root = temp_dir("failure");
        let missing = root.join("missing");
        let parked = ParkedThread::new();
        let mut policy = Policy::new(vec![], vec![]).with_ledger(&missing);
        policy.lower_batch(vec![parked.pending()]);
        assert!(policy.ledger_failed);
        assert_eq!(policy.count(), 0);
        assert_eq!(policy.changes.lowered, 0);
        assert_eq!(priority(&open_thread(parked.tid)), THREAD_PRIORITY_NORMAL);
        assert!(!missing.join(recovery::LEDGER_FILE).exists());

        fs::create_dir_all(&missing).unwrap();
        policy.lower_batch(vec![parked.pending()]);
        assert!(!policy.ledger_failed);
        assert_eq!(policy.count(), 1);
        assert_eq!(policy.changes.lowered, 1);
        assert_eq!(
            priority(&open_thread(parked.tid)),
            THREAD_PRIORITY_BELOW_NORMAL
        );
        assert!(missing.join(recovery::LEDGER_FILE).exists());

        policy.restore();
        assert_eq!(policy.count(), 0);
        assert_eq!(priority(&open_thread(parked.tid)), THREAD_PRIORITY_NORMAL);
        assert!(!missing.join(recovery::LEDGER_FILE).exists());
        drop(policy);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn thread_lowered_by_someone_else_is_never_listed() {
        let dir = temp_dir("foreign");
        let parked = ParkedThread::new();
        let pending = parked.pending();
        assert!(set(&open_thread(parked.tid), THREAD_PRIORITY_BELOW_NORMAL));
        let mut policy = Policy::new(vec![], vec![]).with_ledger(&dir);
        policy.lower_batch(vec![pending]);
        assert_eq!(policy.count(), 0);
        assert!(!dir.join(recovery::LEDGER_FILE).exists());
        drop(policy);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gaming_places_and_restores_efficiency_sets() {
        let efficiency = cores::efficiency_sets();
        if efficiency.is_empty() {
            return;
        }
        let dir = temp_dir("efficiency");
        let parked = ParkedThread::new();
        let mut policy = Policy::new(vec![], vec![]).with_ledger(&dir);
        policy.gaming = true;
        policy.lower_batch(vec![parked.pending()]);
        assert_eq!(policy.count(), 1);
        let handle = open_thread(parked.tid);
        assert_eq!(priority(&handle), THREAD_PRIORITY_BELOW_NORMAL);
        let mut placed = cores::selected_sets(&handle);
        placed.sort_unstable();
        let mut wanted = efficiency;
        wanted.sort_unstable();
        assert_eq!(placed, wanted);

        policy.restore();
        assert_eq!(policy.count(), 0);
        assert_eq!(priority(&handle), THREAD_PRIORITY_NORMAL);
        assert!(cores::selected_sets(&handle).is_empty());
        assert!(!dir.join(recovery::LEDGER_FILE).exists());
        drop(policy);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn warning_clears_once_the_ledger_is_empty() {
        let dir = temp_dir("warning");
        let mut policy = Policy::new(vec![], vec![]).with_ledger(&dir);
        policy.ledger_failed = true;
        policy.sync_ledger();
        assert!(!policy.ledger_failed);
        drop(policy);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reused_thread_id_replaces_the_carried_line() {
        let dir = temp_dir("reused");
        let parked = ParkedThread::new();
        let live = parked.pending();
        let stale = Entry {
            tid_born: 1,
            ..live.entry
        };
        let mut policy = Policy::new(vec![], vec![])
            .with_ledger(&dir)
            .carry_denied(&[stale]);
        policy.lower_batch(vec![live]);
        std::mem::forget(std::mem::take(&mut policy.changed));
        assert_eq!(recovery::recover(&dir).restored, 1);
        assert_eq!(priority(&open_thread(parked.tid)), THREAD_PRIORITY_NORMAL);
        policy.carried.clear();
        drop(policy);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_managed_leaves_no_ledger_file() {
        let dir = temp_dir("empty");
        let mut policy = Policy::new(vec![], vec![]).with_ledger(&dir);
        policy.restore();
        assert!(!dir.join(recovery::LEDGER_FILE).exists());
        drop(policy);
        assert!(!dir.join(recovery::LEDGER_FILE).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn denied_carried_entries_survive_first_ledger_write() {
        let dir = temp_dir("carried");
        let parked = ParkedThread::new();
        let pid = std::process::id();
        let mut fake_tid = parked.tid ^ 0x8000_0000;
        if fake_tid == parked.tid {
            fake_tid = parked.tid.wrapping_add(1);
        }
        let carried = Entry {
            pid,
            pid_born: own_process_born(),
            tid: fake_tid,
            tid_born: 1,
        };
        let mut policy = Policy::new(vec![], vec![])
            .with_ledger(&dir)
            .carry_denied(&[carried]);
        policy.lower_batch(vec![parked.pending()]);
        assert_eq!(policy.count(), 1);
        let text = fs::read_to_string(dir.join(recovery::LEDGER_FILE)).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains(&format!("{pid} {} {fake_tid} 1\n", carried.pid_born)));

        policy.restore();
        assert_eq!(policy.count(), 0);
        let text = fs::read_to_string(dir.join(recovery::LEDGER_FILE)).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains(&format!("{pid} {} {fake_tid} 1\n", carried.pid_born)));
        drop(policy);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn real_crash_recovery_restores_other_process() {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Command, Stdio},
            time::Duration,
        };
        if std::env::var_os("SAQR_CRASH_PARK").is_some() {
            let (tid_tx, tid_rx) = std::sync::mpsc::channel();
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let join = std::thread::spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                let _ = tid_tx.send(tid);
                let _ = wait.recv();
            });
            let tid = tid_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            println!("TID {tid}");
            std::io::stdout().flush().unwrap();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            drop(release);
            let _ = join.join();
            return;
        }
        if std::env::var_os("SAQR_CRASH_LOWER").is_some() {
            let pid: u32 = std::env::var("SAQR_CRASH_WORKER_PID")
                .unwrap()
                .parse()
                .unwrap();
            let tid: u32 = std::env::var("SAQR_CRASH_WORKER_TID")
                .unwrap()
                .parse()
                .unwrap();
            let dir = PathBuf::from(std::env::var("SAQR_CRASH_DIR").unwrap());
            let mut policy = Policy::new(vec![], vec![]).with_ledger(&dir);
            let raw_process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            assert!(!raw_process.is_null());
            let process = unsafe { OwnedHandle::from_raw_handle(raw_process) };
            let handle = open_thread(tid);
            assert_eq!(unsafe { GetProcessIdOfThread(handle.as_raw_handle()) }, pid);
            assert_eq!(priority(&handle), THREAD_PRIORITY_NORMAL);
            let entry = Entry {
                pid,
                pid_born: recovery::process_creation(&process).unwrap(),
                tid,
                tid_born: recovery::thread_creation(&handle).unwrap(),
            };
            policy.lower_batch(vec![Lowered {
                pid,
                entry,
                handle,
                placed: false,
            }]);
            assert!(!policy.ledger_failed);
            assert_eq!(policy.count(), 1);
            println!("READY");
            std::io::stdout().flush().unwrap();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            drop(policy);
            return;
        }
        let dir = temp_dir("crash");
        let exe = std::env::current_exe().unwrap();
        let mut worker = Command::new(&exe)
            .args(["real_crash_recovery_restores_other_process", "--nocapture"])
            .env("SAQR_CRASH_PARK", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut worker_lines = BufReader::new(worker.stdout.take().unwrap()).lines();
        let tid = loop {
            let line = worker_lines.next().expect("worker output ended").unwrap();
            if let Some(rest) = line.strip_prefix("TID ") {
                break rest.trim().parse::<u32>().unwrap();
            }
        };
        let mut crash = Command::new(&exe)
            .args(["real_crash_recovery_restores_other_process", "--nocapture"])
            .env("SAQR_CRASH_LOWER", "1")
            .env("SAQR_CRASH_WORKER_PID", worker.id().to_string())
            .env("SAQR_CRASH_WORKER_TID", tid.to_string())
            .env("SAQR_CRASH_DIR", &dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut crash_lines = BufReader::new(crash.stdout.take().unwrap()).lines();
        assert!(crash_lines.by_ref().any(|s| s.unwrap().contains("READY")));
        let handle = open_thread(tid);
        assert_eq!(priority(&handle), THREAD_PRIORITY_BELOW_NORMAL);
        crash.kill().unwrap();
        crash.wait().unwrap();
        assert_eq!(priority(&handle), THREAD_PRIORITY_BELOW_NORMAL);
        assert!(dir.join(recovery::LEDGER_FILE).exists());
        let r = recovery::recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (1, 0, 0, 0));
        assert_eq!(priority(&handle), THREAD_PRIORITY_NORMAL);
        assert!(!dir.join(recovery::LEDGER_FILE).exists());
        let _ = worker.kill();
        let _ = worker.wait();
        let _ = fs::remove_dir_all(&dir);
    }
}
