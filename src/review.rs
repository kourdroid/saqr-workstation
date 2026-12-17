//! Bounded in-memory review. No file writes or changes to other processes.
use crate::{
    health::Memory,
    workloads::{self, Group, Snapshot},
};
use std::time::{Duration, Instant};
const MIB: u64 = 1 << 20;
pub const SECONDS: u64 = 30;
const GROWTH: u64 = 64 * MIB;
const QUIET_SIZE: u64 = 512 * MIB;

#[derive(Default)]
pub struct Trigger {
    start: Option<Instant>,
    last: Option<Instant>,
    next: Option<Instant>,
}
impl Trigger {
    pub fn observe(&mut self, now: Instant, tight: bool) -> bool {
        if !tight
            || self
                .last
                .is_some_and(|t| now.duration_since(t) > Duration::from_secs(20))
        {
            self.start = None;
        }
        self.last = Some(now);
        if !tight || self.next.is_some_and(|t| now < t) {
            return false;
        }
        let since = *self.start.get_or_insert(now);
        now.duration_since(since) >= Duration::from_secs(15)
    }
    pub fn urgent(&self, now: Instant) -> bool {
        self.next
            .is_none_or(|next| now + Duration::from_secs(480) >= next)
    }
    pub fn ready(&self, now: Instant) -> bool {
        self.next.is_none_or(|t| now >= t)
    }
    pub fn started(&mut self, now: Instant) {
        self.start = None;
        self.next = Some(now + Duration::from_secs(600));
    }
}
struct Point {
    apps: Snapshot,
    memory: Option<Memory>,
}
fn same_members(a: &Group, b: &Group) -> bool {
    a.count > 0
        && a.count == a.members.len()
        && b.count == b.members.len()
        && a.members.keys().eq(b.members.keys())
}
fn user_app(name: &str) -> bool {
    matches!(
        name,
        "brave.exe"
            | "chrome.exe"
            | "msedge.exe"
            | "firefox.exe"
            | "code.exe"
            | "blender.exe"
            | "discord.exe"
            | "slack.exe"
            | "spotify.exe"
            | "t3 code (beta).exe"
            | "t3 code.exe"
            | "photoshop.exe"
            | "adobe premiere pro.exe"
            | "idea64.exe"
            | "studio64.exe"
            | "cursor.exe"
    )
}
pub fn display(name: &str) -> String {
    match name {
        "chrome.exe" => "Chrome".into(),
        "brave.exe" => "Brave".into(),
        "firefox.exe" => "Firefox".into(),
        "node.exe" => "Node.js".into(),
        "vmmemwsl" | "vmmemwsl.exe" => "WSL".into(),
        "msedge.exe" => "Edge".into(),
        "code.exe" => "VS Code".into(),
        "t3 code (beta).exe" | "t3 code.exe" => "T3 Code".into(),
        other => other
            .trim_end_matches(".exe")
            .chars()
            .filter(|c| !c.is_control() && *c != '|')
            .take(54)
            .collect(),
    }
}
fn size(bytes: u64) -> String {
    if bytes >= 1024 * MIB {
        format!("{:.1} GiB", bytes as f64 / (1024 * MIB) as f64)
    } else {
        format!("{} MiB", bytes / MIB)
    }
}
#[derive(Debug)]
pub struct Report {
    pub available: Option<usize>,
    pub notes: Vec<String>,
    pub growth: Vec<String>,
    pub idle: Vec<Idle>,
}
#[derive(Clone, Debug)]
pub struct Idle {
    pub pid: u32,
    pub born: u64,
    pub cpu: u64,
    pub bytes: usize,
    pub name: String,
}
#[derive(Default)]
pub struct History(std::collections::VecDeque<Vec<String>>);
impl History {
    pub fn remember(&mut self, report: &mut Report) {
        if self.0.len() >= 6 {
            self.0.pop_front();
        }
        self.0.push_back(report.growth.clone());
        if let Some((n, name)) = report
            .growth
            .iter()
            .map(|app| (self.0.iter().filter(|row| row.contains(app)).count(), app))
            .filter(|(n, _)| *n >= 2)
            .max_by_key(|(n, _)| *n)
        {
            report.notes.push(format!("{} grew by at least 64 MiB in {n} of my last {} checks. If this continues, review what’s open there.",display(name),self.0.len()));
        }
    }
}
fn analyze(points: &[Point; 4]) -> Report {
    let first = &points[0];
    let last = &points[3];
    let mut rising = None;
    let mut growth = Vec::new();
    let mut idle = Vec::new();
    let mut jump = None;
    let mut promised = None;
    let mut quiet = None;
    let mut compared = 0usize;
    for (name, b) in &last.apps.groups {
        let old = first.apps.groups.get(name);
        let gain = b.resident.saturating_sub(old.map_or(0, |g| g.resident));
        let extra = b.commit.saturating_sub(old.map_or(0, |g| g.commit));
        if extra >= 128 * MIB && promised.is_none_or(|(n, _)| extra > n) {
            promised = Some((extra, name));
        }
        if gain >= GROWTH {
            growth.push(name.clone());
            if jump.is_none_or(|(n, _)| gain > n) {
                jump = Some((gain, name));
            }
        }
        let Some(seq) = points
            .iter()
            .map(|p| p.apps.groups.get(name))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if !seq.iter().all(|g| same_members(g, b)) {
            continue;
        }
        compared += 1;
        for (&(pid, born), &bytes) in &b.private {
            let id = (pid, born);
            if seq.iter().all(|g| {
                g.private
                    .get(&id)
                    .is_some_and(|&v| v >= QUIET_SIZE as usize)
            }) && let Some(&cpu) = b.members.get(&id)
                && seq[0]
                    .members
                    .get(&id)
                    .and_then(|&v| cpu.checked_sub(v))
                    .is_some_and(|delta| delta <= 3_000_000)
            {
                idle.push(Idle {
                    pid,
                    born,
                    cpu,
                    bytes,
                    name: name.clone(),
                });
            }
        }
        let a = seq[0];
        let delta = b.resident.saturating_sub(a.resident);
        if delta >= GROWTH
            && seq.windows(2).all(|v| v[1].resident >= v[0].resident + MIB)
            && rising.is_none_or(|(n, _)| delta > n)
        {
            rising = Some((delta, name));
        }
        // Classify only selected desktop apps. An idle CPU does not imply disposable memory.
        let ticks = b.members.iter().try_fold(0u64, |n, (key, cpu)| {
            n.checked_add(cpu.checked_sub(*a.members.get(key)?)?)
        });
        if user_app(name)
            && b.resident >= QUIET_SIZE
            && ticks.is_some_and(|t| t <= 3_000_000)
            && quiet.is_none_or(|(n, _)| b.resident > n)
        {
            quiet = Some((b.resident, name));
        }
    }
    let mut notes = Vec::new();
    let low = points
        .iter()
        .filter_map(|p| p.memory)
        .filter(|m| m.under_pressure())
        .count();
    let available = last.memory.map(|m| m.available_mib);
    let status = if low > 0 {
        format!("Memory ran low in {low} of 4 readings.")
    } else if points.iter().any(|p| p.memory.is_none()) {
        "Some memory readings were missing.".into()
    } else {
        "Memory stayed above the warning level.".into()
    };
    let change = match first.memory.zip(last.memory) {
        Some((a, b)) => {
            let delta = b.available_mib as i64 - a.available_mib as i64;
            if delta.unsigned_abs() < 16 {
                "Available RAM changed by less than 16 MiB.".into()
            } else {
                format!(
                    "Windows had {} {} available at the end.",
                    size(delta.unsigned_abs() * MIB),
                    if delta > 0 { "more" } else { "less" }
                )
            }
        }
        None => String::new(),
    };
    notes.push(format!("{status} {change}").trim().into());
    notes.push(match rising {
        Some((bytes, name)) => format!(
            "{} used {} more RAM, growing at every check. Check again before assuming a leak.",
            display(name),
            size(bytes)
        ),
        None if compared == 0 => {
            "I couldn’t reliably match any apps across all four readings.".into()
        }
        None => format!("I tracked {compared} app groups. None grew steadily by 64 MiB or more."),
    });
    if let Some((bytes, name)) = quiet {
        notes.push(format!("{} held {} with little processor use. If you’re done with it, save your work before closing it.",display(name),size(bytes)));
    }
    if let Some((bytes, name)) = jump
        && rising.is_none_or(|(_, app)| app != name)
    {
        notes.push(format!(
            "{} used {} more RAM at the end. That total includes helpers that started or stopped.",
            display(name),
            size(bytes)
        ));
    }
    if let Some((bytes, name)) = promised {
        notes.push(format!(
            "Windows set aside {} more memory for {}. Some may be on disk.",
            size(bytes),
            display(name)
        ));
    }
    if let Some((name, g)) = last.apps.groups.iter().max_by_key(|(_, g)| g.resident)
        && g.resident >= 1024 * MIB
    {
        notes.push(format!(
            "{} used the most private RAM I could see at the end ({}).",
            display(name),
            size(g.resident)
        ));
    }
    idle.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    Report {
        available,
        notes,
        growth,
        idle,
    }
}
pub fn run() -> std::io::Result<Report> {
    let start = Instant::now();
    let take = |n| -> std::io::Result<Point> {
        std::thread::sleep(Duration::from_secs(n).saturating_sub(start.elapsed()));
        let p = Point {
            memory: Memory::read(),
            apps: workloads::identified()?,
        };
        if start.elapsed() > Duration::from_secs(n + 3) {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(p)
    };
    Ok(analyze(&[take(0)?, take(10)?, take(20)?, take(SECONDS)?]))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(ram: u64) -> Point {
        let mut apps = Snapshot::default();
        let g = apps.groups.entry("brave.exe".into()).or_default();
        g.add((ram * MIB) as usize, 0);
        g.members.insert((42, 1), ram * 10);
        Point {
            apps,
            memory: Some(Memory {
                available_mib: 6130 - ram as usize,
                commit_mib: 60,
                limit_mib: 100,
            }),
        }
    }
    #[test]
    fn relief_needs_four_large_samples_and_little_cpu() {
        let mut p = [520, 520, 520, 520].map(sample);
        for x in &mut p {
            x.apps
                .groups
                .get_mut("brave.exe")
                .unwrap()
                .private
                .insert((42, 1), 520 << 20);
        }
        assert_eq!(analyze(&p).idle.len(), 1);
        p[1].apps
            .groups
            .get_mut("brave.exe")
            .unwrap()
            .private
            .insert((42, 1), 511 << 20);
        assert!(analyze(&p).idle.is_empty());
        p[1].apps
            .groups
            .get_mut("brave.exe")
            .unwrap()
            .private
            .insert((42, 1), 520 << 20);
        p[3].apps
            .groups
            .get_mut("brave.exe")
            .unwrap()
            .members
            .insert((42, 1), 4_000_000);
        assert!(analyze(&p).idle.is_empty());
    }
    #[test]
    fn successive_growth_and_quiet_app() {
        let p = [920, 955, 999, 1020].map(sample);
        let r = analyze(&p);
        assert!(r.notes[0].contains("1 of 4"));
        assert!(r.notes[1].contains("100 MiB"));
        assert!(r.notes[2].contains("little processor"));
    }
    #[test]
    fn pid_reuse_and_partial_visibility() {
        let mut p = [500, 545, 578, 599].map(sample);
        for members in [
            std::collections::BTreeMap::from([((42, 2), 50)]),
            Default::default(),
        ] {
            p[1].apps.groups.get_mut("brave.exe").unwrap().members = members;
            let r = analyze(&p);
            assert!(r.notes[1].contains("couldn’t"));
        }
    }
    #[test]
    fn burst_busy_and_missing_memory() {
        let mut p = [500, 505, 490, 620].map(sample);
        p[2].memory = None;
        p[3].apps
            .groups
            .get_mut("brave.exe")
            .unwrap()
            .members
            .insert((42, 1), 12_000_000);
        let r = analyze(&p);
        assert!(r.notes.iter().any(|x| x.contains("helpers")));
        assert!(r.notes[0].contains("missing"));
        assert!(r.notes[1].contains("None grew"));
    }
    #[test]
    fn changing_helpers_and_repeated_growth_are_distinct_from_a_leak() {
        let mut h = History::default();
        let mut points = [500, 550, 590, 640].map(sample);
        points[1].apps.groups.clear();
        for n in 1..=8 {
            let mut r = analyze(&points);
            h.remember(&mut r);
            assert!(r.notes.iter().any(|x| x.contains("helpers")));
            assert_eq!(r.notes.iter().any(|x| x.contains("last")), n >= 2);
            assert!(r.idle.is_empty());
        }
        assert_eq!(h.0.len(), 6);
    }
    #[test]
    fn urgent_reviews_remain_bounded() {
        let mut gate = Trigger::default();
        let t = Instant::now();
        gate.started(t);
        assert!(!gate.urgent(t + Duration::from_secs(119)));
        assert!(gate.urgent(t + Duration::from_secs(120)));
        assert!(!gate.ready(t + Duration::from_secs(120)));
    }
    #[test]
    fn sustained_load_gap_and_cooldown() {
        let mut gate = Trigger::default();
        let t = Instant::now();
        for (s, risk, expected) in [
            (0, true, false),
            (10, false, false),
            (15, true, false),
            (40, true, false),
            (53, true, false),
            (55, true, true),
            (60, true, false),
            (654, true, false),
            (655, true, false),
            (670, true, true),
        ] {
            let now = t + Duration::from_secs(s);
            assert_eq!(gate.observe(now, risk), expected);
            if expected {
                gate.started(now)
            }
        }
    }
}
