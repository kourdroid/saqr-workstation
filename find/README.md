# saqr-find

Instant file-name search for SAQR. Status: preview library and CLI, not yet
wired into the SAQR controller or Studio. The crate builds an index of every file and
folder name under local roots without administrator rights, then answers
multi-term substring queries from memory in about 1 ms for most queries (up to
about 4 ms for very broad ones).

## Build and test

```powershell
cd find
cargo clippy --all-targets -- -D warnings
cargo test --release
cargo build --release
```

The crate has no build script and makes no network calls at runtime. It is a
separate Cargo package with its own `Cargo.lock`, so it builds without the rest
of SAQR.

## CLI

```powershell
saqr-find build D:\ --out $env:TEMP\d.idx
saqr-find query $env:TEMP\d.idx "cargo toml" --n 20
saqr-find bench $env:TEMP\d.idx --queries queries.txt --runs 50 [--scan auto|seq|par]
```

`build` prints entries, dirs, denied, reparse_skipped, other_errors,
index_seconds, save_seconds, seconds, ram_mb, bytes_per_entry and file_mb.

`query` prints matching paths, then shown, total_matches, load_us and query_us.

`bench` loads the index once, warms each query, runs it `--runs` times and
prints a JSON document with per-query count, p50, p95, min, max and mean in
microseconds. `--scan seq` and `--scan par` force a scan mode for measurement.

## Index build

- The walk uses one Rayon work-stealing pool sized to the logical CPU count.
- Directories are enumerated with ntdll `NtQueryDirectoryFile` using
  `FileDirectoryInformation` and a 256 KiB buffer per worker thread.
- Child directories are opened relative to the parent handle with `NtOpenFile`
  and case-insensitive names, so no full path has to be rebuilt or re-walked
  during the walk.
- Entries with `FILE_ATTRIBUTE_REPARSE_POINT` are skipped and never opened, so
  junctions and symlinks are not followed. The root itself is rejected if it
  is a reparse point.
- `STATUS_ACCESS_DENIED` on a directory open or enumeration increments the
  `denied` counter and the walk continues. Deleted or otherwise vanished
  directories increment `other_errors`. No single folder fails the build.
- Root anchors (one per root) are stored as directory entries with the root
  path as their name and the root flag. They are excluded from search results.

## Storage layout

`Index` contains only flat vectors:

- `entries: Vec<Entry>`, 32 bytes each. `Entry` is `repr(C)` with `size: u64`,
  `mtime: u64` (raw Windows FILETIME ticks), `name_off: u32`, `parent: u32`,
  `name_len: u16`, `flags: u16` and `reserved: u32`. The reserved word fills
  the tail padding so the type is `Pod` and can be read and written without
  per-entry parsing.
- `names: Vec<u8>`, one UTF-8 name arena. Identical names share one span, so
  this is a table of unique names and each entry points into it with
  `name_off` and `name_len`.
- `folded: Vec<u8>`, a lowercased copy of `names` (see Search), same
  offsets and same length.
- `unique_off: Vec<u32>`, start offset of each unique name.
- `unique_head: Vec<u32>`, newest entry id using each unique name.
- `next_same: Vec<u32>`, per-entry link to the next entry with the same name.

Name sharing is what keeps the footprint under 64 bytes per entry on this
machine. Without it, 5.38 million entries with an average name of 20 UTF-8
bytes need about 72 bytes per entry for the two arenas plus an entry record.
With sharing, 668,840 unique names occupy about 23.5 MiB per arena. The
reported `ram_mb` and `bytes_per_entry` use the capacities of all six vectors,
including the name table and link arrays. On the measured D:\ index the result
is 46.11 bytes per entry.

`Index::memory_bytes` and `Index::bytes_per_entry` report this footprint.
`Index::validate` checks arena lengths, UTF-8 validity, unique-name ranges,
parent ordering, flags, entry name bounds and that every entry appears in
exactly one name reference chain.

## Search

- Terms are split on whitespace and folded to lowercase.
- A token starting with `path:` is a path filter: it must match the folded
  full path of the entry. All other tokens must each match the folded file or
  folder name. Every token is required. `path:` alone is ignored.
- The longest name term is the primary needle. `memchr::memmem::Finder` scans
  the folded unique-name arena as one contiguous byte slice. Hits that cross a
  name boundary are rejected. A matching unique name is then expanded through
  its `next_same` chain, and path filters are checked by walking parent links
  into a reusable scratch buffer.
- Results are returned in first-match order for `limit` entries; the total
  match count is always exact because the whole index is scanned.
- Folding lowercases ASCII and every Unicode letter whose lowercase form has
  the same UTF-8 length, so `RÉSUMÉ` finds `résumé.pdf`. The few letters whose
  lowercase form changes length are compared as stored.
- `ScanMode::Auto` uses the persistent Rayon search pool when the index has
  more than `PARALLEL_ENTRY_THRESHOLD` (1,000,000) entries. Unique-name ranges
  are split into four chunks per worker thread for work stealing. The same
  pool handles path-only queries over entry ranges. Sequential and parallel
  scans produce identical counts and result ids.

## Persistence

`Index::save` writes to `<name>.partial`, syncs it and renames it over the
target, so a crash or full disk never leaves a half-written index in place.
`Index::save` and `Index::load` use one binary file:

- Header, 44 bytes: magic `SAQRFIDX`, version `u32` (currently 3), entry count
  `u64`, unique name count `u64`, arena length `u64`, CRC32 `u32`, reserved
  `u32`. All fields are little-endian.
- Version 3 changed the folded arena to Unicode folding; version 2 files are
  rejected and must be rebuilt.
- Payload sections: entries, `unique_off`, `unique_head`, `next_same`, UTF-8
  names, folded names. The CRC32 covers every payload section.
- Load checks magic, version, exact file length, count bounds, checksum and
  then runs `Index::validate`. A flipped byte, bad magic, unknown version or
  truncated file is rejected with a typed `PersistError`.

## Live update seam

Live filesystem watching is out of scope. `Index::apply` is a real batch
mutation API for a future watcher:

```rust
let report = index.apply([
    Change::Add { parent, name: "new-file.txt".into(), dir: false, size, mtime },
    Change::SetMeta { id, size, mtime },
    Change::Remove { id },
])?;
```

- `Add` validates the parent (exists, is a directory, is live), validates the
  name as a single component, appends the name and folded bytes, adds a fresh
  unique-name row and returns the new id in `ApplyReport::inserted`.
- `Remove` marks an entry with the removed flag. Directories can be removed
  only when they have no live children. Root anchors cannot be removed.
- `SetMeta` updates size and mtime on a live entry.
- Changes apply in order and stop at the first `ApplyError`; earlier changes in
  the batch stay applied. Removed entries and names stay in the arena so parent
  links and sibling ids remain stable. Search skips removed entries and
  roots, metadata updates are visible immediately, and saved files persist
  the tombstones.

This seam does not pretend to watch anything. A watcher would translate
notifications into these changes; rename of a non-empty directory is not a
single change in this API.

## Benchmark script

`bench_compare.py` compares saqr-find with PowerShell `Get-ChildItem` and
Windows Search SystemIndex over the same root and fixed query list:

```powershell
python bench_compare.py --root "D:\" --rebuild
```

`--root` is required. Defaults: index `saqr-find-bench.idx` in the temp
folder, executable `release/saqr-find.exe` under `CARGO_TARGET_DIR` or
`find/target` (override with `--exe`),
50 warm runs, 3 fresh processes per query for cold start, 120 s cap per
PowerShell and Windows Search query, outputs `bench-results.json` and
`bench-results.md` next to the script.

The script records only counts and timings, never file names. Results JSON
includes warm saqr p50 and p95, cold start (fresh process running query: index
load plus first query), sequential versus parallel threading comparison,
PowerShell timings and counts (timeouts recorded as `>120 s`), Windows Search
timings and counts, memory snapshots, and notes on method. Windows Search only
covers locations configured in Windows Search indexing options, so its counts
can be nonzero and still incomplete on a partially indexed root; the tested
root is not treated as a full-drive scan. Warm saqr, cold start, and Windows
Search phases run first, followed by the capped PowerShell queries. Completed
phases are cached in `bench-results.state.json` while a run is in progress so
`--resume` can continue after an interruption; the state file is removed when
the final JSON and markdown files are written.

## Measured results

`bench-results.md` and `bench-results.json` hold one run on the author's
laptop (i5-12450H, 5.4 million entries on one drive). They record counts
and timings only. Build: 58.1 s walk plus 2.1 s save, 46.11 bytes per entry in
RAM. Warm queries: p50 0.64 to 3.98 ms. Cold start including index load: about
0.4 s. The PowerShell baseline hit its 120 s cap on every query, and Windows
Search had indexed only part of the drive, so neither is a like-for-like
speed ratio. A fair comparison against Everything is still to be run.

## Layout

- `src/ffi.rs`: all unsafe code. Directory open and batched
  `NtQueryDirectoryFile` parsing into plain Rust values.
- `src/index.rs`: entry and index types, path reconstruction, validation,
  `apply`, small unit tests.
- `src/build.rs`: parallel walk, work-stealing pool, sink merge and name
  sharing.
- `src/search.rs`: query parsing, folded arena scan, path filters, parallel
  chunking.
- `src/persist.rs`: versioned binary format with CRC32.
- `src/main.rs`: `saqr-find` CLI.
- `tests/index_tests.rs`: integration tests for the passing and failing
  examples, multi-term search, case folding, path filters, scan mode agreement,
  save and load round-trip, corrupted file rejection, `apply` and junction
  skipping.
