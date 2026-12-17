//! Read-only machine counters shared by the tray and optional Lab.
use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::*,
        Threading::{GetProcessTimes, GetSystemTimes},
    },
};

pub fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
fn times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // Kernel time already includes idle time.
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0)
        .then(|| (ticks(idle), ticks(kernel) + ticks(user)))
}
fn busy((idle, total): (u64, u64), (new_idle, new_total): (u64, u64)) -> Option<f64> {
    let elapsed = new_total.checked_sub(total)?;
    let work = elapsed.checked_sub(new_idle.checked_sub(idle)?)?;
    (elapsed > 0).then(|| work as f64 * 100. / elapsed as f64)
}
#[derive(Default)]
pub struct Meter {
    previous: Option<(u64, u64)>,
    cpu: Option<f64>,
}
impl Meter {
    pub fn cpu(&self) -> Option<f64> {
        self.cpu
    }
    pub fn update(&mut self) {
        let current = times();
        self.cpu = self.previous.zip(current).and_then(|(a, b)| busy(a, b));
        self.previous = current;
    }
}
#[test]
fn cpu_math() {
    assert_eq!(busy((100, 200), (125, 300)), Some(75.0));
    assert_eq!(busy((0, 0), (0, 0)), None);
    assert_eq!(busy((0, 0), (40, 20)), None);
    assert_eq!(busy((11, 20), (9, 19)), None);
}

#[derive(Clone, Copy)]
pub struct Memory {
    pub available_mib: usize,
    pub commit_mib: usize,
    pub limit_mib: usize,
}
impl Memory {
    pub fn read() -> Option<Self> {
        let mut info = PERFORMANCE_INFORMATION::default();
        if unsafe { GetPerformanceInfo(&mut info, size_of::<PERFORMANCE_INFORMATION>() as u32) }
            == 0
            || info.PageSize == 0
            || info.CommitLimit == 0
        {
            return None;
        }
        let mib = |pages: usize| pages.saturating_mul(info.PageSize) >> 20;
        let limit_mib = mib(info.CommitLimit);
        (limit_mib > 0).then(|| Self {
            available_mib: mib(info.PhysicalAvailable),
            commit_mib: mib(info.CommitTotal),
            limit_mib,
        })
    }
    pub fn percent(self) -> f64 {
        self.commit_mib as f64 * 100. / self.limit_mib as f64
    }
    pub fn under_pressure(self) -> bool {
        self.available_mib < 5120 || self.percent() >= 85.
    }
    pub fn tip(self) -> String {
        let free = crate::text::size((self.available_mib as u64) << 20);
        if self.under_pressure() {
            format!("Memory low, {free} free")
        } else {
            format!("{free} free")
        }
    }
}
#[test]
fn memory_boundaries() {
    let mut m = Memory {
        available_mib: 5120,
        commit_mib: 8499,
        limit_mib: 10000,
    };
    assert!(!m.under_pressure());
    assert_eq!(m.tip(), "5.0 GB free");
    m.commit_mib += 1;
    assert!(m.under_pressure());
    m.available_mib -= 1;
    assert!(m.under_pressure());
    m.commit_mib -= 1;
    assert!(m.tip().starts_with("Memory low"));
}

/// Time since the last keyboard or mouse input in this session.
pub fn input_idle_ms() -> Option<u64> {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    (unsafe { GetLastInputInfo(&mut info) } != 0)
        .then(|| u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime)))
}

use std::os::windows::io::{AsRawHandle, OwnedHandle};
pub fn process_ticks(handle: &OwnedHandle) -> Option<u64> {
    identity_and_ticks(handle).map(|(_, cpu)| cpu)
}
pub fn identity_and_ticks(handle: &OwnedHandle) -> Option<(u64, u64)> {
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    let ok = unsafe {
        GetProcessTimes(
            handle.as_raw_handle(),
            &mut start,
            &mut end,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then(|| (ticks(start), ticks(kernel) + ticks(user)))
}
