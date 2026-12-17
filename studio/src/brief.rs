//! Short results composed only from observed actions and Windows readings.
use crate::{
    feed::Status,
    visual::{elapsed, mem},
};
use saqr::session::Recap;

pub struct Results {
    pub stats: Vec<(&'static str, String)>,
    /// A change SAQR made has no recorded ending.
    pub unconfirmed: bool,
}
impl Results {
    pub fn line(&self) -> String {
        let mut parts: Vec<_> = self
            .stats
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        if self.unconfirmed {
            parts.push("Some changes not confirmed".into());
        }
        parts.join(" | ")
    }
}
pub fn times(n: Option<u64>) -> String {
    match n {
        None => "N/A".into(),
        Some(0) => "Never".into(),
        Some(1) => "Once".into(),
        Some(n) => format!("{n} times"),
    }
}
pub fn game(r: Recap, active: bool) -> Results {
    Results {
        stats: vec![
            ("Played", elapsed(r.seconds)),
            ("Background slowed", elapsed(r.managed)),
            ("Low memory", times(r.periods)),
        ],
        unconfirmed: !active && (!r.complete || r.lowered != r.restored + r.ended + r.external),
    }
}
pub fn overview(s: &Status) -> Results {
    let i = &s.impact;
    let busy = s
        .activity
        .map_or("N/A".into(), |a| elapsed(a.busy_ms / 1000));
    Results {
        stats: vec![
            ("CPU busy", busy),
            ("Background slowed", elapsed(i.seconds)),
            ("Low memory", times(s.periods)),
        ],
        unconfirmed: i.lowered != i.restored + i.ended + i.external + s.lowered as u64,
    }
}
pub fn doing(situation: &str) -> &'static str {
    match situation {
        "Gaming" => "Gaming",
        "Developing" => "Coding",
        "Creating" => "Creating",
        "Desktop" => "Everyday use",
        "Reading" => "Reading",
        "Away" => "Away",
        _ => "",
    }
}
/// The headline, then one short fact or nothing.
pub fn current(s: &Status) -> (String, String) {
    let say = |a: &str, b: String| (a.to_string(), b);
    if let Some(note) = &s.retry {
        return say("Needs attention", note.clone());
    }
    if s.state == "Restoring" || (s.paused && s.lowered > 0) {
        return say("Restoring full speed", s.slowed().join(", "));
    }
    if s.paused {
        return say("Paused", String::new());
    }
    if s.pressure() {
        let left = format!("{} free", mem(s.current.free));
        return say("Memory is low", left);
    }
    if s.lowered > 0 {
        let first = if s.game {
            "Your game".into()
        } else {
            saqr::text::app(&s.foreground)
        };
        let first = if first.is_empty() {
            "Your app".into()
        } else {
            first
        };
        return (
            format!("{first} goes first"),
            format!("{} slowed", s.slowed().join(", ")),
        );
    }
    if let Some(note) = &s.forecast {
        return say("Memory is filling up", note.clone());
    }
    if s.state == "Ready" || s.state == "No games configured" {
        return say("Ready for your game", String::new());
    }
    if s.current.cpu.is_none() {
        return say("Starting up", String::new());
    }
    if s.busy() {
        return say("CPU is busy", "Nothing to slow down yet".into());
    }
    say("All clear", "Everything at full speed".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn recap() -> Recap {
        Recap {
            seconds: 7200,
            managed: 1080,
            periods: Some(3),
            lowered: 16,
            restored: 16,
            complete: true,
            ended: 0,
            external: 0,
        }
    }
    #[test]
    fn problems_come_before_good_news() {
        let mut s = Status::default();
        s.current.cpu = Some(10.);
        s.current.free = Some(9000);
        assert_eq!(current(&s).0, "All clear");
        s.lowered = 3;
        s.foreground = "Code.exe".into();
        s.active.push((1, 3, "node.exe".into()));
        assert_eq!(
            current(&s),
            ("VS Code goes first".into(), "Node.js slowed".into())
        );
        s.game = true;
        assert_eq!(current(&s).0, "Your game goes first");
        s.current.free = Some(2048);
        assert_eq!(current(&s), ("Memory is low".into(), "2.0 GB free".into()));
        s.paused = true;
        assert_eq!(current(&s).0, "Restoring full speed");
        s.lowered = 0;
        assert_eq!(current(&s).0, "Paused");
        s.retry = Some("Windows blocked a change".into());
        assert!(current(&s).1.contains("blocked"));
    }
    #[test]
    fn a_game_shows_results_and_admits_gaps() {
        let mut r = recap();
        let done = game(r, false);
        assert_eq!(
            done.line(),
            "Played: 2h 00m | Background slowed: 18m | Low memory: 3 times"
        );
        r.restored = 15;
        assert!(game(r, false).unconfirmed);
        assert!(!game(r, true).unconfirmed);
        r.ended = 1;
        assert!(!game(r, false).unconfirmed);
        r.complete = false;
        assert!(game(r, false).unconfirmed);
    }
    #[test]
    fn totals_count_changes_still_in_effect() {
        let mut s = Status::default();
        s.impact.lowered = 367;
        s.impact.restored = 307;
        s.impact.ended = 59;
        assert!(overview(&s).unconfirmed);
        s.lowered = 1;
        assert!(!overview(&s).unconfirmed);
        assert_eq!(times(None), "N/A");
        assert_eq!(times(Some(0)), "Never");
    }
}
