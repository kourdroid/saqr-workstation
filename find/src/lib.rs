#![deny(unsafe_code)]

mod build;
#[allow(unsafe_code)]
mod ffi;
mod index;
mod persist;
mod search;

pub use build::{BuildOptions, BuildOutcome, BuildStats, build_index, build_index_with};
pub use index::{
    ApplyError, ApplyReport, Change, Entry, EntryId, FLAG_DIR, FLAG_REMOVED, FLAG_ROOT, Index,
    NO_ENTRY, NO_PARENT, fold,
};
pub use persist::PersistError;
pub use search::{PARALLEL_ENTRY_THRESHOLD, ScanMode, SearchHit, SearchOptions, SearchOutcome};
