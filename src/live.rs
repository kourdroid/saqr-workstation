//! Live process table built from one `NtQuerySystemInformation` pass per refresh,
//! opening processes only for identities not resolved in the previous pass.

use std::collections::HashMap;
use std::collections::hash_map::Entry as CacheEntry;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

use crate::identity::{Id, Proc};

const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
const INITIAL_BUFFER_BYTES: usize = 256 * 1024;
const MAX_BUFFER_BYTES: usize = 64 * 1024 * 1024;
const MAX_QUERY_ATTEMPTS: usize = 8;
const MAX_IMAGE_NAME_CHARS: usize = 32_768;
const DENIED_RETRY: Duration = Duration::from_secs(60);
const MIN_ELAPSED_100NS: u128 = 2_500_000;
const MAX_ELAPSED_100NS: u128 = 100_000_000;

// ntdll!NtQuerySystemInformation: windows-sys 0.61 has no Wdk bindings for it.
#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        system_information_class: u32,
        system_information: *mut c_void,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

/// `UNICODE_STRING` as embedded at offset 0x38 of `SYSTEM_PROCESS_INFORMATION` on x64.
#[repr(C)]
struct UnicodeString {
    length: u16,
    _maximum_length: u16,
    buffer: *const u16,
}

/// Prefix of `SYSTEM_PROCESS_INFORMATION` through `SessionId` (0x68 bytes on x64),
/// from the Windows Driver Kit / `winternl.h` layout. Other fields are left unread.
#[repr(C)]
struct ProcessInfoPrefix {
    next_entry_offset: u32,
    _number_of_threads: u32,
    _working_set_private_size: i64,
    _hard_fault_count: u32,
    _number_of_threads_high_watermark: u32,
    _cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    _base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    _handle_count: u32,
    session_id: u32,
}

const PREFIX_SIZE: usize = std::mem::size_of::<ProcessInfoPrefix>();

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: Id,
    pub parent: u32,
    pub name: String,
    pub path: Option<Arc<str>>,
    pub cores: Option<f64>,
    pub session: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawProcess {
    pid: u32,
    parent: u32,
    session: u32,
    born: u64,
    cpu: u64,
    name_offset: usize,
    name_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathState {
    Known(Arc<str>),
    Denied { retry_at: Instant },
    Retry,
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Path(Arc<str>),
    Denied,
    Transient,
}

#[derive(Clone)]
struct Entry {
    path: PathState,
    cpu: u64,
    seen: u64,
}

#[derive(Clone, Default)]
struct SnapshotState {
    cache: HashMap<Id, Entry>,
    rows: Vec<Row>,
    spare: Vec<Row>,
    prev_tick: Option<Instant>,
    generation: u64,
}

#[derive(Default)]
pub struct Live {
    buf: Vec<u64>,
    state: SnapshotState,
    opened: u64,
}

impl Live {
    pub fn refresh(&mut self) -> io::Result<()> {
        let valid = query_process_buffer(&mut self.buf)?;
        // SAFETY: `valid` bytes of `self.buf` were filled by the kernel call above.
        let bytes = unsafe { std::slice::from_raw_parts(self.buf.as_ptr().cast::<u8>(), valid) };
        let now = Instant::now();
        let mut raw = parse_processes(bytes)?;
        raw.sort_unstable_by_key(|item| item.pid);
        raw.dedup_by_key(|item| item.pid);
        let opened = &mut self.opened;
        let mut resolve = |id: Id| {
            *opened += 1;
            resolve_image(id.pid, id.born)
        };
        merge_snapshot(&mut self.state, &raw, bytes, now, &mut resolve);
        Ok(())
    }

    pub fn rows(&self) -> &[Row] {
        &self.state.rows
    }

    pub fn procs(&self) -> Vec<Proc> {
        self.state
            .rows
            .iter()
            .map(|row| Proc {
                id: row.id,
                parent: row.parent,
                image: row.path.as_deref().map_or_else(String::new, str::to_owned),
            })
            .collect()
    }

    pub fn get(&self, pid: u32) -> Option<&Row> {
        self.state
            .rows
            .binary_search_by_key(&pid, |row| row.id.pid)
            .ok()
            .map(|index| &self.state.rows[index])
    }

    pub fn opened(&self) -> u64 {
        self.opened
    }
}

fn query_process_buffer(buf: &mut Vec<u64>) -> io::Result<usize> {
    if buf.is_empty() {
        buf.resize(INITIAL_BUFFER_BYTES / 8, 0);
    }
    let mut size = buf.len() * 8;
    for _ in 0..MAX_QUERY_ATTEMPTS {
        let mut needed: u32 = 0;
        // SAFETY: `buf` holds `size` writable bytes aligned to 8; `needed` is a valid out pointer.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION_CLASS,
                buf.as_mut_ptr().cast::<c_void>(),
                size as u32,
                &mut needed,
            )
        };
        if status >= 0 {
            let valid = (needed as usize).min(size);
            return if valid >= PREFIX_SIZE {
                Ok(valid)
            } else {
                Err(invalid("process snapshot shorter than one header"))
            };
        }
        if status != STATUS_INFO_LENGTH_MISMATCH {
            return Err(io::Error::other(format!(
                "NtQuerySystemInformation failed: 0x{:08X}",
                status as u32
            )));
        }
        let needed = needed as usize;
        if needed > MAX_BUFFER_BYTES {
            return Err(io::Error::other("process snapshot exceeds 64 MiB"));
        }
        let grown = needed
            .saturating_add(needed / 8)
            .saturating_add(64 * 1024)
            .max(size.saturating_mul(2));
        let next = grown.min(MAX_BUFFER_BYTES);
        if next <= size {
            return Err(io::Error::other("process snapshot size did not grow"));
        }
        let words = next.div_ceil(8);
        buf.resize(words, 0);
        size = words * 8;
    }
    Err(io::Error::other(
        "process snapshot size did not settle within 8 attempts",
    ))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn parse_processes(buf: &[u8]) -> io::Result<Vec<RawProcess>> {
    let len = buf.len();
    if len < PREFIX_SIZE {
        return Err(invalid("process snapshot shorter than one header"));
    }
    let base = buf.as_ptr() as usize;
    let mut out = Vec::new();
    let mut offset = 0usize;
    loop {
        // SAFETY: `offset <= len - PREFIX_SIZE`; read_unaligned accepts any alignment.
        let info = unsafe {
            std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<ProcessInfoPrefix>())
        };
        let next = info.next_entry_offset as usize;
        if next != 0 {
            if next < PREFIX_SIZE || !next.is_multiple_of(8) {
                return Err(invalid("misaligned or undersized next entry offset"));
            }
            if next > len - offset - PREFIX_SIZE {
                return Err(invalid("process entry extends past snapshot"));
            }
        }
        let name_bytes = info.image_name.length as usize;
        if !name_bytes.is_multiple_of(2) {
            return Err(invalid("odd image name length"));
        }
        let name_offset = if name_bytes == 0 {
            0
        } else {
            let pointer = info.image_name.buffer as usize;
            let relative = pointer
                .checked_sub(base)
                .ok_or_else(|| invalid("image name pointer precedes snapshot"))?;
            if !relative.is_multiple_of(2) {
                return Err(invalid("unaligned image name pointer"));
            }
            if relative > len || name_bytes > len - relative {
                return Err(invalid("image name extends past snapshot"));
            }
            relative
        };
        out.push(RawProcess {
            pid: info.unique_process_id as u32,
            parent: info.inherited_from_unique_process_id as u32,
            session: info.session_id,
            born: info.create_time.max(0) as u64,
            cpu: (info.kernel_time.max(0) as u64).saturating_add(info.user_time.max(0) as u64),
            name_offset,
            name_bytes,
        });
        if next == 0 {
            break;
        }
        offset += next;
    }
    Ok(out)
}

fn name_units<'a>(buf: &'a [u8], raw: &'a RawProcess) -> impl Iterator<Item = u16> + 'a {
    buf[raw.name_offset..raw.name_offset + raw.name_bytes]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
}

fn name_matches(existing: &str, buf: &[u8], raw: &RawProcess) -> bool {
    existing.encode_utf16().eq(name_units(buf, raw))
}

fn kernel_name(buf: &[u8], raw: &RawProcess) -> String {
    let units: Vec<u16> = name_units(buf, raw).collect();
    String::from_utf16_lossy(&units)
}

fn filetime_to_u64(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn creation_time(handle: HANDLE) -> Option<u64> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle` is a valid process handle with query access; out pointers are valid.
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    (ok != 0).then(|| filetime_to_u64(creation))
}

fn last_error_is_denied() -> bool {
    io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
}

fn resolve_image(pid: u32, born: u64) -> Outcome {
    // SAFETY: OpenProcess has no pointer preconditions.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return if last_error_is_denied() {
            Outcome::Denied
        } else {
            Outcome::Transient
        };
    }
    // SAFETY: `raw` is a non-null process handle returned by OpenProcess; ownership moves here.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if creation_time(handle.as_raw_handle()) != Some(born) {
        return Outcome::Transient;
    }
    let mut buf = vec![0u16; MAX_IMAGE_NAME_CHARS];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has `len` writable UTF-16 elements and `handle` is a valid process handle.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle.as_raw_handle(),
            PROCESS_NAME_WIN32,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if ok == 0 {
        return if last_error_is_denied() {
            Outcome::Denied
        } else {
            Outcome::Transient
        };
    }
    let len = (len as usize).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]);
    if text.is_empty() {
        Outcome::Transient
    } else {
        Outcome::Path(Arc::from(text))
    }
}

fn merge_snapshot(
    state: &mut SnapshotState,
    raw: &[RawProcess],
    buf: &[u8],
    now: Instant,
    resolve: &mut dyn FnMut(Id) -> Outcome,
) {
    state.generation = state.generation.wrapping_add(1);
    let generation = state.generation;
    let previous = state.prev_tick.replace(now);
    let elapsed_100ns = previous
        .and_then(|tick| now.checked_duration_since(tick))
        .map(|elapsed| elapsed.as_nanos() / 100);
    let elapsed_valid =
        elapsed_100ns.filter(|units| (MIN_ELAPSED_100NS..=MAX_ELAPSED_100NS).contains(units));

    let mut old_rows = std::mem::take(&mut state.rows);
    let mut next = std::mem::take(&mut state.spare);
    next.clear();
    next.reserve(raw.len());
    let mut old_index = 0usize;
    for item in raw {
        let id = Id {
            pid: item.pid,
            born: item.born,
        };
        while old_index < old_rows.len() && old_rows[old_index].id.pid < item.pid {
            old_index += 1;
        }
        let name = if old_index < old_rows.len() && old_rows[old_index].id.pid == item.pid {
            let old_row = &mut old_rows[old_index];
            old_index += 1;
            if name_matches(&old_row.name, buf, item) {
                std::mem::take(&mut old_row.name)
            } else {
                kernel_name(buf, item)
            }
        } else {
            kernel_name(buf, item)
        };

        let (fresh, entry) = match state.cache.entry(id) {
            CacheEntry::Occupied(slot) => (false, slot.into_mut()),
            CacheEntry::Vacant(slot) => (
                true,
                slot.insert(Entry {
                    path: PathState::Retry,
                    cpu: item.cpu,
                    seen: generation,
                }),
            ),
        };
        if item.pid == 0 || item.pid == 4 {
            entry.path = PathState::Absent;
        } else {
            let needs_lookup = match &entry.path {
                PathState::Known(_) | PathState::Absent => false,
                PathState::Retry => true,
                PathState::Denied { retry_at } => now >= *retry_at,
            };
            if needs_lookup {
                entry.path = match resolve(id) {
                    Outcome::Path(path) => PathState::Known(path),
                    Outcome::Denied => PathState::Denied {
                        retry_at: now + DENIED_RETRY,
                    },
                    Outcome::Transient => PathState::Retry,
                };
            }
        }
        let path = match &entry.path {
            PathState::Known(path) => Some(Arc::clone(path)),
            _ => None,
        };
        let cores = if fresh {
            None
        } else {
            elapsed_valid.and_then(|units| {
                item.cpu.checked_sub(entry.cpu).and_then(|delta| {
                    let value = delta as f64 / units as f64;
                    (value.is_finite() && value >= 0.0).then_some(value)
                })
            })
        };
        entry.cpu = item.cpu;
        entry.seen = generation;
        next.push(Row {
            id,
            parent: item.parent,
            name,
            path,
            cores,
            session: item.session,
        });
    }
    state.cache.retain(|_, entry| entry.seen == generation);
    state.rows = next;
    state.spare = old_rows;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn next_entry_must_fit_a_whole_header() {
        let mut words = [0u64; PREFIX_SIZE / 8 + 2];
        words[0] = PREFIX_SIZE as u64;
        // SAFETY: the array is initialised and lives for the whole borrow.
        let bytes =
            unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 8) };
        assert!(parse_processes(bytes).is_err());
        assert!(parse_processes(&bytes[..PREFIX_SIZE]).is_err());
    }
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;
    use std::sync::MutexGuard;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessHandleCount, HIGH_PRIORITY_CLASS,
    };

    const OFF_NEXT: usize = 0x00;
    const OFF_CREATE: usize = 0x20;
    const OFF_USER: usize = 0x28;
    const OFF_KERNEL: usize = 0x30;
    const OFF_NAME_LEN: usize = 0x38;
    const OFF_NAME_MAX: usize = 0x3A;
    const OFF_NAME_PTR: usize = 0x40;
    const OFF_BASE_PRIORITY: usize = 0x48;
    const OFF_PID: usize = 0x50;
    const OFF_PARENT: usize = 0x58;
    const OFF_SESSION: usize = 0x64;

    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[derive(Clone, Default)]
    struct Spec {
        pid: u32,
        parent: u32,
        session: u32,
        born: i64,
        user: i64,
        kernel: i64,
        name: Vec<u16>,
    }

    impl Spec {
        fn new(pid: u32, name: &str) -> Self {
            Spec {
                pid,
                name: name.encode_utf16().collect(),
                ..Spec::default()
            }
        }

        fn with_born(mut self, born: i64) -> Self {
            self.born = born;
            self
        }

        fn with_parent(mut self, parent: u32) -> Self {
            self.parent = parent;
            self
        }

        fn with_session(mut self, session: u32) -> Self {
            self.session = session;
            self
        }

        fn with_cpu(mut self, user: i64, kernel: i64) -> Self {
            self.user = user;
            self.kernel = kernel;
            self
        }
    }

    fn sample(pid: u32, born: i64, cpu: i64) -> Spec {
        Spec {
            pid,
            parent: 1,
            session: 0,
            born,
            user: 0,
            kernel: cpu,
            name: "p.exe".encode_utf16().collect(),
        }
    }

    fn put_u16(buf: &mut [u8], at: usize, value: u16) {
        buf[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(buf: &mut [u8], at: usize, value: u32) {
        buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(buf: &mut [u8], at: usize, value: u64) {
        buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn put_i64(buf: &mut [u8], at: usize, value: i64) {
        buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn build_snapshot_padded(specs: &[Spec], pad: usize) -> Vec<u8> {
        let mut layout = Vec::with_capacity(specs.len());
        let mut offset = pad;
        for spec in specs {
            let entry_size = (PREFIX_SIZE + spec.name.len() * 2).next_multiple_of(8);
            layout.push((offset, entry_size));
            offset += entry_size;
        }
        let mut buf = vec![0u8; offset];
        let base = buf.as_ptr() as usize;
        for (index, spec) in specs.iter().enumerate() {
            let (start, entry_size) = layout[index];
            let next = if index + 1 < specs.len() {
                entry_size as u32
            } else {
                0
            };
            put_u32(&mut buf, start + OFF_NEXT, next);
            put_i64(&mut buf, start + OFF_CREATE, spec.born);
            put_i64(&mut buf, start + OFF_USER, spec.user);
            put_i64(&mut buf, start + OFF_KERNEL, spec.kernel);
            let name_offset = start + PREFIX_SIZE;
            let name_bytes = (spec.name.len() * 2) as u16;
            put_u16(&mut buf, start + OFF_NAME_LEN, name_bytes);
            put_u16(&mut buf, start + OFF_NAME_MAX, name_bytes);
            let name_address = if spec.name.is_empty() {
                0
            } else {
                (base + name_offset) as u64
            };
            put_u64(&mut buf, start + OFF_NAME_PTR, name_address);
            put_u32(&mut buf, start + OFF_BASE_PRIORITY, 8);
            put_u64(&mut buf, start + OFF_PID, spec.pid as u64);
            put_u64(&mut buf, start + OFF_PARENT, spec.parent as u64);
            put_u32(&mut buf, start + OFF_SESSION, spec.session);
            for (unit_index, unit) in spec.name.iter().enumerate() {
                put_u16(&mut buf, name_offset + unit_index * 2, *unit);
            }
        }
        buf
    }

    fn build_snapshot(specs: &[Spec]) -> Vec<u8> {
        build_snapshot_padded(specs, 0)
    }

    fn outcome_path(text: &str) -> Outcome {
        Outcome::Path(Arc::from(text))
    }

    struct Resolver {
        calls: Vec<Id>,
        reply: Outcome,
    }

    impl Resolver {
        fn new(reply: Outcome) -> Self {
            Self {
                calls: Vec::new(),
                reply,
            }
        }

        fn resolve(&mut self, id: Id) -> Outcome {
            self.calls.push(id);
            self.reply.clone()
        }
    }

    fn play(
        state: &mut SnapshotState,
        specs: &[Spec],
        now: Instant,
        resolver: &mut Resolver,
    ) -> Vec<Row> {
        let buf = build_snapshot(specs);
        let raw = parse_processes(&buf).expect("synthetic snapshot");
        merge_snapshot(state, &raw, &buf, now, &mut |id| resolver.resolve(id));
        state.rows.clone()
    }

    fn assert_close(actual: Option<f64>, expected: f64) {
        let value = actual.expect("cores present");
        assert!(
            (value - expected).abs() < 1e-9,
            "cores {value} != {expected}"
        );
    }

    #[test]
    fn process_info_prefix_matches_x64_layout() {
        #[cfg(target_pointer_width = "64")]
        {
            use std::mem::{offset_of, size_of};
            assert_eq!(size_of::<ProcessInfoPrefix>(), 0x68);
            assert_eq!(size_of::<UnicodeString>(), 0x10);
            assert_eq!(offset_of!(ProcessInfoPrefix, next_entry_offset), OFF_NEXT);
            assert_eq!(offset_of!(ProcessInfoPrefix, _number_of_threads), 0x04);
            assert_eq!(
                offset_of!(ProcessInfoPrefix, _working_set_private_size),
                0x08
            );
            assert_eq!(offset_of!(ProcessInfoPrefix, _hard_fault_count), 0x10);
            assert_eq!(
                offset_of!(ProcessInfoPrefix, _number_of_threads_high_watermark),
                0x14
            );
            assert_eq!(offset_of!(ProcessInfoPrefix, _cycle_time), 0x18);
            assert_eq!(offset_of!(ProcessInfoPrefix, create_time), OFF_CREATE);
            assert_eq!(offset_of!(ProcessInfoPrefix, user_time), OFF_USER);
            assert_eq!(offset_of!(ProcessInfoPrefix, kernel_time), OFF_KERNEL);
            assert_eq!(offset_of!(ProcessInfoPrefix, image_name), OFF_NAME_LEN);
            assert_eq!(offset_of!(UnicodeString, length), 0x00);
            assert_eq!(offset_of!(UnicodeString, _maximum_length), 0x02);
            assert_eq!(offset_of!(UnicodeString, buffer), 0x08);
            assert_eq!(
                offset_of!(ProcessInfoPrefix, _base_priority),
                OFF_BASE_PRIORITY
            );
            assert_eq!(offset_of!(ProcessInfoPrefix, unique_process_id), OFF_PID);
            assert_eq!(
                offset_of!(ProcessInfoPrefix, inherited_from_unique_process_id),
                OFF_PARENT
            );
            assert_eq!(offset_of!(ProcessInfoPrefix, _handle_count), 0x60);
            assert_eq!(offset_of!(ProcessInfoPrefix, session_id), OFF_SESSION);
        }
    }

    #[test]
    fn parses_handmade_snapshot_entries() {
        let specs = [
            Spec::new(0, ""),
            Spec::new(4, "System"),
            Spec::new(1234, "wéird-名字.exe")
                .with_parent(4)
                .with_session(2)
                .with_born(133_000_000_000_000_000)
                .with_cpu(111, 222),
            Spec::new(987_654, "tail.exe")
                .with_parent(1234)
                .with_session(1)
                .with_born(42)
                .with_cpu(-7, 10),
        ];
        let buf = build_snapshot(&specs);
        let raw = parse_processes(&buf).expect("valid snapshot");
        assert_eq!(raw.len(), 4);
        assert_eq!(
            raw[0],
            RawProcess {
                pid: 0,
                parent: 0,
                session: 0,
                born: 0,
                cpu: 0,
                name_offset: 0,
                name_bytes: 0,
            }
        );
        assert_eq!(raw[1].pid, 4);
        assert_eq!(raw[1].parent, 0);
        assert_eq!(raw[1].born, 0);
        assert_eq!(raw[1].cpu, 0);
        assert_eq!(kernel_name(&buf, &raw[1]), "System");
        assert_eq!(raw[2].pid, 1234);
        assert_eq!(raw[2].parent, 4);
        assert_eq!(raw[2].session, 2);
        assert_eq!(raw[2].born, 133_000_000_000_000_000);
        assert_eq!(raw[2].cpu, 333);
        assert_eq!(kernel_name(&buf, &raw[2]), "wéird-名字.exe");
        assert!(name_matches("wéird-名字.exe", &buf, &raw[2]));
        assert!(!name_matches("wéird-名字", &buf, &raw[2]));
        assert!(!name_matches("wéird-名字.exe2", &buf, &raw[2]));
        assert_eq!(raw[3].pid, 987_654);
        assert_eq!(raw[3].parent, 1234);
        assert_eq!(raw[3].session, 1);
        assert_eq!(raw[3].born, 42);
        assert_eq!(raw[3].cpu, 10);
        assert_eq!(kernel_name(&buf, &raw[3]), "tail.exe");
    }

    #[test]
    fn parses_snapshot_at_unaligned_base() {
        let specs = [
            Spec::new(7, "alpha.exe").with_born(70),
            Spec::new(8, "beta.exe").with_born(80),
        ];
        for pad in [1usize, 3, 5] {
            let buf = build_snapshot_padded(&specs, pad);
            let slice = &buf[pad..];
            assert_eq!(
                (slice.as_ptr() as usize - buf.as_ptr() as usize) % 8,
                pad % 8
            );
            let raw = parse_processes(slice).expect("unaligned snapshot");
            assert_eq!(raw.len(), 2);
            assert_eq!(kernel_name(slice, &raw[0]), "alpha.exe");
            assert_eq!(kernel_name(slice, &raw[1]), "beta.exe");
        }
    }

    #[test]
    fn parser_rejects_malformed_snapshots() {
        let specs = [
            Spec::new(10, "one.exe").with_born(100),
            Spec::new(20, "two.exe").with_born(200),
        ];
        let good = build_snapshot(&specs);
        assert!(parse_processes(&[]).is_err());
        assert!(parse_processes(&good[..PREFIX_SIZE - 1]).is_err());
        for cut in 0..good.len() {
            let parsed = parse_processes(&good[..cut]);
            if cut < PREFIX_SIZE {
                assert!(parsed.is_err(), "cut {cut}");
            }
        }

        let total = good.len();
        let next = u32::from_le_bytes(good[OFF_NEXT..OFF_NEXT + 4].try_into().unwrap());
        let fresh = || build_snapshot(&specs);

        let mut bad = fresh();
        put_u16(&mut bad, OFF_NAME_LEN, 5);
        assert!(parse_processes(&bad).is_err(), "odd name length");

        let mut bad = fresh();
        let base = bad.as_ptr() as usize;
        put_u64(&mut bad, OFF_NAME_PTR, base.wrapping_sub(2) as u64);
        assert!(parse_processes(&bad).is_err(), "pointer before buffer");

        let mut bad = fresh();
        let base = bad.as_ptr() as usize;
        put_u64(&mut bad, OFF_NAME_PTR, (base + total) as u64);
        assert!(parse_processes(&bad).is_err(), "pointer after buffer");

        let mut bad = fresh();
        let base = bad.as_ptr() as usize;
        put_u64(&mut bad, OFF_NAME_PTR, (base + total - 4) as u64);
        assert!(parse_processes(&bad).is_err(), "name overruns buffer");

        let mut bad = fresh();
        let base = bad.as_ptr() as usize;
        put_u64(&mut bad, OFF_NAME_PTR, (base + PREFIX_SIZE + 1) as u64);
        assert!(parse_processes(&bad).is_err(), "odd name pointer");

        let mut bad = fresh();
        put_u32(&mut bad, OFF_NEXT, 4);
        assert!(
            parse_processes(&bad).is_err(),
            "next offset below header size"
        );

        let mut bad = fresh();
        put_u32(&mut bad, OFF_NEXT, next + 4);
        assert!(parse_processes(&bad).is_err(), "misaligned next offset");

        let mut bad = fresh();
        put_u32(&mut bad, OFF_NEXT, (total + 8) as u32);
        assert!(parse_processes(&bad).is_err(), "next offset past buffer");

        let mut bad = fresh();
        put_u32(&mut bad, OFF_NEXT, u32::MAX);
        assert!(parse_processes(&bad).is_err(), "huge next offset");

        let mut bad = fresh();
        put_u32(&mut bad, next as usize + OFF_NEXT, 8);
        assert!(parse_processes(&bad).is_err(), "last entry next too small");

        let mut bad = fresh();
        let base = bad.as_ptr() as usize;
        put_u16(&mut bad, next as usize + OFF_NAME_LEN, 14);
        put_u64(
            &mut bad,
            next as usize + OFF_NAME_PTR,
            (base + total - 2) as u64,
        );
        assert!(parse_processes(&bad).is_err(), "second name overruns");

        let mut bad = fresh();
        put_u16(&mut bad, OFF_NAME_LEN, 0);
        let parsed = parse_processes(&bad).expect("zero name length");
        assert_eq!(parsed[0].name_bytes, 0);
        assert_eq!(kernel_name(&bad, &parsed[1]), "two.exe");

        let mut bad = fresh();
        put_u16(&mut bad, OFF_NAME_LEN, 0);
        put_u64(&mut bad, OFF_NAME_PTR, 1);
        let parsed = parse_processes(&bad).expect("zero length ignores pointer");
        assert_eq!(parsed[0].name_bytes, 0);
        assert_eq!(kernel_name(&bad, &parsed[1]), "two.exe");
    }

    #[test]
    fn parser_never_panics_on_corrupted_or_random_buffers() {
        let base_specs = [
            Spec::new(1, "a.exe").with_born(10),
            Spec::new(2, "longer-name-名字.exe")
                .with_born(20)
                .with_parent(1),
            Spec::new(3, "").with_born(30),
        ];
        let base = build_snapshot(&base_specs);
        let mut seed = 0x243F_6A88_85A3_08D3_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        for _ in 0..4000 {
            let mut candidate = base.clone();
            let mutations = 1 + (next() % 4) as usize;
            for _ in 0..mutations {
                if candidate.is_empty() {
                    break;
                }
                match next() % 4 {
                    0 => {
                        let index = (next() as usize) % candidate.len();
                        candidate[index] ^= (next() & 0xFF) as u8;
                    }
                    1 => {
                        let slots = candidate.len() / 4;
                        if slots > 0 {
                            let index = ((next() as usize) % slots) * 4;
                            candidate[index..index + 4].copy_from_slice(&next().to_le_bytes());
                        }
                    }
                    2 => {
                        let slots = candidate.len() / 8;
                        if slots > 0 {
                            let index = ((next() as usize) % slots) * 8;
                            let value = ((next() as u64) << 32) | next() as u64;
                            candidate[index..index + 8].copy_from_slice(&value.to_le_bytes());
                        }
                    }
                    _ => {
                        let cut = (next() as usize) % (candidate.len() + 1);
                        candidate.truncate(cut);
                    }
                }
            }
            let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parse_processes(&candidate)
            }))
            .expect("parser panicked on corrupted buffer");
            if let Ok(entries) = parsed {
                for entry in entries {
                    assert!(entry.name_offset + entry.name_bytes <= candidate.len());
                    let _ = kernel_name(&candidate, &entry);
                }
            }
        }
        for len in 0..64usize {
            let garbage: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parse_processes(&garbage)
            }));
            assert!(parsed.is_ok(), "parser panicked on {len} garbage bytes");
        }
    }

    #[test]
    fn reused_pid_gets_new_path_and_no_old_cpu_baseline() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let old = Id {
            pid: 100,
            born: 1_000,
        };
        let new = Id {
            pid: 100,
            born: 2_000,
        };
        let mut calls = Vec::new();
        {
            let mut resolver = |id: Id| {
                calls.push(id);
                if id == old {
                    outcome_path(r"C:\old.exe")
                } else {
                    outcome_path(r"C:\new.exe")
                }
            };
            let buf = build_snapshot(&[sample(100, 1_000, 1_000_000)]);
            let raw = parse_processes(&buf).unwrap();
            merge_snapshot(&mut state, &raw, &buf, t0, &mut resolver);
        }
        let first = state.rows[0].clone();
        assert_eq!(first.id, old);
        assert_eq!(first.name, "p.exe");
        assert_eq!(first.parent, 1);
        assert_eq!(first.path.as_deref(), Some(r"C:\old.exe"));
        assert_eq!(first.cores, None);
        assert_eq!(calls, [old]);

        let t1 = t0 + Duration::from_secs(1);
        {
            let mut resolver = |_id: Id| -> Outcome { panic!("known id must not open") };
            let buf = build_snapshot(&[sample(100, 1_000, 5_000_000)]);
            let raw = parse_processes(&buf).unwrap();
            merge_snapshot(&mut state, &raw, &buf, t1, &mut resolver);
        }
        assert_eq!(state.rows[0].id, old);
        assert_eq!(state.rows[0].path.as_deref(), Some(r"C:\old.exe"));
        assert_close(state.rows[0].cores, 0.4);

        let t2 = t1 + Duration::from_secs(1);
        {
            let mut resolver = |id: Id| {
                calls.push(id);
                outcome_path(r"C:\new.exe")
            };
            let buf = build_snapshot(&[sample(100, 2_000, 10)]);
            let raw = parse_processes(&buf).unwrap();
            merge_snapshot(&mut state, &raw, &buf, t2, &mut resolver);
        }
        let reused = &state.rows[0];
        assert_eq!(reused.id, new);
        assert_eq!(reused.path.as_deref(), Some(r"C:\new.exe"));
        assert_eq!(reused.cores, None);
        assert_eq!(calls, [old, new]);
        assert_eq!(state.cache.len(), 1);
        assert!(state.cache.contains_key(&new));
        assert!(!state.cache.contains_key(&old));
    }

    #[test]
    fn vanished_id_is_evicted_and_returns_fresh() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let a = Id {
            pid: 70,
            born: 7_000,
        };
        let mut r = Resolver::new(outcome_path(r"C:\a.exe"));
        let rows = play(&mut state, &[sample(70, 7_000, 1_000_000)], t0, &mut r);
        assert_eq!(rows[0].id, a);
        assert!(state.cache.contains_key(&a));

        let rows = play(
            &mut state,
            &[sample(71, 7_100, 0)],
            t0 + Duration::from_secs(1),
            &mut r,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id.pid, 71);
        assert!(!state.cache.contains_key(&a));
        assert_eq!(state.cache.len(), 1);

        let rows = play(
            &mut state,
            &[sample(70, 7_000, 9_000_000)],
            t0 + Duration::from_secs(2),
            &mut r,
        );
        assert_eq!(rows[0].id, a);
        assert_eq!(rows[0].cores, None);
        assert_eq!(
            r.calls,
            [
                a,
                Id {
                    pid: 71,
                    born: 7_100
                },
                a
            ]
        );
    }

    #[test]
    fn cores_require_valid_interval_and_same_identity() {
        let mut t = Instant::now();
        let mut state = SnapshotState::default();
        let mut r = Resolver::new(outcome_path(r"C:\p.exe"));
        let rows = play(&mut state, &[sample(10, 100, 1_000_000)], t, &mut r);
        assert_eq!(rows[0].cores, None);

        t += Duration::from_micros(249_999);
        let rows = play(&mut state, &[sample(10, 100, 2_000_000)], t, &mut r);
        assert_eq!(rows[0].cores, None);

        t += Duration::from_micros(250_000);
        let rows = play(&mut state, &[sample(10, 100, 4_500_000)], t, &mut r);
        assert_close(rows[0].cores, 1.0);

        t += Duration::from_secs(10);
        let rows = play(&mut state, &[sample(10, 100, 24_500_000)], t, &mut r);
        assert_close(rows[0].cores, 0.2);

        t += Duration::from_millis(10_001);
        let rows = play(&mut state, &[sample(10, 100, 34_500_000)], t, &mut r);
        assert_eq!(rows[0].cores, None);

        t += Duration::from_secs(1);
        let rows = play(&mut state, &[sample(10, 100, 44_500_000)], t, &mut r);
        assert_close(rows[0].cores, 1.0);

        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        play(&mut state, &[sample(20, 200, 5_000_000)], t0, &mut r);
        let rows = play(
            &mut state,
            &[sample(20, 200, 4_000_000)],
            t0 + Duration::from_secs(1),
            &mut r,
        );
        assert_eq!(rows[0].cores, None);
        let rows = play(
            &mut state,
            &[sample(20, 200, 5_000_000)],
            t0 + Duration::from_secs(2),
            &mut r,
        );
        assert_close(rows[0].cores, 0.1);
        let rows = play(
            &mut state,
            &[sample(20, 200, 5_000_000)],
            t0 + Duration::from_secs(3),
            &mut r,
        );
        assert_eq!(rows[0].cores, Some(0.0));
        let rows = play(
            &mut state,
            &[sample(20, 201, 6_000_000)],
            t0 + Duration::from_secs(4),
            &mut r,
        );
        assert_eq!(rows[0].id.born, 201);
        assert_eq!(rows[0].cores, None);
    }

    #[test]
    fn denied_paths_retry_at_most_once_per_minute() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let id = Id {
            pid: 50,
            born: 5_000,
        };
        let mut r = Resolver::new(Outcome::Denied);
        let rows = play(&mut state, &[sample(50, 5_000, 0)], t0, &mut r);
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls, [id]);

        let rows = play(
            &mut state,
            &[sample(50, 5_000, 100)],
            t0 + Duration::from_secs(59),
            &mut r,
        );
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls.len(), 1);

        let rows = play(
            &mut state,
            &[sample(50, 5_000, 200)],
            t0 + Duration::from_secs(60),
            &mut r,
        );
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls.len(), 2);

        let rows = play(
            &mut state,
            &[sample(50, 5_000, 300)],
            t0 + Duration::from_secs(119),
            &mut r,
        );
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls.len(), 2);

        r.reply = outcome_path(r"C:\allowed.exe");
        let rows = play(
            &mut state,
            &[sample(50, 5_000, 400)],
            t0 + Duration::from_secs(120),
            &mut r,
        );
        assert_eq!(rows[0].path.as_deref(), Some(r"C:\allowed.exe"));
        assert_eq!(r.calls.len(), 3);

        let rows = play(
            &mut state,
            &[sample(50, 5_000, 500)],
            t0 + Duration::from_secs(600),
            &mut r,
        );
        assert_eq!(rows[0].path.as_deref(), Some(r"C:\allowed.exe"));
        assert_eq!(r.calls.len(), 3);
    }

    #[test]
    fn transient_path_failures_retry_next_refresh() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let id = Id {
            pid: 60,
            born: 6_000,
        };
        let mut r = Resolver::new(Outcome::Transient);
        let rows = play(&mut state, &[sample(60, 6_000, 0)], t0, &mut r);
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls, [id]);

        let rows = play(
            &mut state,
            &[sample(60, 6_000, 0)],
            t0 + Duration::from_millis(10),
            &mut r,
        );
        assert_eq!(rows[0].path, None);
        assert_eq!(r.calls.len(), 2);

        r.reply = outcome_path(r"C:\x.exe");
        let rows = play(
            &mut state,
            &[sample(60, 6_000, 0)],
            t0 + Duration::from_millis(20),
            &mut r,
        );
        assert_eq!(rows[0].path.as_deref(), Some(r"C:\x.exe"));
        assert_eq!(r.calls.len(), 3);

        let rows = play(
            &mut state,
            &[sample(60, 6_000, 0)],
            t0 + Duration::from_millis(30),
            &mut r,
        );
        assert_eq!(rows[0].path.as_deref(), Some(r"C:\x.exe"));
        assert_eq!(r.calls.len(), 3);
    }

    #[test]
    fn pid_zero_and_four_are_never_opened() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let mut r = Resolver::new(outcome_path(r"C:\bogus.exe"));
        let specs = [sample(0, 0, 0), sample(4, 4, 0), sample(8, 800, 0)];
        let rows = play(&mut state, &specs, t0, &mut r);
        assert_eq!(r.calls, [Id { pid: 8, born: 800 }]);
        assert_eq!(rows[0].path, None);
        assert_eq!(rows[1].path, None);
        assert_eq!(rows[2].path.as_deref(), Some(r"C:\bogus.exe"));

        let rows = play(&mut state, &specs, t0 + Duration::from_secs(3600), &mut r);
        assert_eq!(r.calls.len(), 1);
        assert_eq!(rows[0].path, None);
        assert_eq!(rows[1].path, None);
    }

    #[test]
    fn steady_refresh_reuses_name_buffer_and_path_arc() {
        let t0 = Instant::now();
        let mut state = SnapshotState::default();
        let mut r = Resolver::new(outcome_path(r"C:\p.exe"));
        play(&mut state, &[sample(30, 300, 1_000)], t0, &mut r);
        let name_pointer = state.rows[0].name.as_ptr();
        let name_capacity = state.rows[0].name.capacity();
        let path_arc = Arc::clone(state.rows[0].path.as_ref().expect("path"));

        let rows = play(
            &mut state,
            &[sample(30, 300, 2_000)],
            t0 + Duration::from_secs(1),
            &mut r,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(state.rows[0].name.as_ptr(), name_pointer);
        assert_eq!(state.rows[0].name.capacity(), name_capacity);
        assert!(Arc::ptr_eq(
            &path_arc,
            state.rows[0].path.as_ref().expect("path")
        ));
        assert_eq!(r.calls.len(), 1);

        let mut renamed = sample(30, 300, 3_000);
        renamed.name = "q.exe".encode_utf16().collect();
        let rows = play(&mut state, &[renamed], t0 + Duration::from_secs(2), &mut r);
        assert_eq!(rows[0].name, "q.exe");
        assert_eq!(rows[0].path.as_deref(), Some(r"C:\p.exe"));
    }

    fn creation_time_of(pid: u32) -> u64 {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        assert!(
            !raw.is_null(),
            "OpenProcess({pid}) failed: {}",
            io::Error::last_os_error()
        );
        // SAFETY: non-null handle from OpenProcess is owned here.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        creation_time(handle.as_raw_handle()).expect("GetProcessTimes")
    }

    fn handle_count() -> u32 {
        let mut count = 0u32;
        // SAFETY: GetCurrentProcess returns a pseudo handle and `count` is valid.
        let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
        assert_ne!(ok, 0);
        count
    }

    struct ChildGuard(Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn spawn_spinner() -> ChildGuard {
        let exe = std::env::current_exe().expect("current test executable");
        let child = Command::new(exe)
            .args([
                "--exact",
                "live::tests::child_spin_entry",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("SAQR_LIVE_SPIN", "1")
            .creation_flags(HIGH_PRIORITY_CLASS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child test process");
        ChildGuard(child)
    }

    #[test]
    #[ignore]
    fn child_spin_entry() {
        if std::env::var_os("SAQR_LIVE_SPIN").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            std::hint::spin_loop();
        }
    }

    #[test]
    fn born_matches_get_process_times_for_current_process() {
        let _guard = serial();
        let mut live = Live::default();
        live.refresh().expect("refresh");
        let me = std::process::id();
        let row = live.get(me).expect("current process row");
        assert_eq!(row.id.pid, me);
        let current = creation_time(unsafe { GetCurrentProcess() }).expect("creation time");
        assert_eq!(row.id.born, current);
        let exe = std::env::current_exe().expect("current exe");
        let path = row.path.as_deref().expect("current process path");
        assert!(
            path.eq_ignore_ascii_case(exe.to_str().expect("utf8 exe path")),
            "path {path:?} != exe {exe:?}"
        );
        assert_ne!(row.parent, 0);
    }

    #[test]
    fn child_spinner_reports_parent_path_born_and_cores() {
        let _guard = serial();
        let child = spawn_spinner();
        let pid = child.0.id();
        let parent = std::process::id();
        let exe = std::env::current_exe().expect("current exe");
        let exe_text = exe.to_str().expect("utf8 exe path").to_owned();
        let mut live = Live::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = false;
        while Instant::now() < deadline {
            live.refresh().expect("refresh");
            if let Some(row) = live.get(pid) {
                assert_eq!(row.parent, parent);
                seen = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(seen, "child {pid} never appeared");

        let mut cores_ok = false;
        let mut last = String::from("none");
        for attempt in 0..6 {
            std::thread::sleep(Duration::from_secs(1));
            live.refresh().expect("refresh");
            let row = live.get(pid).expect("child row");
            assert_eq!(row.parent, parent, "attempt {attempt}");
            assert_eq!(row.id.born, creation_time_of(pid), "attempt {attempt}");
            let Some(path) = row.path.as_deref() else {
                last = String::from("path pending");
                continue;
            };
            assert!(
                path.eq_ignore_ascii_case(&exe_text),
                "child path {path:?} != {exe_text:?}"
            );
            let Some(cores) = row.cores else {
                last = String::from("cores pending");
                continue;
            };
            last = format!("{cores:.3}");
            if (0.6..=1.2).contains(&cores) {
                cores_ok = true;
                break;
            }
        }
        assert!(
            cores_ok,
            "child cores never in 0.6..=1.2 over 6 tries (last {last})"
        );
    }

    #[test]
    fn rows_are_sorted_and_procs_mirror_paths() {
        let _guard = serial();
        let mut live = Live::default();
        assert!(live.rows().is_empty());
        assert!(live.procs().is_empty());
        assert_eq!(live.get(4), None);
        assert_eq!(live.opened(), 0);

        live.refresh().expect("refresh");
        assert!(!live.rows().is_empty());
        let rows = live.rows();
        assert!(rows.windows(2).all(|pair| pair[0].id.pid < pair[1].id.pid));
        for row in rows {
            assert_eq!(live.get(row.id.pid), Some(row));
            if row.id.pid == 0 || row.id.pid == 4 {
                assert_eq!(row.path, None);
            }
            if let Some(cores) = row.cores {
                assert!(cores.is_finite() && cores >= 0.0);
            }
        }
        assert_eq!(live.get(0).map(|row| row.id.pid), Some(0));
        let procs = live.procs();
        assert_eq!(procs.len(), rows.len());
        for (proc, row) in procs.iter().zip(rows) {
            assert_eq!(proc.id, row.id);
            assert_eq!(proc.parent, row.parent);
            assert_eq!(proc.image, row.path.as_deref().unwrap_or(""));
        }
        let expected_open = rows
            .iter()
            .filter(|row| row.id.pid != 0 && row.id.pid != 4)
            .count() as u64;
        assert_eq!(live.opened(), expected_open);

        let previous: Vec<Id> = rows.iter().map(|row| row.id).collect();
        let previous_unknown = rows
            .iter()
            .filter(|row| row.id.pid != 0 && row.id.pid != 4 && row.path.is_none())
            .count() as u64;
        let opened_before = live.opened();
        live.refresh().expect("second refresh");
        let new_non_special = live
            .rows()
            .iter()
            .filter(|row| row.id.pid != 0 && row.id.pid != 4 && !previous.contains(&row.id))
            .count() as u64;
        let delta = live.opened() - opened_before;
        assert!(
            delta >= new_non_special && delta <= new_non_special + previous_unknown,
            "opened delta {delta} new {new_non_special} previous_unknown {previous_unknown}"
        );
    }

    #[test]
    fn two_thousand_refreshes_do_not_leak_handles() {
        let _guard = serial();
        let mut live = Live::default();
        for _ in 0..4 {
            live.refresh().expect("refresh");
        }
        let before = handle_count();
        for _ in 0..2000 {
            live.refresh().expect("refresh");
        }
        let after = handle_count();
        assert!(
            after <= before,
            "handle count grew from {before} to {after}"
        );
    }

    fn stats(samples: &mut [Duration]) -> (Duration, Duration) {
        samples.sort_unstable();
        let median = samples[samples.len() / 2];
        let rank = (samples.len() * 95).div_ceil(100);
        let p95 = samples[rank.saturating_sub(1).min(samples.len() - 1)];
        (median, p95)
    }

    fn millis(duration: Duration) -> f64 {
        duration.as_secs_f64() * 1000.0
    }

    fn syscall_floor(bytes: usize) -> Duration {
        let words = bytes.div_ceil(8);
        let mut probe = vec![0u64; words];
        let mut samples = Vec::with_capacity(50);
        for round in 0..60 {
            let mut needed = 0u32;
            let started = Instant::now();
            // SAFETY: `probe` has `words * 8` writable bytes and `needed` is a valid out pointer.
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_INFORMATION_CLASS,
                    probe.as_mut_ptr().cast::<c_void>(),
                    (words * 8) as u32,
                    &mut needed,
                )
            };
            let elapsed = started.elapsed();
            assert!(status >= 0, "probe NtQuerySystemInformation: {status:#x}");
            if round >= 10 {
                samples.push(elapsed);
            }
        }
        stats(&mut samples).0
    }

    #[test]
    fn release_refresh_performance() {
        let _guard = serial();
        let mut first_samples = Vec::with_capacity(20);
        let mut live = Live::default();
        for sample_index in 0..20 {
            let mut fresh = Live::default();
            let started = Instant::now();
            fresh.refresh().expect("first refresh");
            first_samples.push(started.elapsed());
            if sample_index == 19 {
                live = fresh;
            }
        }
        let (first_median, first_p95) = stats(&mut first_samples);
        let processes = live.rows().len();
        let no_path_first = live.rows().iter().filter(|row| row.path.is_none()).count();
        let opened_first = live.opened();

        let floor_before = syscall_floor(live.buf.len() * 8);
        let mut steady_samples = Vec::with_capacity(200);
        for _ in 0..200 {
            let started = Instant::now();
            live.refresh().expect("steady refresh");
            steady_samples.push(started.elapsed());
        }
        let floor_after = syscall_floor(live.buf.len() * 8);
        let floor = floor_before.min(floor_after);
        let (steady_median, steady_p95) = stats(&mut steady_samples);
        let no_path_steady = live.rows().iter().filter(|row| row.path.is_none()).count();

        let mut bench_buf = live.buf.clone();
        let valid = query_process_buffer(&mut bench_buf).expect("query for overhead bench");
        // SAFETY: `valid` bytes of `bench_buf` were filled by the call above.
        let bytes = unsafe { std::slice::from_raw_parts(bench_buf.as_ptr().cast::<u8>(), valid) };
        let mut bench_state = live.state.clone();
        let mut overhead_samples = Vec::with_capacity(200);
        let mut bench_now = Instant::now();
        let mut stub_calls = 0u32;
        for _ in 0..200 {
            bench_now += Duration::from_secs(1);
            let started = Instant::now();
            let mut raw = parse_processes(bytes).expect("bench parse");
            raw.sort_unstable_by_key(|item| item.pid);
            raw.dedup_by_key(|item| item.pid);
            let mut resolve = |_id: Id| {
                stub_calls += 1;
                Outcome::Denied
            };
            merge_snapshot(&mut bench_state, &raw, bytes, bench_now, &mut resolve);
            overhead_samples.push(started.elapsed());
        }
        let (overhead_median, overhead_p95) = stats(&mut overhead_samples);

        println!(
            "live: processes={processes} no_path={no_path_steady} \
             no_path_first={no_path_first} opened_first={opened_first} opened_total={}",
            live.opened()
        );
        println!(
            "live: first refresh median={:.3}ms p95={:.3}ms (samples={})",
            millis(first_median),
            millis(first_p95),
            first_samples.len()
        );
        println!(
            "live: steady refresh median={:.3}ms p95={:.3}ms (refreshes={})",
            millis(steady_median),
            millis(steady_p95),
            steady_samples.len()
        );
        println!(
            "live: raw syscall floor median={:.3}ms; parse+merge median={:.3}ms p95={:.3}ms \
             (stub resolver calls={stub_calls}); target median<3ms met={}",
            millis(floor),
            millis(overhead_median),
            millis(overhead_p95),
            steady_median < Duration::from_millis(3)
        );
        if !cfg!(debug_assertions) {
            if floor < Duration::from_millis(2) {
                assert!(
                    steady_median < Duration::from_millis(3),
                    "steady median {:.3}ms >= 3ms with syscall floor {:.3}ms",
                    millis(steady_median),
                    millis(floor)
                );
            }
            assert!(
                overhead_median < Duration::from_millis(1),
                "parse+merge median {:.3}ms >= 1ms",
                millis(overhead_median)
            );
        }
    }
}
