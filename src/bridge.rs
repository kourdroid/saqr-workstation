//! Session-local IPC. Only the installed sibling can read samples or request a tray action.
use crate::{health::Memory, policy::Policy};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
    UI::WindowsAndMessaging::PostMessageW,
};
#[derive(Default)]
struct Intervals {
    started: Option<Instant>,
    elapsed: Duration,
    runs: u64,
}
impl Intervals {
    fn observe(&mut self, now: Instant, active: bool) -> u64 {
        match (self.started, active) {
            (None, true) => {
                self.runs += 1;
                self.started = Some(now);
            }
            (Some(t), false) => {
                self.elapsed += now.duration_since(t);
                self.started = None;
            }
            _ => {}
        }
        (self.elapsed
            + self
                .started
                .map_or(Duration::ZERO, |t| now.duration_since(t)))
        .as_secs()
    }
}
#[test]
fn intervals_do_not_multiply_time_by_thread_count() {
    let mut a = Intervals::default();
    let t = Instant::now();
    for (sec, on, total) in [
        (0, false, 0),
        (1, true, 0),
        (4, true, 3),
        (5, false, 4),
        (9, false, 4),
        (11, true, 4),
        (13, false, 6),
    ] {
        assert_eq!(a.observe(t + Duration::from_secs(sec), on), total);
    }
    assert_eq!(a.runs, 2);
}
pub struct Bridge {
    tracker: saqr::activity::Tracker,
    periods: saqr::session::Periods,
    intervals: Intervals,
    previous: crate::policy::Changes,
    since: Instant,
    last_game: bool,
    pub controls: mpsc::Receiver<(u8, u128)>,
    data: Arc<Mutex<Feed>>,
    prior: BTreeMap<u32, (usize, String)>,
    last: String,
    last_lab: String,
    last_mode: Option<&'static str>,
    last_situation: saqr::brain::Situation,
}
#[derive(Default)]
struct Feed {
    status: String,
    history: VecDeque<String>,
    events: VecDeque<String>,
    active: String,
}
pub struct Update<'a> {
    pub focus: Option<saqr::activity::Focus>,
    pub decision: &'a saqr::brain::Decision,
    pub suggest: &'a crate::suggest::Suggest,
    pub storage: &'a saqr::storage::Monitor,
    pub review: &'a crate::memory_check::Check,
    pub sessions: &'a saqr::session::Sessions,
    pub state: &'a str,
    pub mode: &'static str,
    pub foreground: &'a str,
    pub game: bool,
    pub history_error: bool,
    pub paused: bool,
    pub lab: &'a str,
    pub frames_enabled: bool,
    pub recorder_id: u32,
    pub policy: &'a Policy,
    pub cpu: Option<f64>,
    pub memory: Option<Memory>,
    pub tick: bool,
}
fn push(buf: &mut VecDeque<String>, value: String, limit: usize) {
    if buf.len() >= limit {
        buf.pop_front();
    }
    buf.push_back(value)
}
impl Feed {
    fn encode(&self) -> String {
        let mut out = self.status.clone();
        out.push_str(&self.active);
        for s in self.history.iter().chain(self.events.iter().rev()) {
            out.push_str(s);
        }
        out
    }
}
impl Bridge {
    pub fn start(hwnd: HWND) -> Self {
        let (tx, controls) = mpsc::sync_channel(8);
        let data = Arc::new(Mutex::new(Feed::default()));
        let shared = data.clone();
        let win = hwnd as usize;
        let _ = std::thread::Builder::new()
            .name("studio".into())
            .spawn(move || serve(win, tx, shared));
        Self {
            controls,
            periods: Default::default(),
            tracker: Default::default(),
            intervals: Intervals::default(),
            previous: Default::default(),
            since: Instant::now(),
            last_game: false,
            data,
            prior: BTreeMap::new(),
            last: String::new(),
            last_lab: String::new(),
            last_mode: None,
            last_situation: Default::default(),
        }
    }
    pub fn log(&self, title: &str, detail: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if let Ok(mut feed) = self.data.lock() {
            push(
                &mut feed.events,
                format!("E\t{now}\t{title}\t{detail}\n"),
                64,
            );
        }
    }
    pub fn publish(&mut self, u: Update<'_>) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let Ok(mut feed) = self.data.lock() else {
            return;
        };
        let cpu = u.cpu.map(|x| format!("{x:.2}")).unwrap_or_default();
        let mem = u
            .memory
            .map(|m| format!("{}\t{}\t{}", m.available_mib, m.commit_mib, m.limit_mib))
            .unwrap_or_else(|| "\t\t".into());
        let p = u.policy;
        feed.status = format!(
            "S2\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            env!("CARGO_PKG_VERSION"),
            u.state,
            u.mode,
            u.paused,
            u.lab,
            p.tracked(),
            p.busy(),
            p.count(),
            p.scans,
            p.discoveries,
            cpu,
            mem,
            now,
            u.game
        );
        feed.status.push_str(&format!("F\t{}\n", u.foreground));
        self.tracker
            .update(Instant::now(), u.focus, u.tick, u.cpu, p.count() > 0);
        feed.status.push_str(&self.tracker.activity.encode());
        feed.status
            .push_str(&format!("J\t{}\t{}\n", u.frames_enabled, u.recorder_id));
        let d = u.decision;
        feed.status.push_str(&format!(
            "N\t{:?}\t{}\t{}\n",
            d.situation,
            d.tuning
                .map(|t| format!("{:.0}", t.enter_cpu))
                .unwrap_or_default(),
            d.reason
        ));
        u.suggest.publish(&mut feed.status);
        if u.focus.is_some() && d.situation != self.last_situation {
            self.last_situation = d.situation;
            if let Some(note) = situation(d.situation) {
                push(&mut feed.events, format!("E\t{now}\tAuto\t{note}\n"), 64);
            }
        }
        let c = p.changes;
        debug_assert_eq!(
            c.lowered,
            c.restored + c.external + c.ended + p.count() as u64
        );
        let seconds = self.intervals.observe(Instant::now(), p.count() > 0);
        feed.status.push_str(&u.storage.view.encode());
        u.storage.insights.publish(&mut feed.status);
        if let Some(note) = &u.storage.notice {
            push(&mut feed.events, format!("E\t{now}\tStorage\t{note}\n"), 64);
        }
        u.review.publish(&mut feed.status);
        if let Some(note) = &u.review.event {
            push(
                &mut feed.events,
                format!("E\t{now}\tMemory check\t{note}\n"),
                64,
            );
        }
        self.periods.observe(u.memory);
        if let Some(n) = self.periods.count() {
            feed.status.push_str(&format!("P\t{n}\n"));
        }
        if let Some(report) = u.sessions.live(c) {
            feed.status
                .push_str(&format!("G\t0\t{}\n", report.encode()));
        } else if let Some((end, report)) = u.sessions.latest {
            feed.status
                .push_str(&format!("G\t{end}\t{}\n", report.encode()));
        }
        if u.sessions.failed {
            feed.status.push_str("D\tgame\n");
        }
        if u.history_error {
            feed.status.push_str("D\tfailed\n");
        }
        if u.game && !self.last_game {
            push(
                &mut feed.events,
                format!(
                    "E\t{now}\tGame\tPlaying {}\n",
                    saqr::text::app(u.foreground)
                ),
                64,
            );
        }
        self.last_game = u.game;
        if p.retry.is_some() {
            feed.status
                .push_str("Z\tWindows blocked a change. Trying again.\n");
        } else if p.ledger_failed {
            feed.status
                .push_str("Z\tCannot write to the SAQR folder. Check free space.\n");
        }
        let restored = c.restored - self.previous.restored;
        let ended = c.ended - self.previous.ended;
        let external = c.external - self.previous.external;
        if restored + ended + external > 0 {
            let note = if restored > 0 {
                "Full speed restored"
            } else {
                "Background work finished"
            };
            push(
                &mut feed.events,
                format!("E\t{now}\tReleased\t{note}\n"),
                64,
            );
        }
        if c.lowered > self.previous.lowered {
            let groups = p.adjusted();
            let names: std::collections::BTreeSet<_> = groups
                .keys()
                .map(|pid| saqr::text::app(&p.worker_label(*pid)))
                .collect();
            let target = match names.len() {
                1 => names.into_iter().next().unwrap_or_default(),
                n => format!("{n} apps"),
            };
            let note = format!("Slowed {target}, CPU at {}%", u.cpu.unwrap_or(0.).round());
            push(&mut feed.events, format!("E\t{now}\tSlowed\t{note}\n"), 64);
        }
        self.previous = c;
        feed.status.push_str(&format!(
            "I\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            self.since.elapsed().as_secs(),
            self.intervals.runs,
            seconds,
            c.lowered,
            c.restored,
            c.ended,
            c.external,
        ));
        if u.tick {
            push(&mut feed.history, format!("H\t{now}\t{cpu}\t{mem}\n"), 90);
        }
        if self.last != u.state {
            let note = match (self.last.as_str(), u.state) {
                (_, "Paused") => Some("Paused"),
                ("Paused", _) => Some("Resumed"),
                _ => None,
            };
            if let Some(note) = note {
                push(&mut feed.events, format!("E\t{now}\tState\t{note}\n"), 64);
            }
            self.last = u.state.into();
        }
        if self.last_mode.replace(u.mode).is_some_and(|m| m != u.mode) {
            push(
                &mut feed.events,
                format!("E\t{now}\tMode\t{} mode\n", u.mode),
                64,
            );
        }
        if self.last_lab != u.lab {
            let note = match (self.last_lab.as_str(), u.lab) {
                (_, "armed") => Some("Waiting for your game"),
                (_, "running") => Some("Recording"),
                (_, "frames") => Some("Recording your game"),
                ("frames", "idle") => Some("Game report saved"),
                (_, "failed") => Some("Recording failed"),
                ("running", "idle") => Some("Recording saved"),
                ("armed", "idle") => Some("Recording cancelled"),
                _ => None,
            };
            if let Some(detail) = note {
                push(
                    &mut feed.events,
                    format!("E\t{now}\tRecording\t{detail}\n"),
                    64,
                )
            }
            self.last_lab = u.lab.into();
        }
        let mut next = BTreeMap::new();
        feed.active.clear();
        for (pid, n) in p.adjusted() {
            let label = self
                .prior
                .get(&pid)
                .map(|x| x.1.clone())
                .unwrap_or_else(|| p.worker_label(pid));
            if next.len() < 128 {
                feed.active.push_str(&format!("A\t{pid}\t{n}\t{label}\n"));
            }
            next.insert(pid, (n, label));
        }
        self.prior = next;
    }
}
fn situation(s: saqr::brain::Situation) -> Option<&'static str> {
    use saqr::brain::Situation::*;
    Some(match s {
        Gaming => "Switched to gaming",
        Developing => "Switched to coding",
        Creating => "Switched to creative work",
        Desktop => "Switched to everyday use",
        Reading => "Quiet moment, everything at full speed",
        Away => "You stepped away, everything at full speed",
        Unknown => return None,
    })
}
fn peer(pid: u32) -> bool {
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return false;
        }
        let _handle = OwnedHandle::from_raw_handle(raw);
        let mut path = [0u16; 4096];
        let mut n = path.len() as u32;
        QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut n) != 0
            && std::env::current_exe().is_ok_and(|exe| {
                exe.with_file_name("saqr-studio.exe")
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&String::from_utf16_lossy(&path[..n as usize]))
            })
    }
}
fn serve(hwnd: usize, tx: mpsc::SyncSender<(u8, u128)>, data: Arc<Mutex<Feed>>) {
    let name: Vec<u16> = format!(r"\\.\pipe\SAQR-Studio-v2-{}", std::process::id())
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        let raw = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            64,
            200,
            std::ptr::null(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return;
        }
        let mut pipe = File::from_raw_handle(raw);
        loop {
            if ConnectNamedPipe(raw, null_mut()) == 0 {
                match GetLastError() {
                    ERROR_PIPE_CONNECTED => (),
                    ERROR_NO_DATA => {
                        DisconnectNamedPipe(raw);
                        continue;
                    }
                    _ => return,
                }
            }
            let mut pid = 0;
            let mut cmd = [0];
            if GetNamedPipeClientProcessId(raw, &mut pid) != 0
                && peer(pid)
                && pipe.read_exact(&mut cmd).is_ok()
            {
                let mut token = [0u8; 16];
                let targeted =
                    matches!(cmd[0], b'L' | b'K' | b'Q') && pipe.read_exact(&mut token).is_ok();
                if (targeted
                    || matches!(
                        cmd[0],
                        b'P' | b'R'
                            | b'A'
                            | b'O'
                            | b'W'
                            | b'G'
                            | b'M'
                            | b'C'
                            | b'X'
                            | b'V'
                            | b'T'
                            | b'F'
                            | b'N'
                            | b'S'
                            | b'B'
                            | b'D'
                            | b'H'
                            | b'I'
                            | b'J'
                    ))
                    && tx.try_send((cmd[0], u128::from_le_bytes(token))).is_ok()
                {
                    PostMessageW(hwnd as HWND, super::CONTROL, 0, 0);
                }
                let Ok(msg) = data.lock().map(|feed| feed.encode()) else {
                    return;
                };
                if pipe.write_all(&(msg.len() as u32).to_le_bytes()).is_ok()
                    && pipe.write_all(msg.as_bytes()).is_ok()
                {
                    FlushFileBuffers(pipe.as_raw_handle());
                }
            }
            DisconnectNamedPipe(raw);
        }
    }
}
#[test]
fn bounded_activity_is_newest_first() {
    let mut f = Feed::default();
    for i in 0..100 {
        push(&mut f.events, format!("E\t{i}\n"), 64);
    }
    assert_eq!(f.events.len(), 64);
    assert!(f.encode().starts_with("E\t99\n"));
    assert!(!f.encode().contains("E\t35\n"));
}
