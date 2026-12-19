use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use rayon::Scope;

use crate::ffi::{
    ATTR_DIRECTORY, ATTR_REPARSE_POINT, DirBatch, DirHandle, OpenError, open_child, open_root,
    read_dir_batch,
};
use crate::index::{Entry, FLAG_DIR, FLAG_ROOT, Index, NO_ENTRY, NO_PARENT, push_folded};

pub const DIR_BUFFER_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildOptions {
    pub threads: usize,
}

#[derive(Clone, Debug, Default)]
pub struct BuildStats {
    pub entries: u64,
    pub dirs: u64,
    pub denied: u64,
    pub reparse_skipped: u64,
    pub other_errors: u64,
    pub index_seconds: f64,
}

#[derive(Clone, Debug)]
pub struct BuildOutcome {
    pub index: Index,
    pub stats: BuildStats,
}

#[derive(Debug)]
struct RootSpec {
    display: String,
    nt_path: PathBuf,
}

pub fn build_index(roots: &[PathBuf]) -> BuildOutcome {
    build_index_with(roots, &BuildOptions::default())
}

pub fn build_index_with(roots: &[PathBuf], options: &BuildOptions) -> BuildOutcome {
    let started = Instant::now();
    let mut stats = BuildStats::default();
    let mut seen = HashSet::new();
    let mut specs = Vec::new();
    for root in roots {
        match normalize_root(root) {
            Some(spec) if seen.insert(spec.display.to_ascii_lowercase()) => specs.push(spec),
            Some(_) => {}
            None => stats.other_errors += 1,
        }
    }
    let mut root_names = Vec::new();
    let mut root_handles = Vec::new();
    for spec in specs {
        let nt_path = spec.nt_path.as_os_str();
        match open_root(nt_path) {
            Ok(handle) => {
                root_names.push(spec.display);
                root_handles.push(handle);
            }
            Err(OpenError::Denied) => stats.denied += 1,
            Err(OpenError::Reparse) => stats.reparse_skipped += 1,
            Err(OpenError::NotFound | OpenError::NotDirectory | OpenError::Other(_)) => {
                stats.other_errors += 1
            }
        }
    }
    let root_count = root_handles.len();
    let threads = if options.threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    } else {
        options.threads
    }
    .clamp(1, 128);
    let next_id = AtomicU32::new(root_count as u32);
    let denied = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let other_errors = AtomicU64::new(0);
    let sinks: Vec<Mutex<LocalSink>> = (0..threads)
        .map(|_| Mutex::new(LocalSink::default()))
        .collect();
    let ctx = Ctx {
        next_id: &next_id,
        denied: &denied,
        reparse_skipped: &reparse_skipped,
        other_errors: &other_errors,
        sinks: &sinks,
    };
    let roots: Vec<DirTask> = root_handles
        .into_iter()
        .enumerate()
        .map(|(i, handle)| DirTask {
            id: i as u32,
            handle,
        })
        .collect();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("saqr-find-build-{i}"))
        .build();
    match pool {
        Ok(pool) => {
            let ctx = &ctx;
            pool.install(|| {
                rayon::scope(|scope| {
                    for task in roots {
                        scope.spawn(move |scope| walk_dir(task, scope, ctx));
                    }
                });
            });
        }
        Err(_) => {
            stats.other_errors += 1 + root_count as u64;
        }
    }
    let sinks: Vec<LocalSink> = sinks
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        })
        .collect();
    let total_entries = next_id.load(Ordering::Relaxed) as usize;
    let mut entries = vec![Entry::default(); total_entries];
    let root_bytes: usize = root_names.iter().map(String::len).sum();
    let arena_total = root_bytes + sinks.iter().map(|sink| sink.arena.len()).sum::<usize>();
    let unique_estimate = arena_total / 4 + 64;
    let mut names = Vec::with_capacity(unique_estimate);
    let mut folded = Vec::with_capacity(unique_estimate);
    let mut unique_off: Vec<u32> = Vec::new();
    let mut unique_head: Vec<u32> = Vec::new();
    let mut next_same: Vec<u32> = Vec::with_capacity(total_entries);
    let mut name_map: HashMap<&[u8], u32> = HashMap::new();
    for (i, root) in root_names.iter().enumerate() {
        let bytes = root.as_bytes();
        let name_off = names.len() as u32;
        names.extend_from_slice(bytes);
        push_folded(bytes, &mut folded);
        let unique_id = unique_off.len() as u32;
        unique_off.push(name_off);
        unique_head.push(i as u32);
        next_same.push(NO_ENTRY);
        name_map.insert(bytes, unique_id);
        entries[i] = Entry {
            size: 0,
            mtime: 0,
            name_off,
            parent: NO_PARENT,
            name_len: root.len() as u16,
            flags: FLAG_DIR | FLAG_ROOT,
            reserved: 0,
        };
    }
    let mut heap: BinaryHeap<Reverse<(u32, usize, usize)>> = BinaryHeap::new();
    for (sink_index, sink) in sinks.iter().enumerate() {
        if let Some(record) = sink.records.first() {
            heap.push(Reverse((record.id, sink_index, 0)));
        }
    }
    let mut expected_id = root_count as u32;
    while let Some(Reverse((id, sink_index, record_index))) = heap.pop() {
        if id != expected_id || id as usize >= total_entries {
            break;
        }
        let sink = &sinks[sink_index];
        let record = sink.records[record_index];
        let start = record.name_off as usize;
        let end = start + record.name_len as usize;
        let name_slice = &sink.arena[start..end];
        let unique_id = if let Some(&existing) = name_map.get(name_slice) {
            let old_head = unique_head[existing as usize];
            unique_head[existing as usize] = id;
            next_same.push(old_head);
            existing
        } else {
            let fresh = unique_off.len() as u32;
            let name_off = names.len() as u32;
            names.extend_from_slice(name_slice);
            folded.extend_from_slice(&sink.folded[start..end]);
            unique_off.push(name_off);
            unique_head.push(id);
            next_same.push(NO_ENTRY);
            name_map.insert(name_slice, fresh);
            fresh
        };
        entries[id as usize] = Entry {
            size: record.size,
            mtime: record.mtime,
            name_off: unique_off[unique_id as usize],
            parent: record.parent,
            name_len: record.name_len,
            flags: record.flags,
            reserved: 0,
        };
        expected_id += 1;
        if record_index + 1 < sink.records.len() {
            heap.push(Reverse((
                sink.records[record_index + 1].id,
                sink_index,
                record_index + 1,
            )));
        }
    }
    drop(name_map);
    names.shrink_to_fit();
    folded.shrink_to_fit();
    unique_off.shrink_to_fit();
    unique_head.shrink_to_fit();
    next_same.shrink_to_fit();
    let dirs = entries
        .iter()
        .filter(|entry| entry.is_dir() && !entry.is_root())
        .count() as u64;
    let index = Index {
        entries,
        names,
        folded,
        unique_off,
        unique_head,
        next_same,
    };
    debug_assert!(index.validate().is_ok());
    stats.entries = index.len() as u64;
    stats.dirs = dirs;
    stats.denied = denied.load(Ordering::Relaxed);
    stats.reparse_skipped = reparse_skipped.load(Ordering::Relaxed);
    stats.other_errors += other_errors.load(Ordering::Relaxed);
    stats.index_seconds = started.elapsed().as_secs_f64();
    BuildOutcome { index, stats }
}

fn normalize_root(input: &Path) -> Option<RootSpec> {
    if input.as_os_str().is_empty() {
        return None;
    }
    let absolute = std::path::absolute(input).ok()?;
    let mut display = absolute.to_string_lossy().replace('/', "\\");
    if let Some(rest) = display.strip_prefix("\\\\?\\") {
        display = rest.to_string();
    }
    if display.len() >= 2
        && display.as_bytes()[1] == b':'
        && display.as_bytes()[0].is_ascii_lowercase()
    {
        let upper = display[..1].to_ascii_uppercase();
        display.replace_range(..1, &upper);
    }
    while display.len() > 3 && display.ends_with('\\') {
        display.pop();
    }
    if display.is_empty() || display.len() > u16::MAX as usize {
        return None;
    }
    let nt = if let Some(unc) = display.strip_prefix("\\\\") {
        format!("\\\\?\\UNC\\{unc}")
    } else {
        format!("\\\\?\\{display}")
    };
    Some(RootSpec {
        display,
        nt_path: PathBuf::from(nt),
    })
}

#[derive(Default)]
struct LocalSink {
    records: Vec<PendingRecord>,
    arena: Vec<u8>,
    folded: Vec<u8>,
}

#[derive(Clone, Copy)]
struct PendingRecord {
    id: u32,
    parent: u32,
    flags: u16,
    size: u64,
    mtime: u64,
    name_off: u32,
    name_len: u16,
}

struct DirTask {
    id: u32,
    handle: DirHandle,
}

struct Scratch {
    buffer: Vec<u64>,
    batch: DirBatch,
    children: Vec<DirTask>,
}

impl Scratch {
    fn new() -> Self {
        Self {
            buffer: vec![0u64; DIR_BUFFER_BYTES / std::mem::size_of::<u64>()],
            batch: DirBatch::default(),
            children: Vec::new(),
        }
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

struct Ctx<'a> {
    next_id: &'a AtomicU32,
    denied: &'a AtomicU64,
    reparse_skipped: &'a AtomicU64,
    other_errors: &'a AtomicU64,
    sinks: &'a [Mutex<LocalSink>],
}

enum BatchStep {
    Continue,
    Done,
}

fn walk_dir<'scope>(task: DirTask, scope: &Scope<'scope>, ctx: &'scope Ctx<'_>) {
    let mut first = true;
    loop {
        let step = SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let scratch = &mut *scratch;
            let read = read_dir_batch(&task.handle, &mut scratch.buffer, first, &mut scratch.batch);
            match read {
                Ok(true) => {
                    process_batch(
                        task.id,
                        &task.handle,
                        &scratch.batch,
                        &mut scratch.children,
                        ctx,
                    );
                    BatchStep::Continue
                }
                Ok(false) => BatchStep::Done,
                Err(err) => {
                    if err.is_denied() {
                        ctx.denied.fetch_add(1, Ordering::Relaxed);
                    } else {
                        ctx.other_errors.fetch_add(1, Ordering::Relaxed);
                    }
                    BatchStep::Done
                }
            }
        });
        first = false;
        if matches!(step, BatchStep::Done) {
            break;
        }
    }
    loop {
        let child = SCRATCH.with(|cell| cell.borrow_mut().children.pop());
        match child {
            Some(child) => scope.spawn(move |scope| walk_dir(child, scope, ctx)),
            None => break,
        }
    }
}

fn reserve_ids(counter: &AtomicU32, count: u32) -> Option<u32> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(count)?;
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Some(current),
            Err(actual) => current = actual,
        }
    }
}

fn process_batch(
    dir_id: u32,
    parent_handle: &DirHandle,
    batch: &DirBatch,
    children: &mut Vec<DirTask>,
    ctx: &Ctx<'_>,
) {
    let include_count = batch
        .entries
        .iter()
        .filter(|entry| entry.attributes & ATTR_REPARSE_POINT == 0)
        .count();
    let skipped = batch.entries.len() - include_count;
    if skipped > 0 {
        ctx.reparse_skipped
            .fetch_add(skipped as u64, Ordering::Relaxed);
    }
    if include_count == 0 {
        return;
    }
    let Some(base_id) = reserve_ids(ctx.next_id, include_count as u32) else {
        ctx.other_errors
            .fetch_add(include_count as u64, Ordering::Relaxed);
        return;
    };
    let worker = rayon::current_thread_index()
        .unwrap_or(0)
        .min(ctx.sinks.len() - 1);
    let mut guard = ctx.sinks[worker]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let LocalSink {
        records,
        arena,
        folded,
    } = &mut *guard;
    records.reserve(include_count);
    arena.reserve(include_count * 16);
    folded.reserve(include_count * 16);
    let mut next_id = base_id;
    for raw in &batch.entries {
        if raw.attributes & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        let id = next_id;
        next_id += 1;
        let start = raw.name_off as usize;
        let units = &batch.names[start..start + raw.name_len as usize];
        let name_off = arena.len();
        encode_utf16_lossy(units, arena);
        let name_len = arena.len() - name_off;
        push_folded(&arena[name_off..name_off + name_len], folded);
        debug_assert!(name_len <= u16::MAX as usize);
        let is_dir = raw.attributes & ATTR_DIRECTORY != 0;
        records.push(PendingRecord {
            id,
            parent: dir_id,
            flags: if is_dir { FLAG_DIR } else { 0 },
            size: raw.size,
            mtime: raw.mtime,
            name_off: name_off as u32,
            name_len: name_len as u16,
        });
        if is_dir {
            match open_child(parent_handle, units) {
                Ok(handle) => children.push(DirTask { id, handle }),
                Err(OpenError::Denied) => {
                    ctx.denied.fetch_add(1, Ordering::Relaxed);
                }
                Err(OpenError::Reparse) => {
                    ctx.reparse_skipped.fetch_add(1, Ordering::Relaxed);
                }
                Err(OpenError::NotFound | OpenError::NotDirectory | OpenError::Other(_)) => {
                    ctx.other_errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

fn encode_utf16_lossy(units: &[u16], out: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    for decoded in char::decode_utf16(units.iter().copied()) {
        let ch = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    }
}
