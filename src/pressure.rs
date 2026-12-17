//! Process CPU is expressed in logical cores. Host busy time is a percentage.
use saqr::brain::Tuning;
use std::time::{Duration, Instant};

pub const SAMPLE_MS: u32 = 1000;
pub const THREADS: Duration = Duration::from_secs(10);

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
    streak: u8,
    previous: Option<(Instant, u64)>,
}

impl Demand {
    pub fn sample(&mut self, now: Instant, ticks: u64, host: Option<f64>, tuning: &Tuning) {
        let Some((last, total)) = self.previous.replace((now, ticks)) else {
            return;
        };
        let elapsed = now.duration_since(last).as_secs_f64();
        let Some(delta) = ticks.checked_sub(total) else {
            *self = Self::default();
            return;
        };
        let Some(cpu) = host.filter(|_| (0.75..=3.0).contains(&elapsed)) else {
            self.restrained = false;
            self.streak = 0;
            return;
        };
        self.decide(cpu, delta as f64 / (elapsed * 10_000_000.0), tuning);
    }
    fn decide(&mut self, host: f64, cores: f64, t: &Tuning) {
        let (switch, needed) = if self.restrained {
            (
                host <= t.leave_cpu || cores <= t.leave_cores,
                t.leave_streak,
            )
        } else {
            (
                host >= t.enter_cpu && cores >= t.enter_cores,
                t.enter_streak,
            )
        };
        if !switch {
            self.streak = 0;
            return;
        }
        self.streak += 1;
        if self.streak >= needed {
            self.restrained = !self.restrained;
            self.streak = 0;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const GAME: Tuning = Tuning {
        enter_cpu: 60.,
        leave_cpu: 45.,
        enter_cores: 0.25,
        leave_cores: 0.10,
        enter_streak: 2,
        leave_streak: 4,
    };
    const WORK: Tuning = Tuning {
        enter_cpu: 75.,
        leave_cpu: 60.,
        enter_cores: 0.50,
        leave_cores: 0.20,
        enter_streak: 3,
        leave_streak: 2,
    };
    #[test]
    fn work_needs_three_readings_and_a_busy_worker() {
        let mut d = Demand::default();
        for (host, cores) in [(74.99, 4.), (99., 0.49)] {
            for _ in 0..4 {
                d.decide(host, cores, &WORK);
                assert!(!d.restrained);
            }
        }
        for n in 1..=3 {
            d.decide(75., 0.5, &WORK);
            assert_eq!(d.restrained, n == 3);
        }
        d.decide(60., 1., &WORK);
        assert!(d.restrained);
        d.decide(90., 0.20, &WORK);
        assert!(!d.restrained);
    }
    #[test]
    fn games_enter_fast_and_ignore_spikes() {
        let mut d = Demand::default();
        for _ in 0..4 {
            d.decide(95., 0.02, &GAME);
            d.decide(40., 2., &GAME);
            d.decide(99., 0.4, &GAME);
            assert!(!d.restrained);
        }
        d.decide(60., 0.25, &GAME);
        assert!(d.restrained);
    }
    #[test]
    fn games_release_only_after_four_calm_readings() {
        for relief in [(45., 1.), (95., 0.1)] {
            let mut d = Demand::default();
            d.decide(90., 1., &GAME);
            d.decide(90., 1., &GAME);
            d.decide(40., 0., &GAME);
            d.decide(50., 0.15, &GAME);
            for _ in 0..3 {
                d.decide(relief.0, relief.1, &GAME);
                assert!(d.restrained);
            }
            d.decide(relief.0, relief.1, &GAME);
            assert!(!d.restrained);
        }
    }
    #[test]
    fn timer_jitter_gaps_and_invalid_counters() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let mut d = Demand::default();
        for ms in [0, 990, 2020] {
            d.sample(at(ms), ms * 4000, Some(91.), &GAME);
        }
        assert!(d.restrained);
        d.sample(at(3030), 3030 * 4000, None, &GAME);
        assert!(!d.restrained);
        for ms in [4000, 8000, 9000] {
            d.sample(at(ms), ms * 4000, Some(91.), &GAME);
        }
        assert!(!d.restrained);
        d.sample(at(10000), 2, Some(100.), &GAME);
        assert!(d.previous.is_none());
    }
}
