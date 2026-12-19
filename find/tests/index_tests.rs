use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use saqr_find::{
    ApplyError, Change, Index, PersistError, ScanMode, SearchOptions, build_index, fold,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "saqr-find-test-{}-{label}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn file(&self, relative: &str, content: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn dir(&self, relative: &str) {
        fs::create_dir_all(self.path.join(relative)).unwrap();
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixture(label: &str) -> TempRoot {
    let root = TempRoot::new(label);
    root.file("Cargo.toml", "[package]\nname = \"demo\"\n");
    root.file("cargo-toml-notes.txt", "notes");
    root.file("Cargo.lock", "lock");
    root.file("project/Cargo.props", "[package]\n");
    root.file("project/sub/ReadMe.MD", "readme");
    root.file("MiXeD.TxT", "mixed");
    root.file("config.json", "{}");
    root.file("app.config.json", "{}");
    root.file("main.RS", "fn main() {}");
    root.file("lib.rs", "pub fn x() {}");
    root.file("invoice-2026.pdf", "");
    root.file("clip.MP4", "");
    root.dir("empty-folder");
    root
}

fn path_key(path: &str) -> String {
    path.to_lowercase()
}

fn assert_fixture_cargo_query(index: &Index) {
    let outcome = index.search("cargo toml", 20);
    assert_eq!(outcome.total_matches, 2, "matches: {:?}", outcome.results);
    let paths: Vec<String> = outcome
        .results
        .iter()
        .map(|hit| path_key(&hit.path))
        .collect();
    assert!(
        paths.iter().any(|path| path.ends_with("\\cargo.toml")),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|path| path.ends_with("\\cargo-toml-notes.txt")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path.contains("cargo.lock")),
        "{paths:?}"
    );
}

#[test]
fn cargo_toml_passing_and_failing_examples() {
    let root = fixture("cargo-example");
    let outcome = build_index(std::slice::from_ref(&root.path));
    let index = outcome.index;
    assert_eq!(outcome.stats.other_errors, 0);
    assert_fixture_cargo_query(&index);
    let upper = index.search("CARGO TOML", 20);
    assert_eq!(upper.total_matches, 2);
    let limited = index.search("cargo toml", 1);
    assert_eq!(limited.total_matches, 2);
    assert_eq!(limited.results.len(), 1);
    let lock = index.search("cargo lock", 20);
    assert_eq!(lock.total_matches, 1);
    assert!(
        lock.results[0]
            .path
            .to_lowercase()
            .ends_with("\\cargo.lock")
    );
}

#[test]
fn multi_term_and_case_folding() {
    let root = fixture("terms");
    let index = build_index(std::slice::from_ref(&root.path)).index;
    let config_json = index.search("config json", 20);
    assert_eq!(config_json.total_matches, 2);
    assert!(
        config_json
            .results
            .iter()
            .all(|hit| hit.path.to_lowercase().ends_with(".json"))
    );
    let rs_main = index.search("rs main", 20);
    assert_eq!(rs_main.total_matches, 1);
    assert!(
        rs_main.results[0]
            .path
            .to_lowercase()
            .ends_with("\\main.rs")
    );
    let readme = index.search("rEaDmE", 20);
    assert_eq!(readme.total_matches, 1);
    assert!(readme.results[0].path.ends_with("ReadMe.MD"));
    let mixed = index.search("mixed.txt", 20);
    assert_eq!(mixed.total_matches, 1);
    assert!(mixed.results[0].path.ends_with("MiXeD.TxT"));
    let pdf = index.search(".pdf", 20);
    assert_eq!(pdf.total_matches, 1);
    assert!(pdf.results[0].path.ends_with("invoice-2026.pdf"));
    let mp4 = index.search(".mp4", 20);
    assert_eq!(mp4.total_matches, 1);
    assert!(mp4.results[0].path.ends_with("clip.MP4"));
    assert_eq!(fold(b"AbC.Z"), b"abc.z");
    let empty = index.search("   ", 20);
    assert_eq!(empty.total_matches, 0);
    let none = index.search("zzz-no-such-term", 20);
    assert_eq!(none.total_matches, 0);
}

#[test]
fn path_filter_restricts_matches() {
    let root = fixture("path-filter");
    let index = build_index(std::slice::from_ref(&root.path)).index;
    let scoped = index.search("path:project cargo", 20);
    assert_eq!(scoped.total_matches, 1);
    assert!(
        scoped.results[0]
            .path
            .to_lowercase()
            .ends_with("\\project\\cargo.props")
    );
    assert_eq!(index.search("path:project cargo toml", 20).total_matches, 0);
    let nested = index.search("path:PROJECT path:sub readme", 20);
    assert_eq!(nested.total_matches, 1);
    assert!(nested.results[0].path.ends_with("project\\sub\\ReadMe.MD"));
    let missing = index.search("path:no-such-folder readme", 20);
    assert_eq!(missing.total_matches, 0);
    let path_only = index.search("path:empty-folder", 20);
    assert_eq!(path_only.total_matches, 1);
    assert!(
        path_only.results[0]
            .path
            .to_lowercase()
            .ends_with("\\empty-folder")
    );
    assert_eq!(index.search("path:", 20).total_matches, 0);
}

#[test]
fn sequential_parallel_auto_agree() {
    let root = fixture("scan-modes");
    let index = build_index(std::slice::from_ref(&root.path)).index;
    for query in [
        "cargo toml",
        "config json",
        ".rs",
        "path:project cargo",
        "path:sub readme",
        "cargo",
    ] {
        let mut outcomes = Vec::new();
        for (scan, limit) in [
            (ScanMode::Sequential, 20),
            (ScanMode::Parallel, 20),
            (ScanMode::Parallel, 1),
            (ScanMode::Auto, 1),
            (ScanMode::Sequential, 1),
            (ScanMode::Auto, 0),
        ] {
            let outcome = index.search_with(query, &SearchOptions { limit, scan });
            outcomes.push((
                limit,
                outcome.total_matches,
                outcome.results.len(),
                outcome.results.first().map(|h| h.id),
            ));
        }
        let totals: Vec<u64> = outcomes.iter().map(|entry| entry.1).collect();
        assert!(
            totals.windows(2).all(|pair| pair[0] == pair[1]),
            "{query}: {outcomes:?}"
        );
        for (limit, _, shown, _) in &outcomes {
            assert_eq!(
                *shown,
                (*limit).min(totals[0] as usize),
                "{query}: {outcomes:?}"
            );
        }
        for pair in outcomes.windows(2) {
            if pair[0].0 == pair[1].0 {
                assert_eq!(pair[0].3, pair[1].3, "{query}: {outcomes:?}");
            }
        }
    }
}

#[test]
fn save_load_roundtrip_and_corruption_rejection() {
    let root = fixture("persist");
    let index = build_index(std::slice::from_ref(&root.path)).index;
    let out = TempRoot::new("persist-files");
    let good = out.path.join("index.bin");
    std::fs::write(&good, b"stale index from an earlier build").unwrap();
    index.save(&good).unwrap();
    let mut partial = good.file_name().unwrap().to_os_string();
    partial.push(".partial");
    assert!(
        !good.with_file_name(partial).exists(),
        "save must rename its temporary file over the target"
    );
    let loaded = Index::load(&good).unwrap();
    assert_eq!(loaded.len(), index.len());
    assert_eq!(loaded.entries(), index.entries());
    assert_eq!(loaded.memory_bytes(), index.memory_bytes());
    assert_fixture_cargo_query(&loaded);
    assert_eq!(
        loaded.search("path:project cargo", 20),
        index.search("path:project cargo", 20)
    );

    let bytes = fs::read(&good).unwrap();
    let corrupt = |name: &str, mutate: &dyn Fn(&mut Vec<u8>)| -> PathBuf {
        let mut copy = bytes.clone();
        mutate(&mut copy);
        let path = out.path.join(name);
        fs::write(&path, copy).unwrap();
        path
    };
    let flipped = corrupt("flipped.bin", &|data| {
        let index = data.len() / 2;
        data[index] ^= 0x40;
    });
    assert!(matches!(
        Index::load(&flipped),
        Err(PersistError::ChecksumMismatch { .. })
    ));

    let bad_magic = corrupt("magic.bin", &|data| data[0] ^= 0xFF);
    assert!(matches!(
        Index::load(&bad_magic),
        Err(PersistError::InvalidFormat("bad magic"))
    ));

    let bad_version = corrupt("version.bin", &|data| data[8] = 99);
    assert!(matches!(
        Index::load(&bad_version),
        Err(PersistError::UnsupportedVersion(99))
    ));

    let mut truncated = bytes.clone();
    truncated.pop();
    let truncated_path = out.path.join("truncated.bin");
    fs::write(&truncated_path, truncated).unwrap();
    assert!(matches!(
        Index::load(&truncated_path),
        Err(PersistError::InvalidFormat(_))
    ));

    let short = out.path.join("short.bin");
    fs::write(&short, b"tiny").unwrap();
    assert!(matches!(
        Index::load(&short),
        Err(PersistError::InvalidFormat(_))
    ));

    let bad_count = corrupt("count.bin", &|data| {
        data[12..20].copy_from_slice(&(u64::MAX / 2).to_le_bytes());
    });
    assert!(matches!(
        Index::load(&bad_count),
        Err(PersistError::InvalidFormat(_))
    ));
}

#[test]
fn apply_keeps_index_consistent_and_searchable() {
    let root = fixture("apply");
    let mut index = build_index(std::slice::from_ref(&root.path)).index;
    let lock_id = index.search("cargo.lock", 20).results[0].id;
    let report = index
        .apply([
            Change::Remove { id: lock_id },
            Change::Add {
                parent: 0,
                name: "cargo-toml-draft.md".into(),
                dir: false,
                size: 5,
                mtime: 77,
            },
        ])
        .unwrap();
    assert_eq!(report.removed, 1);
    assert_eq!(report.inserted.len(), 1);
    let new_id = report.inserted[0];
    let outcome = index.search("cargo toml", 20);
    assert_eq!(outcome.total_matches, 3);
    assert!(
        outcome
            .results
            .iter()
            .all(|hit| !hit.path.to_lowercase().contains("cargo.lock"))
    );
    let draft = index.search("draft", 20);
    assert_eq!(draft.total_matches, 1);
    assert_eq!(draft.results[0].id, new_id);
    assert!(
        draft.results[0]
            .path
            .to_lowercase()
            .ends_with("\\cargo-toml-draft.md")
    );
    assert_eq!(draft.results[0].size, 5);
    assert_eq!(draft.results[0].mtime, 77);
    let updated = index
        .apply([Change::SetMeta {
            id: new_id,
            size: 9,
            mtime: 88,
        }])
        .unwrap();
    assert_eq!(updated.updated, 1);
    assert_eq!(index.search("draft", 20).results[0].size, 9);
    assert_eq!(index.entry(new_id).unwrap().parent, 0);
    assert_eq!(
        index.apply([Change::Remove { id: lock_id }]),
        Err(ApplyError::AlreadyRemoved(lock_id))
    );
    assert_eq!(index.validate(), Ok(()));

    let out = TempRoot::new("apply-persist");
    let path = out.path.join("index.bin");
    index.save(&path).unwrap();
    let loaded = Index::load(&path).unwrap();
    assert_eq!(loaded.search("cargo toml", 20).total_matches, 3);
    assert_eq!(loaded.search("cargo.lock", 20).total_matches, 0);
}

#[test]
fn build_skips_junctions() {
    let root = fixture("junction");
    root.file("target-dir/inside-marker.txt", "x");
    let link = root.path.join("junction-link");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(root.path.join("target-dir"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let Ok(status) = status else {
        return;
    };
    if !status.success() || !link.exists() {
        return;
    }
    let outcome = build_index(std::slice::from_ref(&root.path));
    assert!(
        outcome.stats.reparse_skipped >= 1,
        "stats: {:?}",
        outcome.stats
    );
    let marker = outcome.index.search("inside-marker", 20);
    assert_eq!(
        marker.total_matches, 1,
        "junction content must not be indexed twice"
    );
    let link_name = outcome.index.search("junction-link", 20);
    assert_eq!(link_name.total_matches, 0);
    assert!(
        outcome
            .index
            .entries()
            .iter()
            .all(|entry| !index_path_contains(&outcome.index, entry.parent, "junction-link"))
    );
}

fn index_path_contains(index: &Index, id: u32, needle: &str) -> bool {
    if id == saqr_find::NO_PARENT || id as usize >= index.len() {
        return false;
    }
    index
        .path_for(id)
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

#[test]
fn build_tolerates_missing_root() {
    let root = fixture("mixed-roots");
    let missing = root.path.join("does-not-exist");
    let outcome = build_index(&[missing, root.path.clone()]);
    assert_eq!(outcome.stats.other_errors, 1);
    assert!(outcome.stats.entries > 0);
    assert_fixture_cargo_query(&outcome.index);
    let empty = build_index(&[]);
    assert_eq!(empty.stats.entries, 0);
    assert_eq!(empty.index.search("anything", 20).total_matches, 0);
}
