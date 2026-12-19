use std::fmt;

pub type EntryId = u32;

pub const NO_PARENT: u32 = u32::MAX;
pub const NO_ENTRY: u32 = u32::MAX;
pub const FLAG_DIR: u16 = 0x0001;
pub const FLAG_REMOVED: u16 = 0x0002;
pub const FLAG_ROOT: u16 = 0x0004;
pub const KNOWN_FLAGS: u16 = FLAG_DIR | FLAG_REMOVED | FLAG_ROOT;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Entry {
    pub size: u64,
    pub mtime: u64,
    pub name_off: u32,
    pub parent: u32,
    pub name_len: u16,
    pub flags: u16,
    pub reserved: u32,
}

const _: () = assert!(std::mem::size_of::<Entry>() == 32);

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.flags & FLAG_DIR != 0
    }

    pub fn is_removed(&self) -> bool {
        self.flags & FLAG_REMOVED != 0
    }

    pub fn is_root(&self) -> bool {
        self.flags & FLAG_ROOT != 0
    }

    pub fn name_end(&self) -> usize {
        self.name_off as usize + self.name_len as usize
    }
}

/// Lowercases ASCII and every Unicode letter whose lowercase form has the same
/// UTF-8 length, so the folded arena keeps the offsets of the name arena.
/// Letters whose lowercase form changes length stay as they are. Invalid UTF-8
/// is folded as ASCII only.
pub(crate) fn push_folded(src: &[u8], dst: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    let mut i = 0;
    while i < src.len() {
        let run = src[i..]
            .iter()
            .position(|b| !b.is_ascii())
            .unwrap_or(src.len() - i);
        dst.extend(src[i..i + run].iter().map(|b| b.to_ascii_lowercase()));
        i += run;
        if i == src.len() {
            break;
        }
        let width = match src[i] {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        let decoded = src
            .get(i..i + width)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| text.chars().next());
        let Some(c) = decoded else {
            dst.push(src[i]);
            i += 1;
            continue;
        };
        let mut lower = c.to_lowercase();
        let folded = match (lower.next(), lower.next()) {
            (Some(l), None) if l.len_utf8() == width => l,
            _ => c,
        };
        dst.extend_from_slice(folded.encode_utf8(&mut buf).as_bytes());
        i += width;
    }
}

pub fn fold(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    push_folded(bytes, &mut out);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Add {
        parent: EntryId,
        name: String,
        dir: bool,
        size: u64,
        mtime: u64,
    },
    Remove {
        id: EntryId,
    },
    SetMeta {
        id: EntryId,
        size: u64,
        mtime: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError {
    MissingEntry(EntryId),
    ParentNotDirectory(EntryId),
    RemovedParent(EntryId),
    AlreadyRemoved(EntryId),
    DirectoryNotEmpty(EntryId),
    RootEntry(EntryId),
    InvalidName,
    IndexFull,
    ArenaFull,
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::MissingEntry(id) => write!(f, "entry {id} does not exist"),
            ApplyError::ParentNotDirectory(id) => write!(f, "entry {id} is not a directory"),
            ApplyError::RemovedParent(id) => write!(f, "parent {id} is removed"),
            ApplyError::AlreadyRemoved(id) => write!(f, "entry {id} is already removed"),
            ApplyError::DirectoryNotEmpty(id) => write!(f, "directory {id} still has children"),
            ApplyError::RootEntry(id) => write!(f, "root anchor {id} cannot be removed"),
            ApplyError::InvalidName => f.write_str("name is not a single valid path component"),
            ApplyError::IndexFull => f.write_str("entry id space exhausted"),
            ApplyError::ArenaFull => f.write_str("name arena offset space exhausted"),
        }
    }
}

impl std::error::Error for ApplyError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub inserted: Vec<EntryId>,
    pub removed: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    pub(crate) entries: Vec<Entry>,
    pub(crate) names: Vec<u8>,
    pub(crate) folded: Vec<u8>,
    pub(crate) unique_off: Vec<u32>,
    pub(crate) unique_head: Vec<u32>,
    pub(crate) next_same: Vec<u32>,
}

impl Index {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, id: EntryId) -> Option<&Entry> {
        self.entries.get(id as usize)
    }

    pub fn name_bytes(&self, id: EntryId) -> Option<&[u8]> {
        let entry = self.entry(id)?;
        self.names.get(entry.name_off as usize..entry.name_end())
    }

    pub fn unique_name_count(&self) -> usize {
        self.unique_off.len()
    }

    pub fn memory_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<Entry>()
            + self.names.capacity()
            + self.folded.capacity()
            + (self.unique_off.capacity() + self.unique_head.capacity() + self.next_same.capacity())
                * std::mem::size_of::<u32>()
    }

    pub fn bytes_per_entry(&self) -> f64 {
        if self.entries.is_empty() {
            0.0
        } else {
            self.memory_bytes() as f64 / self.entries.len() as f64
        }
    }

    pub fn path_for(&self, id: EntryId) -> String {
        let mut buf = Vec::new();
        self.write_path(id, &mut buf);
        match String::from_utf8(buf) {
            Ok(path) => path,
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        }
    }

    pub(crate) fn write_path(&self, id: EntryId, out: &mut Vec<u8>) {
        out.clear();
        if id as usize >= self.entries.len() {
            return;
        }
        let mut chain = Vec::new();
        let mut cur = id;
        loop {
            chain.push(cur);
            let entry = &self.entries[cur as usize];
            if entry.parent == NO_PARENT {
                break;
            }
            cur = entry.parent;
        }
        for &part in chain.iter().rev() {
            let entry = &self.entries[part as usize];
            let name = &self.names[entry.name_off as usize..entry.name_end()];
            if !out.is_empty() && out.last() != Some(&b'\\') {
                out.push(b'\\');
            }
            out.extend_from_slice(name);
        }
    }

    pub(crate) fn unique_end(&self, unique_index: usize) -> usize {
        if unique_index + 1 < self.unique_off.len() {
            self.unique_off[unique_index + 1] as usize
        } else {
            self.names.len()
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if fold(&self.names) != self.folded {
            return Err("folded name arena does not match the names");
        }
        if self.names.len() != self.folded.len() {
            return Err("arena lengths differ");
        }
        let entry_count = self.entries.len();
        let unique_count = self.unique_off.len();
        if entry_count > EntryId::MAX as usize || unique_count > EntryId::MAX as usize {
            return Err("too many entries");
        }
        if self.unique_head.len() != unique_count || self.next_same.len() != entry_count {
            return Err("name table lengths differ");
        }
        if std::str::from_utf8(&self.names).is_err() {
            return Err("name arena is not UTF-8");
        }
        if unique_count == 0 {
            if entry_count != 0 || !self.names.is_empty() {
                return Err("entries exist without a name table");
            }
        } else {
            if self.unique_off[0] != 0 {
                return Err("first unique name does not start at zero");
            }
            for unique_index in 0..unique_count {
                let start = self.unique_off[unique_index] as usize;
                let end = self.unique_end(unique_index);
                if end <= start || end > self.names.len() {
                    return Err("unique name range is invalid");
                }
                if end - start > u16::MAX as usize {
                    return Err("unique name is too long");
                }
            }
        }
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.name_off as usize > self.names.len() || entry.name_end() > self.names.len() {
                return Err("entry name is out of bounds");
            }
            if entry.flags & !KNOWN_FLAGS != 0 {
                return Err("entry has unknown flags");
            }
            if entry.is_root() {
                if entry.parent != NO_PARENT || !entry.is_dir() {
                    return Err("root entry has an invalid parent");
                }
            } else if entry.parent == NO_PARENT || entry.parent as usize >= index {
                return Err("entry parent is out of order");
            }
        }
        let mut seen = vec![false; entry_count];
        for &head in &self.unique_head {
            let mut cur = head;
            while cur != NO_ENTRY {
                let index = cur as usize;
                if index >= entry_count || seen[index] {
                    return Err("name reference chain is invalid");
                }
                seen[index] = true;
                cur = self.next_same[index];
            }
        }
        if seen.iter().any(|flag| !flag) {
            return Err("entry is missing from the name table");
        }
        Ok(())
    }

    /// Applies explicit filesystem mutations. Changes are applied in order and
    /// stop at the first error, so earlier changes in the batch remain applied.
    /// Removed entries keep their id as tombstones. Directory removal requires
    /// the directory to have no live children. Added names always get a fresh
    /// name table row, so the id returned in the report is stable.
    pub fn apply(
        &mut self,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<ApplyReport, ApplyError> {
        let mut report = ApplyReport::default();
        for change in changes {
            match change {
                Change::Add {
                    parent,
                    name,
                    dir,
                    size,
                    mtime,
                } => {
                    let parent_entry = self
                        .entries
                        .get(parent as usize)
                        .ok_or(ApplyError::MissingEntry(parent))?;
                    if parent == NO_PARENT || !parent_entry.is_dir() {
                        return Err(ApplyError::ParentNotDirectory(parent));
                    }
                    if parent_entry.is_removed() {
                        return Err(ApplyError::RemovedParent(parent));
                    }
                    if name.is_empty()
                        || name == "."
                        || name == ".."
                        || name.len() > u16::MAX as usize
                        || name.bytes().any(|b| b == b'\\' || b == b'/' || b == 0)
                    {
                        return Err(ApplyError::InvalidName);
                    }
                    let new_len = self
                        .names
                        .len()
                        .checked_add(name.len())
                        .ok_or(ApplyError::ArenaFull)?;
                    if new_len > u32::MAX as usize {
                        return Err(ApplyError::ArenaFull);
                    }
                    if self.entries.len() >= EntryId::MAX as usize {
                        return Err(ApplyError::IndexFull);
                    }
                    let id = self.entries.len() as EntryId;
                    let name_off = self.names.len() as u32;
                    self.names.extend_from_slice(name.as_bytes());
                    push_folded(name.as_bytes(), &mut self.folded);
                    self.unique_off.push(name_off);
                    self.unique_head.push(id);
                    self.next_same.push(NO_ENTRY);
                    let flags = if dir { FLAG_DIR } else { 0 };
                    self.entries.push(Entry {
                        size,
                        mtime,
                        name_off,
                        parent,
                        name_len: name.len() as u16,
                        flags,
                        reserved: 0,
                    });
                    report.inserted.push(id);
                }
                Change::Remove { id } => {
                    let Some(index) = self.live_index(id)? else {
                        return Err(ApplyError::AlreadyRemoved(id));
                    };
                    let entry = &self.entries[index];
                    if entry.is_root() {
                        return Err(ApplyError::RootEntry(id));
                    }
                    if entry.is_dir() {
                        let has_children = self.entries.iter().enumerate().any(|(i, candidate)| {
                            candidate.parent == id && i != index && !candidate.is_removed()
                        });
                        if has_children {
                            return Err(ApplyError::DirectoryNotEmpty(id));
                        }
                    }
                    self.entries[index].flags |= FLAG_REMOVED;
                    report.removed += 1;
                }
                Change::SetMeta { id, size, mtime } => {
                    let index = self.live_index(id)?.ok_or(ApplyError::AlreadyRemoved(id))?;
                    self.entries[index].size = size;
                    self.entries[index].mtime = mtime;
                    report.updated += 1;
                }
            }
        }
        Ok(report)
    }

    fn live_index(&self, id: EntryId) -> Result<Option<usize>, ApplyError> {
        let index = id as usize;
        match self.entries.get(index) {
            None => Err(ApplyError::MissingEntry(id)),
            Some(entry) if entry.is_removed() => Ok(None),
            Some(_) => Ok(Some(index)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> Index {
        let mut index = Index::default();
        let root = "D:\\";
        index.names.extend_from_slice(root.as_bytes());
        push_folded(root.as_bytes(), &mut index.folded);
        index.unique_off.push(0);
        index.unique_head.push(0);
        index.next_same.push(NO_ENTRY);
        index.entries.push(Entry {
            size: 0,
            mtime: 0,
            name_off: 0,
            parent: NO_PARENT,
            name_len: root.len() as u16,
            flags: FLAG_DIR | FLAG_ROOT,
            reserved: 0,
        });
        let report = index
            .apply([
                Change::Add {
                    parent: 0,
                    name: "Projects".into(),
                    dir: true,
                    size: 0,
                    mtime: 0,
                },
                Change::Add {
                    parent: 1,
                    name: "Cargo.toml".into(),
                    dir: false,
                    size: 42,
                    mtime: 7,
                },
            ])
            .unwrap();
        assert_eq!(report.inserted, vec![1, 2]);
        index
    }

    #[test]
    fn path_reconstruction_follows_parent_links() {
        let index = sample_index();
        assert_eq!(index.path_for(0), "D:\\");
        assert_eq!(index.path_for(1), "D:\\Projects");
        assert_eq!(index.path_for(2), "D:\\Projects\\Cargo.toml");
        assert_eq!(index.validate(), Ok(()));
    }

    #[test]
    fn apply_handles_add_setmeta_and_remove() {
        let mut index = sample_index();
        let report = index
            .apply([
                Change::SetMeta {
                    id: 2,
                    size: 99,
                    mtime: 11,
                },
                Change::Add {
                    parent: 1,
                    name: "notes.txt".into(),
                    dir: false,
                    size: 1,
                    mtime: 2,
                },
            ])
            .unwrap();
        assert_eq!(report.updated, 1);
        assert_eq!(report.inserted, vec![3]);
        assert_eq!(index.entry(2).unwrap().size, 99);
        assert_eq!(index.path_for(3), "D:\\Projects\\notes.txt");
        assert_eq!(
            index.apply([Change::Remove { id: 0 }]),
            Err(ApplyError::RootEntry(0))
        );
        assert_eq!(
            index.apply([Change::Remove { id: 1 }]),
            Err(ApplyError::DirectoryNotEmpty(1))
        );
        let report = index.apply([Change::Remove { id: 3 }]).unwrap();
        assert_eq!(report.removed, 1);
        assert!(index.entry(3).unwrap().is_removed());
        assert_eq!(
            index.apply([Change::SetMeta {
                id: 3,
                size: 0,
                mtime: 0
            }]),
            Err(ApplyError::AlreadyRemoved(3))
        );
        assert_eq!(index.apply([Change::Remove { id: 2 }]).unwrap().removed, 1);
        assert_eq!(index.apply([Change::Remove { id: 1 }]).unwrap().removed, 1);
        assert_eq!(
            index.apply([Change::Remove { id: 99 }]),
            Err(ApplyError::MissingEntry(99))
        );
        assert_eq!(index.validate(), Ok(()));
    }

    #[test]
    fn apply_rejects_bad_names() {
        let mut index = sample_index();
        for bad in ["", ".", "..", "a\\b", "a/b", "a\0b"] {
            let err = index
                .apply([Change::Add {
                    parent: 1,
                    name: bad.into(),
                    dir: false,
                    size: 0,
                    mtime: 0,
                }])
                .unwrap_err();
            assert_eq!(err, ApplyError::InvalidName, "name {bad:?}");
        }
        assert_eq!(index.len(), 3);
    }

    #[test]
    fn fold_lowercases_letters_and_keeps_length() {
        assert_eq!(
            fold("Cargo.TOML Über RÉSUMÉ".as_bytes()),
            "cargo.toml über résumé".as_bytes()
        );
        assert_eq!(fold("日本語".as_bytes()), "日本語".as_bytes());
        let dotted = "İstanbul";
        assert_eq!(fold(dotted.as_bytes()).len(), dotted.len());
        assert_eq!(fold(b"\xFFAB"), b"\xFFab".to_vec());
    }
}
