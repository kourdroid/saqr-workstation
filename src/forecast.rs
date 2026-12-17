//! Three consecutive five-second windows must agree. Predictions never change apps.
use crate::health::Memory;
use std::{collections::VecDeque, time::Instant};

#[derive(Default)]
pub struct Forecast {
    samples: VecDeque<(Instant, Memory)>,
    pub risk: Option<&'static str>,
}
impl Forecast {
    pub fn observe(&mut self, now: Instant, reading: Option<Memory>) {
        let Some(m) = reading else {
            *self = Self::default();
            return;
        };
        if let Some((t, old)) = self.samples.back() {
            let dt = now.duration_since(*t).as_secs_f64();
            if dt > 8. || old.limit_mib != m.limit_mib {
                self.samples.clear();
                self.risk = None;
            } else if dt < 5. {
                return;
            }
        }
        self.samples.push_back((now, m));
        if self.samples.len() > 4 {
            self.samples.pop_front();
        }
        self.risk = None;
        if self.samples.len() != 4 || m.under_pressure() {
            return;
        }
        let mut free = f64::INFINITY;
        let mut commit = f64::INFINITY;
        for ((t, a), (end, b)) in self.samples.iter().zip(self.samples.iter().skip(1)) {
            let dt = end.duration_since(*t).as_secs_f64();
            free = free.min(a.available_mib.saturating_sub(b.available_mib) as f64 / dt);
            commit = commit.min(b.commit_mib.saturating_sub(a.commit_mib) as f64 / dt);
        }
        if free >= 25.6 && m.available_mib as f64 - 5120. <= 60. * free {
            self.risk = Some(
                "Available RAM is falling fast. At this pace you could have less than 5 GiB free within a minute.",
            );
        } else if commit >= 25.6 && m.limit_mib as f64 * 0.85 - m.commit_mib as f64 <= 60. * commit
        {
            self.risk = Some(
                "Apps are requesting memory quickly. At this pace they could reach 85% of the Windows limit within a minute.",
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn ignores_a_single_jump_and_long_gaps() {
        let mut f = Forecast::default();
        let start = Instant::now();
        for (s, free, alert) in [
            (0, 8100, false),
            (5, 7000, false),
            (10, 7000, false),
            (15, 6800, false),
            (20, 6600, false),
            (25, 6400, true),
            (40, 6200, false),
        ] {
            f.observe(
                start + Duration::from_secs(s),
                Some(Memory {
                    available_mib: free,
                    commit_mib: 30000,
                    limit_mib: 40000,
                }),
            );
            assert_eq!(f.risk.is_some(), alert);
        }
    }
    #[test]
    fn stable_ram_can_hide_rising_commit() {
        let mut f = Forecast::default();
        let t = Instant::now();
        for i in 0..4 {
            f.observe(
                t + Duration::from_secs(i * 5),
                Some(Memory {
                    available_mib: 10000,
                    commit_mib: 32000 + i as usize * 150,
                    limit_mib: 40000,
                }),
            );
        }
        assert!(f.risk.unwrap().contains("85%"));
        f.observe(t, None);
        assert!(f.risk.is_none());
    }
}
