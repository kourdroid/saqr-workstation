use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

use bytemuck::{cast_slice, cast_slice_mut};

use crate::index::{Entry, Index};

const MAGIC: &[u8; 8] = b"SAQRFIDX";
const VERSION: u32 = 3;
const HEADER_LEN: usize = 44;

#[derive(Debug)]
pub enum PersistError {
    Io(std::io::Error),
    InvalidFormat(&'static str),
    UnsupportedVersion(u32),
    ChecksumMismatch { expected: u32, actual: u32 },
}

impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersistError::Io(err) => write!(f, "io error: {err}"),
            PersistError::InvalidFormat(reason) => write!(f, "invalid index file: {reason}"),
            PersistError::UnsupportedVersion(version) => {
                write!(f, "unsupported index version {version}")
            }
            PersistError::ChecksumMismatch { expected, actual } => {
                write!(
                    f,
                    "checksum mismatch: expected {expected:08x}, got {actual:08x}"
                )
            }
        }
    }
}

impl std::error::Error for PersistError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PersistError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for PersistError {
    fn from(err: std::io::Error) -> Self {
        PersistError::Io(err)
    }
}

fn put_u32(dst: &mut [u8], value: u32) {
    dst.copy_from_slice(&value.to_le_bytes());
}

fn put_u64(dst: &mut [u8], value: u64) {
    dst.copy_from_slice(&value.to_le_bytes());
}

fn get_u32(src: &[u8]) -> u32 {
    u32::from_le_bytes([src[0], src[1], src[2], src[3]])
}

fn get_u64(src: &[u8]) -> u64 {
    u64::from_le_bytes([
        src[0], src[1], src[2], src[3], src[4], src[5], src[6], src[7],
    ])
}

fn encode_header(
    entry_count: u64,
    unique_count: u64,
    arena_len: u64,
    checksum: u32,
) -> [u8; HEADER_LEN] {
    let mut header = [0u8; HEADER_LEN];
    header[0..8].copy_from_slice(MAGIC);
    put_u32(&mut header[8..12], VERSION);
    put_u64(&mut header[12..20], entry_count);
    put_u64(&mut header[20..28], unique_count);
    put_u64(&mut header[28..36], arena_len);
    put_u32(&mut header[36..40], checksum);
    header
}

impl Index {
    pub fn save(&self, path: &Path) -> Result<(), PersistError> {
        self.validate().map_err(PersistError::InvalidFormat)?;
        let entry_bytes: &[u8] = cast_slice(&self.entries);
        let unique_off_bytes: &[u8] = cast_slice(&self.unique_off);
        let unique_head_bytes: &[u8] = cast_slice(&self.unique_head);
        let next_same_bytes: &[u8] = cast_slice(&self.next_same);
        let mut hasher = crc32fast::Hasher::new();
        for section in [
            entry_bytes,
            unique_off_bytes,
            unique_head_bytes,
            next_same_bytes,
            &self.names,
            &self.folded,
        ] {
            hasher.update(section);
        }
        let checksum = hasher.finalize();
        let header = encode_header(
            self.entries.len() as u64,
            self.unique_off.len() as u64,
            self.names.len() as u64,
            checksum,
        );
        let temp = temp_path(path);
        let written = (|| -> std::io::Result<()> {
            let file = File::create(&temp)?;
            let mut writer = BufWriter::with_capacity(1 << 20, file);
            writer.write_all(&header)?;
            for section in [
                entry_bytes,
                unique_off_bytes,
                unique_head_bytes,
                next_same_bytes,
                &self.names,
                &self.folded,
            ] {
                writer.write_all(section)?;
            }
            let file = writer.into_inner().map_err(|error| error.into_error())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp, path)
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(error.into());
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Index, PersistError> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_LEN as u64 {
            return Err(PersistError::InvalidFormat(
                "file is shorter than the header",
            ));
        }
        let mut header = [0u8; HEADER_LEN];
        file.read_exact(&mut header)?;
        if &header[0..8] != MAGIC {
            return Err(PersistError::InvalidFormat("bad magic"));
        }
        let version = get_u32(&header[8..12]);
        if version != VERSION {
            return Err(PersistError::UnsupportedVersion(version));
        }
        let entry_count = get_u64(&header[12..20]);
        let unique_count = get_u64(&header[20..28]);
        let arena_len = get_u64(&header[28..36]);
        let checksum = get_u32(&header[36..40]);
        let entry_count = usize::try_from(entry_count)
            .map_err(|_| PersistError::InvalidFormat("entry count overflow"))?;
        let unique_count = usize::try_from(unique_count)
            .map_err(|_| PersistError::InvalidFormat("unique count overflow"))?;
        let arena_len = usize::try_from(arena_len)
            .map_err(|_| PersistError::InvalidFormat("arena length overflow"))?;
        if entry_count > u32::MAX as usize || unique_count > u32::MAX as usize {
            return Err(PersistError::InvalidFormat("too many entries"));
        }
        if arena_len > u32::MAX as usize {
            return Err(PersistError::InvalidFormat("arena is too large"));
        }
        if unique_count > entry_count {
            return Err(PersistError::InvalidFormat(
                "more unique names than entries",
            ));
        }
        let entry_bytes_len = entry_count
            .checked_mul(std::mem::size_of::<Entry>())
            .ok_or(PersistError::InvalidFormat("entry section size overflow"))?;
        let table_bytes_len = unique_count
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or(PersistError::InvalidFormat("name table size overflow"))?;
        let next_same_bytes_len = entry_count
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or(PersistError::InvalidFormat("link section size overflow"))?;
        let arenas_bytes_len = arena_len
            .checked_mul(2)
            .ok_or(PersistError::InvalidFormat("arena section size overflow"))?;
        let payload_len = entry_bytes_len
            .checked_add(table_bytes_len)
            .and_then(|n| n.checked_add(table_bytes_len))
            .and_then(|n| n.checked_add(next_same_bytes_len))
            .and_then(|n| n.checked_add(arenas_bytes_len))
            .ok_or(PersistError::InvalidFormat("payload size overflow"))?;
        let expected_len = (HEADER_LEN as u64)
            .checked_add(payload_len as u64)
            .ok_or(PersistError::InvalidFormat("file size overflow"))?;
        if file_len != expected_len {
            return Err(PersistError::InvalidFormat(
                "file length does not match header",
            ));
        }
        let mut entries = vec![Entry::default(); entry_count];
        file.read_exact(cast_slice_mut(&mut entries))?;
        let mut unique_off = vec![0u32; unique_count];
        file.read_exact(cast_slice_mut(&mut unique_off))?;
        let mut unique_head = vec![0u32; unique_count];
        file.read_exact(cast_slice_mut(&mut unique_head))?;
        let mut next_same = vec![0u32; entry_count];
        file.read_exact(cast_slice_mut(&mut next_same))?;
        let mut names = vec![0u8; arena_len];
        file.read_exact(&mut names)?;
        let mut folded = vec![0u8; arena_len];
        file.read_exact(&mut folded)?;
        let mut hasher = crc32fast::Hasher::new();
        for section in [
            cast_slice::<Entry, u8>(&entries),
            cast_slice::<u32, u8>(&unique_off),
            cast_slice::<u32, u8>(&unique_head),
            cast_slice::<u32, u8>(&next_same),
            &names,
            &folded,
        ] {
            hasher.update(section);
        }
        let actual = hasher.finalize();
        if actual != checksum {
            return Err(PersistError::ChecksumMismatch {
                expected: checksum,
                actual,
            });
        }
        let index = Index {
            entries,
            names,
            folded,
            unique_off,
            unique_head,
            next_same,
        };
        index.validate().map_err(PersistError::InvalidFormat)?;
        Ok(index)
    }
}

fn temp_path(path: &Path) -> std::path::PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".partial");
    path.with_file_name(name)
}
