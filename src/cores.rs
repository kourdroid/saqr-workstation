use std::{
    mem::size_of,
    os::windows::io::{AsRawHandle, OwnedHandle},
    sync::OnceLock,
};
use windows_sys::Win32::System::{
    SystemInformation::{
        CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
    },
    Threading::{GetThreadSelectedCpuSets, SetThreadSelectedCpuSets},
};

fn system_sets() -> &'static [(u32, u8)] {
    static SETS: OnceLock<Vec<(u32, u8)>> = OnceLock::new();
    SETS.get_or_init(read_system_sets)
}

fn read_system_sets() -> Vec<(u32, u8)> {
    let mut needed = 0u32;
    unsafe {
        GetSystemCpuSetInformation(
            std::ptr::null_mut(),
            0,
            &mut needed,
            std::ptr::null_mut(),
            0,
        );
    }
    if needed == 0 {
        return Vec::new();
    }
    let count = (needed as usize).div_ceil(size_of::<SYSTEM_CPU_SET_INFORMATION>());
    let mut buffer = vec![SYSTEM_CPU_SET_INFORMATION::default(); count];
    let bytes = (buffer.len() * size_of::<SYSTEM_CPU_SET_INFORMATION>()) as u32;
    let mut returned = 0u32;
    if unsafe {
        GetSystemCpuSetInformation(
            buffer.as_mut_ptr(),
            bytes,
            &mut returned,
            std::ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Vec::new();
    }
    let total = (returned as usize).min(bytes as usize);
    let base = buffer.as_ptr().cast::<u8>();
    let mut offset = 0usize;
    let mut sets = Vec::new();
    while offset + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= total {
        let info = unsafe {
            base.add(offset)
                .cast::<SYSTEM_CPU_SET_INFORMATION>()
                .read_unaligned()
        };
        let size = info.Size as usize;
        if size < size_of::<SYSTEM_CPU_SET_INFORMATION>() || offset + size > total {
            break;
        }
        if info.Type == CpuSetInformation {
            let cpu = unsafe { info.Anonymous.CpuSet };
            sets.push((cpu.Id, cpu.EfficiencyClass));
        }
        offset += size;
    }
    sets
}

pub fn lowest_class_ids(sets: &[(u32, u8)]) -> Vec<u32> {
    let Some(lowest) = sets.iter().map(|&(_, class)| class).min() else {
        return Vec::new();
    };
    if sets.iter().all(|&(_, class)| class == lowest) {
        return Vec::new();
    }
    sets.iter()
        .filter(|&&(_, class)| class == lowest)
        .map(|&(id, _)| id)
        .collect()
}

pub fn placed_by_saqr(selected: &[u32], efficiency: &[u32]) -> bool {
    !selected.is_empty()
        && !efficiency.is_empty()
        && selected.iter().all(|id| efficiency.contains(id))
}

pub fn efficiency_sets() -> Vec<u32> {
    static EFFICIENCY: OnceLock<Vec<u32>> = OnceLock::new();
    EFFICIENCY
        .get_or_init(|| lowest_class_ids(system_sets()))
        .clone()
}

pub fn all_sets() -> Vec<u32> {
    system_sets().iter().map(|&(id, _)| id).collect()
}

pub fn selected_sets(thread: &OwnedHandle) -> Vec<u32> {
    let handle = thread.as_raw_handle();
    let mut needed = 0u32;
    unsafe {
        GetThreadSelectedCpuSets(handle, std::ptr::null_mut(), 0, &mut needed);
    }
    if needed == 0 {
        return Vec::new();
    }
    let mut ids = vec![0u32; needed as usize];
    let mut returned = 0u32;
    if unsafe {
        GetThreadSelectedCpuSets(handle, ids.as_mut_ptr(), ids.len() as u32, &mut returned)
    } == 0
    {
        return Vec::new();
    }
    ids.truncate((returned as usize).min(ids.len()));
    ids
}

pub fn select_sets(thread: &OwnedHandle, ids: &[u32]) -> bool {
    unsafe { SetThreadSelectedCpuSets(thread.as_raw_handle(), ids.as_ptr(), ids.len() as u32) != 0 }
}

pub fn clear_sets(thread: &OwnedHandle) -> bool {
    unsafe { SetThreadSelectedCpuSets(thread.as_raw_handle(), std::ptr::null(), 0) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowest_class_ids_only_for_hybrid() {
        assert_eq!(
            lowest_class_ids(&[(10, 1), (11, 0), (12, 1), (13, 0)]),
            vec![11, 13]
        );
        assert_eq!(
            lowest_class_ids(&[(0, 0), (1, 0), (2, 0)]),
            Vec::<u32>::new()
        );
        assert_eq!(lowest_class_ids(&[]), Vec::<u32>::new());
    }

    #[test]
    fn only_a_subset_of_the_efficiency_cores_counts_as_placed() {
        assert!(placed_by_saqr(&[264, 265], &[264, 265, 266, 267]));
        assert!(!placed_by_saqr(&[256, 264], &[264, 265, 266, 267]));
        assert!(!placed_by_saqr(&[], &[264, 265]));
        assert!(!placed_by_saqr(&[0, 1], &[]));
    }
}
