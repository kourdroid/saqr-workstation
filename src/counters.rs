//! On-demand Windows paging and private working set counters.
use std::ptr::{null, null_mut};
use windows_sys::{Win32::System::Performance::*, w};
pub struct Counters {
    query: PDH_HQUERY,
    handles: [PDH_HCOUNTER; 4],
}
impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
impl Counters {
    pub fn open() -> Option<Self> {
        Self::query(&[
            w!("\\Memory\\Pages Input/sec"),
            w!("\\Memory\\Pages Output/sec"),
            w!("\\Process(vmmemWSL)\\Working Set - Private"),
            w!("\\Process(Memory Compression)\\Working Set - Private"),
        ])
    }
    pub fn paging() -> Option<Self> {
        Self::query(&[
            w!("\\Memory\\Pages Input/sec"),
            w!("\\Memory\\Pages Output/sec"),
        ])
    }
    /// Aggregate physical disk read/write bytes per second and seconds per transfer.
    pub fn disk() -> Option<Self> {
        Self::query(&[
            w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"),
            w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"),
            w!("\\PhysicalDisk(_Total)\\Avg. Disk sec/Read"),
            w!("\\PhysicalDisk(_Total)\\Avg. Disk sec/Write"),
        ])
    }
    fn query(names: &[*const u16]) -> Option<Self> {
        unsafe {
            let mut query = null_mut();
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let mut set = Self {
                query,
                handles: [null_mut(); 4],
            };
            for (handle, &name) in set.handles.iter_mut().zip(names) {
                if PdhAddEnglishCounterW(query, name, 0, handle) != 0 {
                    *handle = null_mut();
                }
            }
            Some(set)
        }
    }
    pub fn collect(&self) -> [Option<f64>; 4] {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return [None; 4];
            }
            self.handles.map(|h| {
                let mut v = PDH_FMT_COUNTERVALUE::default();
                if h.is_null()
                    || PdhGetFormattedCounterValue(h, PDH_FMT_DOUBLE, null_mut(), &mut v) != 0
                    || v.CStatus > 1
                {
                    return None;
                }
                let x = v.Anonymous.doubleValue;
                (x.is_finite() && x >= 0.).then_some(x)
            })
        }
    }
}
