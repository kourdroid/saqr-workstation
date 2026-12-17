//! Keep expensive maintenance from competing with the foreground or with itself.
use crate::health::Memory;
#[derive(Default, Clone, Copy)]
pub struct Load {
    pub paused: bool,
    pub playing: bool,
    pub recording: bool,
    pub cpu: Option<f64>,
    pub regulating: bool,
    pub memory: Option<Memory>,
}
#[derive(Default, Clone, Copy)]
pub struct Budget {
    pub hold: bool,
    pub defer: bool,
    pub reason: &'static str,
}
impl Load {
    fn critical(self) -> bool {
        self.memory
            .is_some_and(|m| m.available_mib < 2048 || m.percent() >= 95.)
    }
    fn busy(self) -> bool {
        self.regulating || self.cpu.is_some_and(|v| v >= 75.)
    }
    pub fn defer_review(self, storage_active: bool) -> bool {
        !self.critical() && (self.playing || self.recording || self.busy() || storage_active)
    }
    pub fn storage(self, reviewing: bool) -> Budget {
        let (hold, reason) = if self.paused {
            (true, "Paused")
        } else if self.playing {
            (true, "On hold while you play")
        } else if self.recording {
            (true, "On hold while recording")
        } else if self.critical() {
            (true, "On hold, memory is low")
        } else if reviewing {
            (true, "On hold during the memory check")
        } else if self.busy() {
            (false, "On hold, CPU is busy")
        } else if self.cpu.is_none() || self.memory.is_none() {
            (false, "Starting up")
        } else {
            (false, "")
        };
        Budget {
            hold,
            defer: !reason.is_empty(),
            reason,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn load() -> Load {
        Load {
            cpu: Some(40.),
            memory: Some(Memory {
                available_mib: 9000,
                commit_mib: 20000,
                limit_mib: 40000,
            }),
            ..Default::default()
        }
    }
    #[test]
    fn priority_and_recovery() {
        let mut l = load();
        assert!(!l.storage(false).defer);
        assert!(l.defer_review(true) && l.storage(true).hold);
        l.playing = true;
        assert!(l.defer_review(false) && l.storage(false).hold);
        l.memory.as_mut().unwrap().available_mib = 1024;
        assert!(!l.defer_review(true) && l.storage(false).hold);
        l = load();
        l.regulating = true;
        assert!(l.defer_review(false) && l.storage(false).defer && !l.storage(false).hold);
        l.regulating = false;
        l.cpu = Some(75.);
        assert!(l.defer_review(false));
        l.cpu = Some(10.);
        l.memory.as_mut().unwrap().available_mib = 4500;
        assert!(!l.defer_review(false) && !l.storage(false).defer);
    }
    #[test]
    #[ignore = "deterministic replay benchmark"]
    fn profile_coordination() {
        let start = std::time::Instant::now();
        let mut work = 0;
        for i in 0..1_000_000 {
            let mut l = load();
            l.playing = i % 4 == 0;
            l.cpu = Some(if i % 4 == 1 { 88. } else { 35. });
            let b = std::hint::black_box(l).storage(i % 4 == 2);
            work += usize::from(!b.defer);
        }
        assert_eq!(work, 250000);
        println!(
            "1M decisions in {:?}, {} eligible ticks",
            start.elapsed(),
            work
        );
    }
}
