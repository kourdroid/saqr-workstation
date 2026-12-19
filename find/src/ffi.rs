//! Windows directory enumeration via ntdll. All unsafe code lives here.

use std::ffi::OsStr;
use std::mem::{offset_of, size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    FileDirectoryInformation, NtOpenFile, NtQueryDirectoryFile,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, NTSTATUS, OBJ_CASE_INSENSITIVE, STATUS_ACCESS_DENIED,
    STATUS_NO_MORE_FILES, STATUS_NO_SUCH_FILE, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileAttributesW, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const FILE_LIST_DIRECTORY: u32 = 0x0001;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const DOT: u16 = b'.' as u16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    Denied,
    NotFound,
    Reparse,
    NotDirectory,
    Other(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Denied,
    Other(u32),
}

impl ReadError {
    pub fn is_denied(self) -> bool {
        matches!(self, ReadError::Denied)
    }
}

pub struct DirHandle {
    raw: usize,
}

impl Drop for DirHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.raw as HANDLE);
        }
    }
}

fn handle_to_raw(handle: HANDLE) -> Option<usize> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(handle as usize)
    }
}

pub fn open_root(path: &OsStr) -> Result<DirHandle, OpenError> {
    let wide: Vec<u16> = path.encode_wide().chain(std::iter::once(0)).collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return Err(map_win32(unsafe { GetLastError() }));
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(OpenError::Reparse);
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(OpenError::NotDirectory);
    }
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    match handle_to_raw(handle) {
        Some(raw) => Ok(DirHandle { raw }),
        None => Err(map_win32(unsafe { GetLastError() })),
    }
}

pub fn open_child(parent: &DirHandle, name_utf16: &[u16]) -> Result<DirHandle, OpenError> {
    let byte_len = name_utf16
        .len()
        .checked_mul(2)
        .filter(|n| *n <= u16::MAX as usize);
    let Some(byte_len) = byte_len else {
        return Err(OpenError::Other(0));
    };
    let unicode = UNICODE_STRING {
        Length: byte_len as u16,
        MaximumLength: byte_len as u16,
        Buffer: name_utf16.as_ptr() as *mut u16,
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.raw as HANDLE,
        ObjectName: &unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut iosb: IO_STATUS_BLOCK = unsafe { zeroed() };
    let mut handle: HANDLE = null_mut();
    let status = unsafe {
        NtOpenFile(
            &mut handle,
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            &attrs,
            &mut iosb,
            FILE_SHARE_ALL,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        )
    };
    if status >= 0 {
        return match handle_to_raw(handle) {
            Some(raw) => Ok(DirHandle { raw }),
            None => Err(OpenError::Other(status as u32)),
        };
    }
    match status as u32 {
        x if x == STATUS_ACCESS_DENIED as u32 => Err(OpenError::Denied),
        x if x == STATUS_NO_SUCH_FILE as u32 || x == 0xC000_0034 => Err(OpenError::NotFound),
        x => Err(OpenError::Other(x)),
    }
}

fn map_win32(code: u32) -> OpenError {
    if code == ERROR_ACCESS_DENIED {
        OpenError::Denied
    } else if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
        OpenError::NotFound
    } else {
        OpenError::Other(code)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RawEntry {
    pub name_off: u32,
    pub name_len: u16,
    pub attributes: u32,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Default)]
pub struct DirBatch {
    pub names: Vec<u16>,
    pub entries: Vec<RawEntry>,
}

/// Reads the next batch of directory entries into `batch`.
/// Returns Ok(false) when the directory is exhausted, Err on failure.
pub fn read_dir_batch(
    handle: &DirHandle,
    buffer: &mut [u64],
    restart: bool,
    batch: &mut DirBatch,
) -> Result<bool, ReadError> {
    batch.names.clear();
    batch.entries.clear();
    let byte_len = std::mem::size_of_val(buffer);
    let Ok(byte_len_u32) = u32::try_from(byte_len) else {
        return Err(ReadError::Other(0));
    };
    let mut iosb: IO_STATUS_BLOCK = unsafe { zeroed() };
    let status: NTSTATUS = unsafe {
        NtQueryDirectoryFile(
            handle.raw as HANDLE,
            null_mut(),
            None,
            null(),
            &mut iosb,
            buffer.as_mut_ptr().cast(),
            byte_len_u32,
            FileDirectoryInformation,
            false,
            null(),
            restart,
        )
    };
    if status < 0 {
        let code = status as u32;
        if code == STATUS_NO_MORE_FILES as u32 || code == STATUS_NO_SUCH_FILE as u32 {
            return Ok(false);
        }
        if code == STATUS_ACCESS_DENIED as u32 {
            return Err(ReadError::Denied);
        }
        return Err(ReadError::Other(code));
    }
    let info_bytes = iosb.Information.min(byte_len);
    let name_field_off = offset_of!(
        windows_sys::Wdk::Storage::FileSystem::FILE_DIRECTORY_INFORMATION,
        FileName
    );
    let base = buffer.as_ptr() as *const u8;
    let mut off = 0usize;
    while off + name_field_off <= info_bytes {
        let (next_off, attrs, file_size, mtime, name_span) = unsafe {
            let info = &*(base.add(off)
                as *const windows_sys::Wdk::Storage::FileSystem::FILE_DIRECTORY_INFORMATION);
            let name_len_bytes = info.FileNameLength as usize;
            let start = off + name_field_off;
            let end = start.checked_add(name_len_bytes);
            let valid =
                name_len_bytes.is_multiple_of(2) && end.is_some_and(|end| end <= info_bytes);
            if !valid {
                (0u32, 0u32, 0u64, 0u64, None)
            } else {
                let units =
                    std::slice::from_raw_parts(base.add(start) as *const u16, name_len_bytes / 2);
                (
                    info.NextEntryOffset,
                    info.FileAttributes,
                    info.EndOfFile as u64,
                    info.LastWriteTime as u64,
                    Some(units),
                )
            }
        };
        let Some(units) = name_span else {
            return Err(ReadError::Other(0xC000_0001));
        };
        let is_dot = units.len() == 1 && units[0] == DOT;
        let is_dotdot = units.len() == 2 && units[0] == DOT && units[1] == DOT;
        if !is_dot && !is_dotdot && !units.is_empty() {
            let Ok(name_len) = u16::try_from(units.len()) else {
                return Err(ReadError::Other(0xC000_0001));
            };
            let Ok(name_off) = u32::try_from(batch.names.len()) else {
                return Err(ReadError::Other(0xC000_0001));
            };
            batch.names.extend_from_slice(units);
            batch.entries.push(RawEntry {
                name_off,
                name_len,
                attributes: attrs,
                size: file_size,
                mtime,
            });
        }
        if next_off == 0 {
            break;
        }
        let Ok(next_off) = usize::try_from(next_off) else {
            return Err(ReadError::Other(0xC000_0001));
        };
        if next_off < name_field_off
            || off
                .checked_add(next_off)
                .is_none_or(|next| next > info_bytes)
        {
            return Err(ReadError::Other(0xC000_0001));
        }
        off += next_off;
    }
    Ok(!batch.entries.is_empty())
}

pub const ATTR_DIRECTORY: u32 = FILE_ATTRIBUTE_DIRECTORY;
pub const ATTR_REPARSE_POINT: u32 = FILE_ATTRIBUTE_REPARSE_POINT;
