//! Counts comparable processor intervals. No application names or paths are stored.
use crate::workload::{Profile, category};
use std::time::{Duration, Instant};

pub const GROUPS: [&str; 6] = [
    "Games",
    "Coding and builds",
    "Creative apps",
    "Virtual machines",
    "Browsing",
    "Other apps",
];
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub focus_ms: [u64; GROUPS.len()],
    pub busy_ms: u64,
    pub helped_ms: u64,
}
impl Activity {
    pub fn total_ms(&self) -> u64 {
        self.focus_ms.iter().sum()
    }
    pub fn encode(&self) -> String {
        let mut line = format!("B\t{}\t{}", self.busy_ms, self.helped_ms);
        for t in self.focus_ms {
            line.push_str(&format!("\t{t}"));
        }
        line.push('\n');
        line
    }
    pub fn parse(fields: &[&str]) -> Option<Self> {
        let [busy, helped, times @ ..] = fields else {
            return None;
        };
        if times.len() != GROUPS.len() {
            return None;
        }
        let mut report = Self {
            busy_ms: busy.parse().ok()?,
            helped_ms: helped.parse().ok()?,
            ..Self::default()
        };
        let mut total = 0u64;
        for (dest, s) in report.focus_ms.iter_mut().zip(times) {
            *dest = s.parse().ok()?;
            total = total.checked_add(*dest)?;
        }
        (report.helped_ms <= report.busy_ms && report.busy_ms <= total).then_some(report)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    group: usize,
    profile: Profile,
}
impl Focus {
    pub fn new(image: &str, game: bool, profile: Profile) -> Self {
        let group = match category(image, game) {
            "Gaming" => 0,
            "Development" | "Build tools" => 1,
            "Creative" => 2,
            "Virtualization" => 3,
            "Browser" => 4,
            _ => 5,
        };
        Self { group, profile }
    }
}
#[derive(Default)]
pub struct Tracker {
    last: Option<(Instant, Focus, bool)>,
    pub activity: Activity,
}
impl Tracker {
    // CPU covers the preceding interval. A priority change at its end only
    // applies to the next interval. Drop interrupted or stale samples.
    pub fn update(
        &mut self,
        now: Instant,
        focus: Option<Focus>,
        tick: bool,
        cpu: Option<f64>,
        lowered: bool,
    ) {
        let Some(focus) = focus else {
            self.last = None;
            return;
        };
        if !tick {
            if self
                .last
                .is_some_and(|(_, old, on)| old != focus || on != lowered)
            {
                self.last = None;
            }
            return;
        }
        let Some((start, previous, on)) = self.last.replace((now, focus, lowered)) else {
            return;
        };
        let elapsed = now.duration_since(start);
        if previous != focus || elapsed > Duration::from_secs(3) {
            return;
        }
        let Some(cpu) = cpu.filter(|v| (0.0..=100.0).contains(v)) else {
            return;
        };
        let ms = elapsed.as_millis() as u64;
        self.activity.focus_ms[focus.group] += ms;
        if cpu >= f64::from(focus.profile.cpu()) {
            self.activity.busy_ms += ms;
            if on {
                self.activity.helped_ms += ms;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_busy_time_from_actual_changes_and_recovery() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let focus = Some(Focus::new("code.exe", false, Profile::Focus));
        for (ms, cpu, on) in [
            (0, 0., false),
            (990, 85., true),
            (2010, 90., true),
            (3020, 70., false),
        ] {
            t.update(
                start + Duration::from_millis(ms),
                focus,
                true,
                Some(cpu),
                on,
            );
        }
        assert_eq!(t.activity.focus_ms[1], 3020);
        assert_eq!(t.activity.busy_ms, 2010);
        assert_eq!(t.activity.helped_ms, 1020);
        let encoded = t.activity.encode();
        assert_eq!(
            Activity::parse(&encoded.trim().split('\t').skip(1).collect::<Vec<_>>()),
            Some(t.activity)
        );
    }
    #[test]
    fn excludes_pauses_switches_missing_samples_and_sleep() {
        let mut t = Tracker::default();
        let start = Instant::now();
        let work = Some(Focus::new("code.exe", false, Profile::Work));
        let game = Some(Focus::new("game.exe", true, Profile::Gaming));
        for (s, f, tick, cpu) in [
            (0, work, true, Some(90.)),
            (1, None, false, None),
            (2, work, true, Some(91.)),
            (3, work, true, None),
            (4, game, false, None),
            (5, game, true, Some(99.)),
            (75, game, true, Some(98.)),
            (76, game, true, Some(81.)),
        ] {
            t.update(start + Duration::from_secs(s), f, tick, cpu, true);
        }
        assert_eq!(t.activity.total_ms(), 1000);
        assert_eq!(t.activity.focus_ms[0], 1000);
        assert_eq!(t.activity.helped_ms, 1000);
    }
    #[test]
    fn rejects_impossible_reports() {
        for data in [
            "1 2 3 0 0 0 0 0",
            "3 1 2 0 0 0 0 0",
            "0 0 1",
            "0 0 18446744073709551615 1 0 0 0 0",
        ] {
            assert!(Activity::parse(&data.split(' ').collect::<Vec<_>>()).is_none());
        }
    }
}
