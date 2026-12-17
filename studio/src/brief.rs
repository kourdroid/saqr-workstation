//! Short explanations composed only from observed actions and Windows readings.
use crate::feed::Status;
use saqr::session::Recap;

pub fn span(seconds: u64) -> String {
    fn unit(n: u64, label: &str) -> String {
        if n == 1 {
            format!("1 {label}")
        } else {
            format!("{n} {label}s")
        }
    }
    match seconds {
        0 => "less than a second".into(),
        1..60 => unit(seconds, "second"),
        60..3600 if !seconds.is_multiple_of(60) => format!(
            "{} and {}",
            unit(seconds / 60, "minute"),
            unit(seconds % 60, "second")
        ),
        60..3600 => unit(seconds / 60, "minute"),
        _ => {
            let hours = unit(seconds / 3600, "hour");
            let minutes = seconds / 60 % 60;
            if minutes == 0 {
                hours
            } else {
                format!("{hours} and {}", unit(minutes, "minute"))
            }
        }
    }
}
pub fn memory(periods: Option<u64>) -> String {
    match periods {
        None => "I couldn't read memory use.".into(),
        Some(0) => "I saw no low-memory warnings.".into(),
        Some(1) => "Memory ran low once.".into(),
        Some(2) => "Memory ran low twice.".into(),
        Some(n) => format!("Memory ran low {n} times."),
    }
}
fn actions(r: Recap, active: bool) -> String {
    if r.lowered == 0 && r.managed == 0 {
        return "I left background apps alone.".into();
    }
    let outcome = if active {
        "Some changes are still in effect."
    } else if !r.complete || r.lowered != r.restored + r.ended + r.external {
        "The record is incomplete. I can’t verify how every change ended."
    } else if r.external > 0 {
        "Another program changed some priorities. I left those alone."
    } else if r.ended > 0 && r.restored == 0 {
        "That work ended on its own. Nothing needed restoring."
    } else if r.ended > 0 {
        "Some work finished on its own. I restored the rest."
    } else {
        "I restored every change I made."
    };
    format!(
        "When the processor got busy, I gave background work a lower priority for {}. {outcome}",
        span(r.managed)
    )
}
pub fn game(r: Recap, live: bool, active: bool) -> String {
    let duration = span(r.seconds);
    let intro = if live {
        format!("Your game has been in focus for {duration}.")
    } else {
        format!("Your game was in focus for {duration}.")
    };
    format!("{intro} {} {}", actions(r, active), memory(r.periods))
}
pub fn busy_report(a: saqr::activity::Activity) -> String {
    if a.total_ms() == 0 {
        return "I’m waiting for a full processor reading while an app is in focus.".into();
    }
    if a.busy_ms == 0 {
        return "Your processor stayed below the point where I start checking for busy background apps.".into();
    }
    let first = format!("Your processor was busy for {}.", span(a.busy_ms / 1000));
    if a.helped_ms == 0 {
        format!("{first} I saw no priority changes in effect during those readings.")
    } else {
        format!(
            "{first} I gave background work a lower priority for {} of that time.",
            span(a.helped_ms / 1000)
        )
    }
}
pub fn overview(s: &Status) -> String {
    let i = &s.impact;
    let r = Recap {
        seconds: i.uptime,
        managed: i.seconds,
        lowered: i.lowered,
        restored: i.restored,
        complete: i.restored + i.ended + i.external == i.lowered,
        ended: i.ended,
        external: i.external,
        periods: s.periods,
    };
    if let Some(a) = s
        .activity
        .filter(|a| a.busy_ms > 0 && i.lowered == 0 && i.seconds == 0)
    {
        return format!(
            "Your processor was busy for {}. I left background apps alone. {}",
            span(a.busy_ms / 1000),
            memory(s.periods)
        );
    }
    format!("{} {}", actions(r, s.lowered > 0), memory(s.periods))
}
pub fn current(s: &Status) -> (String, String) {
    if let Some(note) = &s.retry {
        return ("I need to recheck a change".into(), note.clone());
    }
    if s.state == "Restoring" || (s.paused && s.lowered > 0) {
        return (
            "I’m undoing my changes".into(),
            "Some background work still has lower priority. I’ll keep trying to restore it.".into(),
        );
    }
    if s.paused {
        return ("I’m paused".into(),"I’ll keep showing you the readings. I won’t change how apps share the processor until you resume.".into());
    }
    if s.pressure() && s.lowered > 0 {
        return ("Memory is tight too".into(),"I lowered the priority of busy background work. That helps share the processor, but it doesn’t free RAM. Open Memory to see what’s growing.".into());
    }
    if s.lowered > 0 {
        let who = match s.active.as_slice() {
            [(_, _, name)] => match name.to_ascii_lowercase().as_str() {
                "node.exe" => "Node.js",
                "python.exe" | "pythonw.exe" => "Python",
                "bun.exe" => "Bun",
                _ => "background work",
            },
            _ => "background work",
        };
        let target = if s.game {
            "your game"
        } else {
            "the app you’re using"
        };
        return (
            format!("I’m making room for {target}"),
            format!(
                "The processor got busy, so I gave {who} a lower priority. That gives {target} a better chance to respond quickly."
            ),
        );
    }
    if s.state == "Ready" || s.state == "No games configured" {
        return (
            "I’m waiting for a game".into(),
            "I’ll watch for a game on your list. Until then, I’ll leave your apps alone.".into(),
        );
    }
    if s.pressure() {
        let detail = if s.checking.is_some() {
            "I’m checking which apps grew. Your apps will stay open."
        } else if s.review.is_some() {
            "Open Memory to see which apps grew in my last check. I haven’t closed anything."
        } else {
            "Open Memory to check which apps are using the most. I’ll leave them open."
        };
        return ("Memory is running low".into(), detail.into());
    }
    if let Some(note) = &s.forecast {
        return ("Memory use is rising".into(), note.clone());
    }
    if s.current.cpu.is_none() {
        return (
            "I’m checking your laptop".into(),
            "I need a processor reading before I can decide whether to step in.".into(),
        );
    }

    if s.current
        .cpu
        .is_some_and(|c| c >= f32::from(s.profile().cpu()))
    {
        return ("Your processor is busy".into(),"I’m checking whether a background app keeps using enough of it to get in your way. I’ll leave short bursts alone.".into());
    }
    let target = if s.game {
        "your game"
    } else {
        "your current app"
    };
    (
        "No changes needed right now".into(),
        format!(
            "Your processor has room for {target}. If it gets busy, I can give {target} priority over background tasks."
        ),
    )
}

pub fn day(d: &saqr::daily::Day) -> String {
    if d.observed == 0 && d.lowered == 0 {
        return "I’m collecting the first minute of readings.".into();
    }
    let mut result = format!("I watched your laptop for {}.", span(d.observed));
    if d.gaming > 0 {
        result.push_str(&format!(" Games were in focus for {}.", span(d.gaming)))
    }
    if d.managed > 0 || d.lowered > 0 {
        result.push_str(&format!(
            " I gave background tasks a lower priority for {}.",
            span(d.managed)
        ));
    } else {
        result.push_str(" I left background apps alone.")
    }
    if d.pressure > 0 {
        result.push_str(&format!(
            " Memory ran low for {} in total.",
            span(d.pressure)
        ))
    }
    if d.pressure > 0 && d.pressure > d.managed.saturating_mul(3) && d.pressure >= 60 {
        result.push_str(
            " I’d check memory first. It ran low for longer than I adjusted background work.",
        );
    }
    result
}
pub fn event(name: &str, detail: &str) -> (String, String) {
    let (title, reason) = match name {
        "Work - observing" => (
            "Watching your apps",
            "I’m checking whether background tasks are competing with the app you’re using.",
        ),
        "Game - observing" => (
            "Watching for slowdowns",
            "Gaming mode reacts sooner when your processor gets busy.",
        ),
        "Game - regulating" | "Work - regulating" => (
            "I gave background work a lower priority",
            "Your processor stayed busy and a background app was using part of it.",
        ),
        "Paused" => ("You paused SAQR", "I’ll wait for you to resume."),
        "Restoring" => (
            "Undoing my changes",
            "I’m retrying a change that hasn’t gone through yet.",
        ),
        "Game in focus" => ("You switched to a game", "A game on your list is in focus."),
        "Mode selected" => ("You changed modes", detail),
        "Released threads" if detail.starts_with("Restored") && !detail.contains(". ") => (
            "I restored normal priority",
            "Background work can compete for processor time as usual.",
        ),
        "Released threads" => (
            "Background work changed",
            "See Activity for what I could restore.",
        ),
        "Priority changed" => ("I adjusted background work", "The processor stayed busy."),
        "Ready" => (
            "Waiting for a game",
            "I’ll leave your apps alone until a game on your list is in focus.",
        ),
        _ => (name, detail),
    };
    (title.into(), reason.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_and_joint_pressure_have_distinct_explanations() {
        let mut s = Status::default();
        s.current.free = Some(2000);
        s.lowered = 1;
        assert!(current(&s).1.contains("doesn’t free RAM"));
        s.retry = Some("Windows denied access".into());
        assert!(current(&s).1.contains("denied"));
    }
    #[test]
    fn priority_and_memory_warnings_take_precedence() {
        let mut s = Status::default();
        s.current.free = Some(2400);
        assert!(current(&s).0.contains("Memory"));
        s.current.free = Some(9000);
        s.lowered = 3;
        s.active.push((1, 3, "node.exe".into()));
        assert!(current(&s).1.contains("Node.js"));
    }
    #[test]
    fn reports_only_overlap_without_claiming_a_speedup() {
        let mut a = saqr::activity::Activity::default();
        assert!(busy_report(a).contains("waiting"));
        a.focus_ms[0] = 7_200_000;
        assert!(busy_report(a).contains("below"));
        a.busy_ms = 1_800_000;
        assert!(busy_report(a).contains("no priority changes"));
        a.helped_ms = 1_080_000;
        let line = busy_report(a);
        assert!(line.contains("30 minutes") && line.contains("18 minutes of that time"));
    }
    #[test]
    fn two_hour_session_is_grounded() {
        let mut r = Recap {
            seconds: 7200,
            managed: 1080,
            periods: Some(3),
            lowered: 16,
            restored: 16,
            complete: true,
            ended: 0,
            external: 0,
        };
        let message = game(r, false, false);
        for fact in ["2 hours", "18 minutes", "restored every change", "3 times"] {
            assert!(message.contains(fact))
        }
        r.restored = 15;
        assert!(!game(r, false, false).contains("restored every"));
        r.periods = None;
        assert!(game(r, true, true).contains("still in effect"));
        assert!(game(r, true, true).contains("couldn't read"));
    }
    #[test]
    fn finished_work_does_not_raise_a_false_alarm() {
        let mut s = Status::default();
        s.impact.lowered = 367;
        s.impact.restored = 307;
        s.impact.ended = 60;
        assert!(overview(&s).contains("restored the rest"));
        s.impact.ended = 59;
        s.impact.external = 1;
        assert!(overview(&s).contains("left those alone"));
    }
    #[test]
    fn cautious_about_pauses_and_outside_changes() {
        let mut s = Status {
            paused: true,
            lowered: 1,
            ..Default::default()
        };
        assert!(current(&s).0.contains("undoing"));
        s.lowered = 0;
        assert!(current(&s).0.contains("paused"));
        s.impact.lowered = 1;
        s.impact.external = 1;
        assert!(!overview(&s).contains("restored every"));
        assert_eq!(span(3660), "1 hour and 1 minute");
        assert_eq!(memory(Some(1)), "Memory ran low once.");
    }
}
