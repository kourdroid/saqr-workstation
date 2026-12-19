use std::sync::OnceLock;

use memchr::memmem::Finder;
use rayon::ThreadPool;
use rayon::prelude::*;

use crate::index::{EntryId, FLAG_REMOVED, FLAG_ROOT, Index, NO_ENTRY, NO_PARENT, fold};

pub const PARALLEL_ENTRY_THRESHOLD: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanMode {
    #[default]
    Auto,
    Sequential,
    Parallel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub limit: usize,
    pub scan: ScanMode,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            limit: 20,
            scan: ScanMode::Auto,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub id: EntryId,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchOutcome {
    pub total_matches: u64,
    pub results: Vec<SearchHit>,
}

struct ParsedQuery {
    name_terms: Vec<Vec<u8>>,
    path_terms: Vec<Vec<u8>>,
}

fn parse_query(query: &str) -> ParsedQuery {
    let mut name_terms = Vec::new();
    let mut path_terms = Vec::new();
    for token in query.split_whitespace() {
        if let Some(rest) = token.strip_prefix("path:") {
            if !rest.is_empty() {
                path_terms.push(fold(rest.as_bytes()));
            }
        } else {
            name_terms.push(fold(token.as_bytes()));
        }
    }
    ParsedQuery {
        name_terms,
        path_terms,
    }
}

#[derive(Default)]
struct PathScratch {
    chain: Vec<u32>,
    buf: Vec<u8>,
}

#[derive(Default)]
struct ChunkResult {
    total: u64,
    hits: Vec<u32>,
}

fn search_pool() -> Option<&'static ThreadPool> {
    static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("saqr-find-search-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

fn split_ranges(len: usize, threads: usize) -> Vec<(usize, usize)> {
    let target_chunks = threads.saturating_mul(4).max(1);
    let chunk_size = len.div_ceil(target_chunks).max(1);
    (0..len)
        .step_by(chunk_size)
        .map(|start| (start, (start + chunk_size).min(len)))
        .collect()
}

impl Index {
    pub fn search(&self, query: &str, limit: usize) -> SearchOutcome {
        self.search_with(
            query,
            &SearchOptions {
                limit,
                ..SearchOptions::default()
            },
        )
    }

    pub fn search_with(&self, query: &str, options: &SearchOptions) -> SearchOutcome {
        let parsed = parse_query(query);
        if parsed.name_terms.is_empty() && parsed.path_terms.is_empty() {
            return SearchOutcome::default();
        }
        let limit = options.limit.min(self.entries.len());
        let primary_idx = parsed
            .name_terms
            .iter()
            .enumerate()
            .max_by_key(|(_, term)| term.len())
            .map(|(i, _)| i);
        let primary_term = primary_idx.map(|i| parsed.name_terms[i].clone());
        let other_terms: Vec<&[u8]> = parsed
            .name_terms
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != primary_idx)
            .map(|(_, term)| term.as_slice())
            .collect();
        let primary_finder = primary_term.as_deref().map(Finder::new);
        let primary_len = primary_term.as_ref().map_or(0, Vec::len);
        let others: Vec<Finder<'_>> = other_terms.iter().map(Finder::new).collect();
        let path_finders: Vec<Finder<'_>> = parsed.path_terms.iter().map(Finder::new).collect();
        let use_parallel = match options.scan {
            ScanMode::Auto => self.entries.len() > PARALLEL_ENTRY_THRESHOLD,
            ScanMode::Sequential => false,
            ScanMode::Parallel => true,
        };
        let primary = primary_finder.as_ref().zip(Some(primary_len));
        let (total, ids) = if let Some(primary) = primary {
            let len = self.unique_off.len();
            if use_parallel {
                self.scan_parallel(len, limit, |start, end| {
                    self.scan_unique_range(start, end, primary, &others, &path_finders, limit)
                })
            } else {
                let chunk = self.scan_unique_range(0, len, primary, &others, &path_finders, limit);
                (chunk.total, chunk.hits)
            }
        } else {
            let len = self.entries.len();
            if use_parallel {
                self.scan_parallel(len, limit, |start, end| {
                    self.scan_path_range(start, end, &path_finders, limit)
                })
            } else {
                let chunk = self.scan_path_range(0, len, &path_finders, limit);
                (chunk.total, chunk.hits)
            }
        };
        let results = ids
            .into_iter()
            .map(|id| {
                let entry = &self.entries[id as usize];
                SearchHit {
                    id,
                    path: self.path_for(id),
                    is_dir: entry.is_dir(),
                    size: entry.size,
                    mtime: entry.mtime,
                }
            })
            .collect();
        SearchOutcome {
            total_matches: total,
            results,
        }
    }

    fn scan_parallel<F>(&self, range_len: usize, limit: usize, scan: F) -> (u64, Vec<u32>)
    where
        F: Fn(usize, usize) -> ChunkResult + Sync,
    {
        let threads = search_pool().map_or_else(
            || {
                std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1)
            },
            ThreadPool::current_num_threads,
        );
        let ranges = split_ranges(range_len, threads);
        let run = || {
            ranges
                .par_iter()
                .map(|&(start, end)| scan(start, end))
                .collect::<Vec<ChunkResult>>()
        };
        let chunks = match search_pool() {
            Some(pool) => pool.install(run),
            None => run(),
        };
        let mut total = 0u64;
        let mut ids = Vec::new();
        for chunk in chunks {
            total = total.saturating_add(chunk.total);
            if ids.len() < limit {
                let take = (limit - ids.len()).min(chunk.hits.len());
                ids.extend_from_slice(&chunk.hits[..take]);
            }
        }
        (total, ids)
    }

    fn scan_unique_range(
        &self,
        start: usize,
        end: usize,
        primary: (&Finder<'_>, usize),
        others: &[Finder<'_>],
        path_finders: &[Finder<'_>],
        limit: usize,
    ) -> ChunkResult {
        let mut result = ChunkResult::default();
        if start >= end {
            return result;
        }
        let (finder, primary_len) = primary;
        let hay_start = self.unique_off[start] as usize;
        let hay_end = if end < self.unique_off.len() {
            self.unique_off[end] as usize
        } else {
            self.names.len()
        };
        let hay = &self.folded[hay_start..hay_end];
        let mut scratch = PathScratch::default();
        let mut unique_index = start;
        let mut last_unique = u32::MAX;
        for rel in finder.find_iter(hay) {
            let pos = hay_start + rel;
            while unique_index < end && self.unique_end(unique_index) <= pos {
                unique_index += 1;
            }
            if unique_index >= end {
                break;
            }
            let name_start = self.unique_off[unique_index] as usize;
            let name_end = self.unique_end(unique_index);
            if pos < name_start || pos + primary_len > name_end {
                continue;
            }
            if last_unique == unique_index as u32 {
                continue;
            }
            last_unique = unique_index as u32;
            let name_folded = &self.folded[name_start..name_end];
            if !others.iter().all(|f| f.find(name_folded).is_some()) {
                continue;
            }
            let mut id = self.unique_head[unique_index];
            while id != NO_ENTRY {
                let index = id as usize;
                let entry = &self.entries[index];
                if entry.flags & (FLAG_REMOVED | FLAG_ROOT) == 0
                    && (path_finders.is_empty()
                        || self.folded_path_matches(id, &mut scratch, path_finders))
                {
                    result.total += 1;
                    if result.hits.len() < limit {
                        result.hits.push(id);
                    }
                }
                id = self.next_same[index];
            }
        }
        result
    }

    fn scan_path_range(
        &self,
        start: usize,
        end: usize,
        path_finders: &[Finder<'_>],
        limit: usize,
    ) -> ChunkResult {
        let mut result = ChunkResult::default();
        let mut scratch = PathScratch::default();
        for id in start..end {
            let entry = &self.entries[id];
            if entry.flags & (FLAG_REMOVED | FLAG_ROOT) != 0 {
                continue;
            }
            if self.folded_path_matches(id as u32, &mut scratch, path_finders) {
                result.total += 1;
                if result.hits.len() < limit {
                    result.hits.push(id as u32);
                }
            }
        }
        result
    }

    fn folded_path_matches(
        &self,
        id: EntryId,
        scratch: &mut PathScratch,
        path_finders: &[Finder<'_>],
    ) -> bool {
        scratch.chain.clear();
        let mut cur = id;
        loop {
            scratch.chain.push(cur);
            let entry = &self.entries[cur as usize];
            if entry.parent == NO_PARENT {
                break;
            }
            cur = entry.parent;
        }
        scratch.buf.clear();
        for &part in scratch.chain.iter().rev() {
            let entry = &self.entries[part as usize];
            let name = &self.folded[entry.name_off as usize..entry.name_end()];
            if !scratch.buf.is_empty() && scratch.buf.last() != Some(&b'\\') {
                scratch.buf.push(b'\\');
            }
            scratch.buf.extend_from_slice(name);
        }
        path_finders.iter().all(|f| f.find(&scratch.buf).is_some())
    }
}
