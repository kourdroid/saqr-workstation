//! Foreground notifications are hints. Always query the current window on the tray thread.
use std::{cell::Cell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentThreadId,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

pub const CHANGED: u32 = WM_APP + 5;
thread_local! {static PENDING:Cell<bool>=const { Cell::new(false) };}

pub struct Watch(HWINEVENTHOOK);
impl Watch {
    pub fn start() -> Self {
        // Out-of-context callbacks run on this message-loop thread, never in the game.
        Self(unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        })
    }
    pub fn live(&self) -> bool {
        !self.0.is_null()
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        if self.live() {
            unsafe {
                UnhookWinEvent(self.0);
            }
        }
    }
}
unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // Do not enumerate processes or mutate App from this reentrant callback.
    if !PENDING.replace(true)
        && unsafe { PostThreadMessageW(GetCurrentThreadId(), CHANGED, 0, 0) } == 0
    {
        acknowledge();
    }
}
pub fn acknowledge() {
    PENDING.set(false);
}

#[derive(PartialEq, Debug)]
pub enum Action {
    Scan,
    Restore,
    Keep,
}

pub fn decide(active: bool, eligible: bool, due: bool, pending: bool) -> Action {
    match (active, eligible) {
        (false, true) => Action::Scan,
        (true, true) if due => Action::Scan,
        (true, false) => Action::Restore,
        (false, false) if pending => Action::Restore,
        _ => Action::Keep,
    }
}
pub const SETTLE: std::time::Duration = std::time::Duration::from_secs(10);

/// A new front window can turn fullscreen without a focus event, so it is checked every second
/// for a short while.
pub fn settling(changed_at: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    changed_at.is_some_and(|at| now.saturating_duration_since(at) < SETTLE)
}

pub fn interval(live: bool, active: bool, pending: bool) -> u32 {
    if !active && pending {
        1000
    } else if active {
        crate::pressure::SAMPLE_MS
    } else if !live {
        1500
    } else {
        15000
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matched_to_matched_preserves_workers() {
        assert_eq!(decide(true, true, false, true), Action::Keep);
        assert_eq!(decide(true, true, true, true), Action::Scan);
    }
    #[test]
    fn enter_leave_retry() {
        assert_eq!(decide(false, true, false, false), Action::Scan);
        assert_eq!(decide(true, false, false, true), Action::Restore);
        assert_eq!(decide(false, false, false, true), Action::Restore);
        assert_eq!(decide(false, false, true, false), Action::Keep);
    }
    #[test]
    fn fallback_and_recovery() {
        assert_eq!(interval(false, false, false), 1500);
        assert_eq!(interval(false, true, true), 1000);
        assert_eq!(interval(true, false, true), 1000);
        assert_eq!(interval(true, true, true), 1000);
        assert_eq!(interval(true, false, false), 15000);
    }
    #[test]
    fn a_new_front_window_is_checked_every_second_for_ten_seconds() {
        let t = std::time::Instant::now();
        assert!(!settling(None, t));
        assert!(settling(Some(t), t));
        assert!(settling(
            Some(t),
            t + SETTLE - std::time::Duration::from_millis(1)
        ));
        assert!(!settling(Some(t), t + SETTLE));
        assert_eq!(interval(true, false, settling(Some(t), t)), 1000);
    }
}
