//! One shared picture of the running apps: which are in use, what they need and which may be slowed.
use crate::{
    advisor::Sample,
    identity::{Id, Proc, Rules, Workload, group, verdicts},
    live::{Live, Row},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    time::{Duration, Instant},
};

/// Listing 575 processes costs Windows 8 to 13 ms (docs/V037.md), so a one-second tick lists them
/// every other time.
const FRESH: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Scene {
    live: Live,
    procs: Vec<Proc>,
    workloads: Vec<Workload>,
    owner: HashMap<Id, usize>,
    at: Option<Instant>,
}
impl Scene {
    fn refresh(&mut self, games: &[String], now: Instant) -> io::Result<()> {
        self.at = None;
        self.live.refresh()?;
        self.procs = self.live.procs();
        self.workloads = group(&self.procs, games);
        self.owner = self
            .workloads
            .iter()
            .enumerate()
            .flat_map(|(i, w)| w.members.iter().map(move |m| (m.id, i)))
            .collect();
        self.at = Some(now);
        Ok(())
    }
    pub fn ensure(&mut self, games: &[String], now: Instant) -> io::Result<()> {
        if self.at.is_some_and(|at| now.duration_since(at) <= FRESH) {
            return Ok(());
        }
        self.refresh(games, now)
    }
    fn id(&self, pid: u32) -> Option<Id> {
        self.live.get(pid).map(|row| row.id)
    }
    fn workload(&self, pid: u32) -> Option<usize> {
        self.owner.get(&self.id(pid)?).copied()
    }
    /// Cores used by the app in front, counting its own helper processes.
    pub fn cores(&self, front: u32) -> Option<f64> {
        let app = &self.workloads[self.workload(front)?];
        app.members
            .iter()
            .filter_map(|m| self.live.get(m.id.pid)?.cores)
            .reduce(|a, b| a + b)
    }
    /// Processes SAQR may slow down now. `waiting` protects everything started from the app in
    /// front: somebody looking at a terminal is waiting for what runs in it.
    pub fn allowed(
        &self,
        approved: &[String],
        games: &[String],
        front: u32,
        recent: &[u32],
        waiting: bool,
    ) -> HashMap<u32, Id> {
        let Some(front_id) = self.id(front) else {
            return HashMap::new();
        };
        let recent: Vec<Id> = recent.iter().filter_map(|&pid| self.id(pid)).collect();
        let kept = if waiting {
            self.descendants(front)
        } else {
            HashSet::new()
        };
        verdicts(
            &self.workloads,
            &self.procs,
            &Rules::default(),
            approved,
            games,
            Some(front_id),
            &recent,
        )
        .into_iter()
        .filter(|v| v.lower && !kept.contains(&v.id.pid))
        .map(|v| (v.id.pid, v.id))
        .collect()
    }
    fn descendants(&self, front: u32) -> HashSet<u32> {
        let mut children: HashMap<u32, Vec<&Row>> = HashMap::new();
        for row in self.live.rows() {
            children.entry(row.parent).or_default().push(row);
        }
        let mut found = HashSet::from([front]);
        let mut queue = vec![front];
        while let Some(pid) = queue.pop() {
            for row in children.get(&pid).into_iter().flatten() {
                if found.insert(row.id.pid) {
                    queue.push(row.id.pid);
                }
            }
        }
        found
    }
    /// Games and apps in use are marked in use, so they are never suggested.
    pub fn samples(
        &self,
        approved: &[String],
        games: &[String],
        front: u32,
        recent: &[u32],
    ) -> Vec<Sample<'_>> {
        let used: HashSet<usize> = recent
            .iter()
            .chain([&front])
            .filter_map(|&pid| self.workload(pid))
            .collect();
        self.live
            .rows()
            .iter()
            .filter_map(|row| {
                let path = row.path.as_deref()?;
                Some(Sample {
                    path,
                    cores: row.cores?,
                    in_use: self.owner.get(&row.id).is_none_or(|w| used.contains(w))
                        || games.iter().any(|g| g.eq_ignore_ascii_case(path)),
                    approved: approved.iter().any(|a| a.eq_ignore_ascii_case(path)),
                })
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_terminal_in_front_protects_its_jobs_and_unknown_fronts_stop_everything() {
        let exe = std::env::current_exe().unwrap();
        let path = exe.to_str().unwrap().to_owned();
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "ping -n 30 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let mut scene = Scene::default();
        let me = std::process::id();
        let ping = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(50));
            scene.refresh(&[], Instant::now()).unwrap();
            scene
                .live
                .rows()
                .iter()
                .find(|r| r.parent == child.id() && r.path.is_some())
                .map(|r| (r.id.pid, r.path.as_deref().unwrap().to_owned()))
        });
        let cmd = scene.live.get(child.id()).unwrap().path.clone().unwrap();
        let (ping, ping_path) = ping.unwrap();
        let approved = [cmd.to_string(), ping_path, path];
        let free = scene.allowed(&approved, &[], me, &[], true);
        assert!(!free.contains_key(&ping) && !free.contains_key(&child.id()));
        assert!(!free.contains_key(&me));
        assert!(
            scene
                .allowed(&approved, &[], u32::MAX, &[], false)
                .is_empty()
        );
        let other = scene.allowed(&approved, &[], child.id(), &[], false);
        assert!(!other.contains_key(&child.id()));
        assert!(scene.allowed(&[], &[], me, &[], false).is_empty());
        let _ = child.kill();
        let _ = child.wait();
    }
}
