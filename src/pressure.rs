//! Process CPU is expressed in logical cores. Host busy time is a percentage.
use saqr::workload::Profile;
use std::time::{Duration, Instant};

pub const SAMPLE_MS: u32 = 1000;
pub const DISCOVERY: Duration = Duration::from_secs(10);

// Avoid a full process walk on each CPU spike. A new worker can still be found
// quickly if the last scan returned nothing and load stays high.
#[derive(Debug, PartialEq)]
pub enum DesktopScan {
    Idle,
    Reuse,
    Discover,
}
pub fn desktop_scan(age: Option<Duration>, busy: bool, empty: bool) -> DesktopScan {
    let limit = Duration::from_secs(if empty { 2 } else { 5 });
    if age.is_some_and(|v| v < limit) {
        DesktopScan::Reuse
    } else if busy {
        DesktopScan::Discover
    } else {
        DesktopScan::Idle
    }
}
#[test]
fn bursts_reuse_a_recent_snapshot_but_never_scan_at_idle() {
    let mut age = None;
    let mut scans = 0;
    for t in 0..60u64 {
        match desktop_scan(
            age.map(|old| Duration::from_secs(t - old)),
            t % 2 == 0,
            false,
        ) {
            DesktopScan::Discover => {
                scans += 1;
                age = Some(t);
            }
            DesktopScan::Idle => age = None,
            DesktopScan::Reuse => {}
        }
    }
    assert_eq!(scans, 10);
    assert_eq!(desktop_scan(None, false, true), DesktopScan::Idle);
    assert_eq!(
        desktop_scan(Some(Duration::from_secs(2)), true, true),
        DesktopScan::Discover
    );
}

#[derive(Default)]
pub struct Demand {
    pub restrained: bool,
    pub profile: Profile,
    streak: u8,
    previous: Option<(Instant, u64)>,
}

impl Demand {
    pub fn new(profile: Profile) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }
    pub fn sample(&mut self, now: Instant, ticks: u64, host: Option<f64>) {
        let old = self.previous.replace((now, ticks));
        let Some((last, total)) = old else {
            return;
        };
        let elapsed = now.duration_since(last).as_secs_f64();
        let Some(delta) = ticks.checked_sub(total) else {
            *self = Self {
                profile: self.profile,
                ..Self::default()
            };
            return;
        };
        let Some(cpu) = host.filter(|_| (0.75..=3.0).contains(&elapsed)) else {
            self.restrained = false;
            self.streak = 0;
            return;
        };
        self.decide(cpu, delta as f64 / (elapsed * 10_000_000.0));
    }
    fn decide(&mut self, host: f64, cores: f64) {
        let switch = if self.profile != Profile::Gaming && self.restrained {
            host <= 75. || cores <= 0.20
        } else if self.profile != Profile::Gaming {
            host >= f64::from(self.profile.cpu()) && cores >= 0.50
        } else if self.restrained {
            host <= 65.0 || cores <= 0.10
        } else {
            host >= f64::from(self.profile.cpu()) && cores >= 0.25
        };
        if !switch {
            self.streak = 0;
            return;
        }
        self.streak += 1;
        // Require more sustained demand on the desktop. Games favor faster entry.
        let needed = if self.profile != Profile::Gaming {
            if self.restrained { 2 } else { 3 }
        } else if self.restrained {
            4
        } else {
            2
        };
        if self.streak == needed {
            self.restrained = !self.restrained;
            self.streak = 0;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_needs_sustained_high_demand() {
        let mut d = Demand {
            profile: Profile::Work,
            ..Demand::new(Profile::Gaming)
        };
        for _ in 0..5 {
            d.decide(89., 4.);
            d.decide(99., 0.49);
        }
        for _ in 0..2 {
            d.decide(90., 0.5);
        }
        assert!(!d.restrained);
        d.decide(90., 0.5);
        assert!(d.restrained);
        d.decide(75., 1.);
        assert!(d.restrained);
        d.decide(90., 0.20);
        assert!(!d.restrained);
        let now = Instant::now();
        d.sample(now, 10, Some(90.));
        d.sample(now + Duration::from_secs(1), 1, Some(90.));
        assert_eq!(d.profile, Profile::Work);
    }
    #[test]
    fn focus_requires_three_busy_intervals_and_an_active_worker() {
        let mut d = Demand::new(Profile::Focus);
        for (host, worker) in [(84.99, 1.), (90., 0.49)] {
            for _ in 0..4 {
                d.decide(host, worker);
                assert!(!d.restrained);
            }
        }
        for n in 1..=3 {
            d.decide(85., 0.5);
            assert_eq!(d.restrained, n == 3);
        }
        d.decide(75., 1.);
        d.decide(75., 1.);
        assert!(!d.restrained);
    }
    #[test]
    fn requires_both_and_ignores_spikes() {
        let mut d = Demand::new(Profile::Gaming);
        for _ in 0..4 {
            d.decide(95., 0.02);
            d.decide(40., 2.);
            d.decide(99., 0.4);
            assert!(!d.restrained);
        }
        d.decide(80., 0.25);
        assert!(d.restrained);
    }
    #[test]
    fn hysteresis_and_independent_release() {
        for relief in [(65., 1.), (95., 0.1)] {
            let mut d = Demand::new(Profile::Gaming);
            d.decide(90., 1.);
            d.decide(90., 1.);
            d.decide(60., 0.);
            d.decide(70., 0.15);
            for _ in 0..3 {
                d.decide(relief.0, relief.1);
                assert!(d.restrained);
            }
            d.decide(relief.0, relief.1);
            assert!(!d.restrained);
        }
    }
    #[test]
    fn timer_jitter_and_skipped_sample() {
        let mut d = Demand::new(Profile::Gaming);
        let t = Instant::now();
        for ms in [0, 990, 2020] {
            d.sample(t + Duration::from_millis(ms), ms * 4000, Some(91.));
        }
        assert!(d.restrained);
        d.sample(t + Duration::from_millis(3030), 3030 * 4000, None);
        assert!(!d.restrained);
        for ms in [4000, 8000, 9000] {
            d.sample(t + Duration::from_millis(ms), ms * 4000, Some(91.));
        }
        assert!(!d.restrained);
    }
    #[test]
    fn wall_time_and_invalid_counters() {
        let mut d = Demand::new(Profile::Gaming);
        let t = Instant::now();
        for i in 0..=2 {
            d.sample(t + Duration::from_secs(2 * i), i * 5_000_000, Some(88.));
            assert_eq!(d.restrained, i == 2);
        }
        d.sample(t + Duration::from_secs(45), 100_000_000, Some(99.));
        assert!(!d.restrained);
        d.sample(t + Duration::from_secs(47), 2, Some(100.));
        assert!(d.previous.is_none());
    }
}
