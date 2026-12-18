//! Write-ahead ledger for lowered worker threads and startup recovery.
use saqr::{
    cores,
    health::{identity_and_ticks, ticks},
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};
use windows_sys::Win32::{Foundation::*, System::Threading::*};

pub const LEDGER_FILE: &str = "saqr-lowered.txt";
const BAD_LEDGER: &str = "saqr-lowered.bad";
const HEADER: &str = "saqr-lowered v1";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entry {
    pub pid: u32,
    pub pid_born: u64,
    pub tid: u32,
    pub tid_born: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Recovery {
    pub restored: u64,
    pub gone: u64,
    pub external: u64,
    pub denied: u64,
    pub denied_entries: Vec<Entry>,
}

// Call only with fresh owned kernel handles from Open* or CreateToolhelp32Snapshot.
unsafe fn owned(raw: HANDLE) -> Option<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

pub fn process_creation(handle: &OwnedHandle) -> Option<u64> {
    identity_and_ticks(handle).map(|(born, _)| born)
}

pub fn thread_creation(handle: &OwnedHandle) -> Option<u64> {
    let mut start = FILETIME::default();
    let mut rest = [FILETIME::default(); 3];
    (unsafe {
        GetThreadTimes(
            handle.as_raw_handle(),
            &mut start,
            &mut rest[0],
            &mut rest[1],
            &mut rest[2],
        )
    } != 0)
        .then(|| ticks(start))
}

pub fn process_ended(entry: &Entry) -> bool {
    unsafe {
        let Some(p) = owned(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            entry.pid,
        )) else {
            return GetLastError() != ERROR_ACCESS_DENIED;
        };
        match WaitForSingleObject(p.as_raw_handle(), 0) {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => process_creation(&p).is_some_and(|born| born != entry.pid_born),
            _ => false,
        }
    }
}

pub fn write_ledger(dir: &Path, entries: &[Entry]) -> bool {
    if entries.len() > MAX_ENTRIES {
        return false;
    }
    let mut text = format!("{HEADER}\n");
    for e in entries {
        text.push_str(&format!(
            "{} {} {} {}\n",
            e.pid, e.pid_born, e.tid, e.tid_born
        ));
    }
    if text.len() > MAX_BYTES {
        return false;
    }
    // Not durable on purpose: a power cut ends the threads too.
    saqr::files::replace(&dir.join(LEDGER_FILE), text.as_bytes(), false).is_ok()
}

pub fn remove_ledger(dir: &Path) -> bool {
    match fs::remove_file(dir.join(LEDGER_FILE)) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

enum Load {
    Missing,
    Bad,
    Entries(Vec<Entry>),
}

fn load(path: &Path) -> Load {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Load::Missing,
        Err(_) => return Load::Bad,
    };
    if file
        .metadata()
        .map(|m| m.len() > MAX_BYTES as u64)
        .unwrap_or(true)
    {
        return Load::Bad;
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_BYTES
    {
        return Load::Bad;
    }
    match parse(&bytes) {
        Some(entries) => Load::Entries(entries),
        None => Load::Bad,
    }
}

fn number<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse(bytes: &[u8]) -> Option<Vec<Entry>> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let mut lines = text.split('\n');
    if lines.next()? != HEADER {
        return None;
    }
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut ids = HashMap::new();
    let mut total = 0usize;
    for line in lines {
        total += 1;
        if total > MAX_ENTRIES {
            return None;
        }
        let mut parts = line.split_ascii_whitespace();
        let pid = number::<u32>(parts.next()?)?;
        let pid_born = number::<u64>(parts.next()?)?;
        let tid = number::<u32>(parts.next()?)?;
        let tid_born = number::<u64>(parts.next()?)?;
        if parts.next().is_some() || pid == 0 || tid == 0 {
            return None;
        }
        let entry = Entry {
            pid,
            pid_born,
            tid,
            tid_born,
        };
        if !seen.insert(entry) {
            continue;
        }
        if ids.insert((entry.pid, entry.tid), entry).is_some() {
            return None;
        }
        entries.push(entry);
    }
    Some(entries)
}

enum Outcome {
    Restored,
    Gone,
    External,
    Denied,
}

impl Recovery {
    pub fn note(&self) -> Option<String> {
        if self.restored + self.denied == 0 {
            return None;
        }
        let mut s = format!("Recovered from a crash, {} changes undone", self.restored);
        if self.denied > 0 {
            s.push_str(&format!(", {} left to retry", self.denied));
        }
        Some(s)
    }
}

fn recover_entry(entry: &Entry) -> Outcome {
    unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            entry.pid,
        );
        let Some(p) = owned(raw) else {
            return if GetLastError() == ERROR_ACCESS_DENIED {
                Outcome::Denied
            } else {
                Outcome::Gone
            };
        };
        match WaitForSingleObject(p.as_raw_handle(), 0) {
            WAIT_OBJECT_0 => return Outcome::Gone,
            WAIT_TIMEOUT => {}
            _ => return Outcome::Denied,
        }
        match process_creation(&p) {
            Some(born) if born == entry.pid_born => {}
            Some(_) => return Outcome::Gone,
            None => return Outcome::Denied,
        }
        let raw_t = OpenThread(
            THREAD_QUERY_INFORMATION
                | THREAD_SET_INFORMATION
                | THREAD_QUERY_LIMITED_INFORMATION
                | THREAD_SET_LIMITED_INFORMATION
                | THREAD_SYNCHRONIZE,
            0,
            entry.tid,
        );
        let Some(t) = owned(raw_t) else {
            return if GetLastError() == ERROR_ACCESS_DENIED {
                Outcome::Denied
            } else {
                Outcome::Gone
            };
        };
        match WaitForSingleObject(t.as_raw_handle(), 0) {
            WAIT_OBJECT_0 => return Outcome::Gone,
            WAIT_TIMEOUT => {}
            _ => return Outcome::Denied,
        }
        if GetProcessIdOfThread(t.as_raw_handle()) != entry.pid {
            return Outcome::Gone;
        }
        match thread_creation(&t) {
            Some(born) if born == entry.tid_born => {}
            Some(_) => return Outcome::Gone,
            None => return Outcome::Denied,
        }
        match GetThreadPriority(t.as_raw_handle()) {
            THREAD_PRIORITY_BELOW_NORMAL => {}
            i32::MAX => return Outcome::Denied,
            _ => return Outcome::External,
        }
        if cores::placed_by_saqr(&cores::selected_sets(&t), &cores::efficiency_sets())
            && !cores::clear_sets(&t)
        {
            return Outcome::Denied;
        }
        if SetThreadPriority(t.as_raw_handle(), THREAD_PRIORITY_NORMAL) != 0 {
            Outcome::Restored
        } else {
            Outcome::Denied
        }
    }
}

pub fn recover(dir: &Path) -> Recovery {
    let path = dir.join(LEDGER_FILE);
    let bad = dir.join(BAD_LEDGER);
    let mut out = Recovery::default();
    let entries = match load(&path) {
        Load::Missing => return out,
        Load::Bad => {
            let _ = fs::remove_file(&bad);
            let _ = fs::rename(&path, &bad);
            return out;
        }
        Load::Entries(entries) => entries,
    };
    for entry in entries {
        match recover_entry(&entry) {
            Outcome::Restored => out.restored += 1,
            Outcome::Gone => out.gone += 1,
            Outcome::External => out.external += 1,
            Outcome::Denied => {
                out.denied += 1;
                out.denied_entries.push(entry);
            }
        }
    }
    if out.denied_entries.is_empty() {
        let _ = remove_ledger(dir);
    } else {
        let _ = write_ledger(dir, &out.denied_entries);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        sync::mpsc,
        time::Duration,
    };

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "saqr-recovery-{}-{}-{}",
            std::process::id(),
            tag,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn priority_of(t: &OwnedHandle) -> i32 {
        unsafe { GetThreadPriority(t.as_raw_handle()) }
    }

    fn set_priority(t: &OwnedHandle, level: i32) -> bool {
        unsafe { SetThreadPriority(t.as_raw_handle(), level) != 0 }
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

    fn process_identity() -> (u32, u64) {
        let pid = std::process::id();
        let p = unsafe {
            owned(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            ))
            .unwrap()
        };
        (pid, process_creation(&p).unwrap())
    }

    struct Parked {
        tid: u32,
        thread: OwnedHandle,
        release: Option<mpsc::Sender<()>>,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl Parked {
        fn new() -> Self {
            let (tid_tx, tid_rx) = mpsc::channel();
            let (release, wait) = mpsc::channel::<()>();
            let join = std::thread::spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                tid_tx.send(tid).unwrap();
                let _ = wait.recv();
            });
            let tid = tid_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let thread = open_thread(tid);
            Self {
                tid,
                thread,
                release: Some(release),
                join: Some(join),
            }
        }
    }

    impl Drop for Parked {
        fn drop(&mut self) {
            drop(self.release.take());
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    #[test]
    fn ledger_round_trip() {
        let dir = temp_dir("roundtrip");
        let entries = vec![
            Entry {
                pid: 42,
                pid_born: 133_000_000_000_000_001,
                tid: 7,
                tid_born: 133_000_000_000_000_002,
            },
            Entry {
                pid: u32::MAX,
                pid_born: u64::MAX,
                tid: u32::MAX,
                tid_born: 5,
            },
        ];
        assert!(write_ledger(&dir, &entries));
        let path = dir.join(LEDGER_FILE);
        let text = fs::read_to_string(&path).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some(HEADER));
        assert_eq!(
            lines.next(),
            Some("42 133000000000000001 7 133000000000000002")
        );
        assert_eq!(
            lines.next(),
            Some("4294967295 18446744073709551615 4294967295 5")
        );
        match load(&path) {
            Load::Entries(loaded) => assert_eq!(loaded, entries),
            _ => panic!("expected entries"),
        }
        fs::write(dir.join("saqr-lowered.txt.tmp"), b"leftover").unwrap();
        assert!(write_ledger(&dir, &entries));
        assert!(!dir.join("saqr-lowered.txt.tmp").exists());
        assert!(remove_ledger(&dir));
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_ledger_is_moved_aside() {
        let dir = temp_dir("corrupt");
        let path = dir.join(LEDGER_FILE);
        fs::write(&path, b"not a ledger\n").unwrap();
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 0, 0, 0));
        assert!(!path.exists());
        let bad = dir.join(BAD_LEDGER);
        assert_eq!(fs::read(&bad).unwrap(), b"not a ledger\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn oversized_ledger_is_moved_aside() {
        let dir = temp_dir("oversized");
        let path = dir.join(LEDGER_FILE);
        fs::write(&path, vec![b'1'; MAX_BYTES + 1]).unwrap();
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 0, 0, 0));
        assert!(!path.exists());
        let bad = dir.join(BAD_LEDGER);
        assert_eq!(fs::metadata(&bad).unwrap().len(), MAX_BYTES as u64 + 1);
        fs::remove_file(&bad).unwrap();

        let mut text = format!("{HEADER}\n");
        for tid in 1..=MAX_ENTRIES + 1 {
            text.push_str(&format!("1 2 {tid} 4\n"));
        }
        assert!(text.len() < MAX_BYTES);
        fs::write(&path, text).unwrap();
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 0, 0, 0));
        assert!(!path.exists());
        assert!(bad.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn duplicate_entries_are_deduplicated_and_conflicting_ones_rejected() {
        let duplicate = format!("{HEADER}\n10 20 30 40\n10 20 30 40\n");
        assert_eq!(
            parse(duplicate.as_bytes()),
            Some(vec![Entry {
                pid: 10,
                pid_born: 20,
                tid: 30,
                tid_born: 40,
            }])
        );
        let conflicting = format!("{HEADER}\n10 20 30 40\n10 21 30 40\n");
        assert_eq!(parse(conflicting.as_bytes()), None);
    }

    #[test]
    fn truncated_input_is_corrupt() {
        assert_eq!(parse(HEADER.as_bytes()), None);
        let missing_newline = format!("{HEADER}\n1 2 3 4");
        assert_eq!(parse(missing_newline.as_bytes()), None);
        let partial_line = format!("{HEADER}\n1 2");
        assert_eq!(parse(partial_line.as_bytes()), None);
        let short_line = format!("{HEADER}\n1 2\n");
        assert_eq!(parse(short_line.as_bytes()), None);
        let missing_header_newline = format!("{HEADER}\n1 2 3 4\n5 6");
        assert_eq!(parse(missing_header_newline.as_bytes()), None);

        let dir = temp_dir("truncated");
        fs::write(dir.join(LEDGER_FILE), missing_newline).unwrap();
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 0, 0, 0));
        assert!(!dir.join(LEDGER_FILE).exists());
        assert!(dir.join(BAD_LEDGER).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recovery_restores_real_lowered_thread() {
        let dir = temp_dir("real");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap(),
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_BELOW_NORMAL));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (1, 0, 0, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_NORMAL);
        assert!(!dir.join(LEDGER_FILE).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recovery_clears_efficiency_cpu_sets() {
        let efficiency = cores::efficiency_sets();
        if efficiency.is_empty() {
            return;
        }
        let dir = temp_dir("efficiency-sets");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap(),
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_BELOW_NORMAL));
        assert!(cores::select_sets(&parked.thread, &efficiency));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (1, 0, 0, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_NORMAL);
        assert!(cores::selected_sets(&parked.thread).is_empty());
        assert!(!dir.join(LEDGER_FILE).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recovery_keeps_cpu_sets_with_non_efficiency_id() {
        let efficiency = cores::efficiency_sets();
        if efficiency.is_empty() {
            return;
        }
        let other = cores::all_sets()
            .into_iter()
            .find(|id| !efficiency.contains(id))
            .expect("non-efficiency CPU set");
        let selected = vec![efficiency[0], other];
        let dir = temp_dir("mixed-sets");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap(),
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_BELOW_NORMAL));
        assert!(cores::select_sets(&parked.thread, &selected));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (1, 0, 0, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_NORMAL);
        let mut kept = cores::selected_sets(&parked.thread);
        kept.sort_unstable();
        let mut wanted = selected;
        wanted.sort_unstable();
        assert_eq!(kept, wanted);
        assert!(!dir.join(LEDGER_FILE).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wrong_thread_creation_time_is_left_alone() {
        let dir = temp_dir("wrong-thread");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap() + 1,
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_BELOW_NORMAL));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 1, 0, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_BELOW_NORMAL);
        assert!(!dir.join(LEDGER_FILE).exists());
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_NORMAL));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wrong_process_creation_time_is_left_alone() {
        let dir = temp_dir("wrong-process");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born: pid_born + 1,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap(),
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_BELOW_NORMAL));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 1, 0, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_BELOW_NORMAL);
        assert!(!dir.join(LEDGER_FILE).exists());
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_NORMAL));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn externally_changed_priority_is_left_alone() {
        let dir = temp_dir("external");
        let parked = Parked::new();
        let (pid, pid_born) = process_identity();
        let entry = Entry {
            pid,
            pid_born,
            tid: parked.tid,
            tid_born: thread_creation(&parked.thread).unwrap(),
        };
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_ABOVE_NORMAL));
        assert!(write_ledger(&dir, &[entry]));
        let r = recover(&dir);
        assert_eq!((r.restored, r.gone, r.external, r.denied), (0, 0, 1, 0));
        assert_eq!(priority_of(&parked.thread), THREAD_PRIORITY_ABOVE_NORMAL);
        assert!(!dir.join(LEDGER_FILE).exists());
        assert!(set_priority(&parked.thread, THREAD_PRIORITY_NORMAL));
        fs::remove_dir_all(&dir).unwrap();
    }
}
