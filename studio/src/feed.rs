use saqr::workloads::{Snapshot, snapshot};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::null,
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Win32::{
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::{Pipes::*, SystemInformation::*, Threading::*},
        UI::WindowsAndMessaging::*,
    },
    w,
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn home() -> PathBuf {
    std::env::current_exe()
        .expect("executable")
        .parent()
        .unwrap()
        .to_owned()
}

#[derive(Default, Debug)]
pub struct Sample {
    pub time: u64,
    pub cpu: Option<f32>,
    pub free: Option<u64>,
    pub commit: Option<u64>,
    pub limit: Option<u64>,
}
impl Sample {
    fn parse(t: &str, v: &[&str]) -> Option<Self> {
        Some(Self {
            time: t.parse().ok()?,
            cpu: v
                .first()?
                .parse::<f32>()
                .ok()
                .filter(|x| (0.0..=100.).contains(x)),
            free: v.get(1)?.parse().ok(),
            commit: v.get(2)?.parse().ok(),
            limit: v.get(3)?.parse().ok(),
        })
    }
    pub fn ram(&self, total: u64) -> Option<f32> {
        (total > 0).then_some(total.checked_sub(self.free?)? as f32 * 100. / total as f32)
    }
    pub fn committed(&self) -> Option<f32> {
        let limit = self.limit?;
        (limit > 0).then_some(self.commit? as f32 * 100. / limit as f32)
    }
}
#[derive(Default, Debug)]
pub struct Impact {
    pub uptime: u64,
    pub runs: u64,
    pub seconds: u64,
    pub lowered: u64,
    pub restored: u64,
    pub ended: u64,
    pub external: u64,
}
#[derive(Debug)]
pub struct CheckResult {
    pub end: u64,
    pub notes: Vec<String>,
}
/// What Auto thinks is happening. No threshold means background work runs at full speed.
#[derive(Default, Debug, PartialEq)]
pub struct Auto {
    pub situation: String,
    pub enter_cpu: Option<f32>,
    pub reason: String,
}
#[derive(Debug, PartialEq)]
pub struct Suggestion {
    pub id: u128,
    pub name: String,
    pub seconds: u64,
    pub cores: f32,
    pub days: u8,
}
#[derive(Default, Debug)]
pub struct Status {
    pub auto: Auto,
    pub suggestions: Vec<Suggestion>,
    pub insights: saqr::storage::Insights,
    pub storage: saqr::storage::View,
    pub retry: Option<String>,
    pub offer: Option<(u128, String, u64)>,
    pub outcome: Option<String>,
    pub forecast: Option<String>,
    pub activity: Option<saqr::activity::Activity>,
    pub checking: Option<u64>,
    pub review: Option<CheckResult>,
    pub recap: Option<(u64, saqr::session::Recap)>,
    pub periods: Option<u64>,
    pub game_error: bool,
    pub history_error: bool,
    pub impact: Impact,
    pub version: String,
    pub state: String,
    pub mode: String,
    pub foreground: String,
    pub paused: bool,
    pub lab: String,
    pub frames_enabled: bool,
    pub recorder_id: u32,
    pub lowered: usize,
    pub current: Sample,
    pub game: bool,
    pub history: Vec<Sample>,
    pub events: Vec<(u64, String, String)>,
    pub active: Vec<(u32, usize, String)>,
}
/// Use observed samples only. Avoid projecting memory usage from transient peaks.
impl Status {
    pub fn slowed(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .active
            .iter()
            .map(|(_, _, name)| saqr::text::app(name))
            .collect();
        names.sort();
        names.dedup();
        names
    }
    pub fn busy(&self) -> bool {
        self.current
            .cpu
            .zip(self.auto.enter_cpu)
            .is_some_and(|(cpu, limit)| cpu >= limit)
    }
    pub fn pressure(&self) -> bool {
        self.current.free.is_some_and(|v| v < 5120)
            || self.current.committed().is_some_and(|v| v >= 85.)
    }
    pub fn change(&self) -> Option<(i64, u64)> {
        let end = self.current.time;
        let start = self.history.iter().find(|m| {
            end.checked_sub(m.time)
                .is_some_and(|dt| (15..=30).contains(&dt))
                && m.free.is_some()
        })?;
        Some((
            self.current.free? as i64 - start.free? as i64,
            end - start.time,
        ))
    }
    pub fn warning(&self) -> Option<String> {
        if self.pressure() {
            return Some(
                if self.current.free.is_some_and(|v| v < 5120) {
                    "Memory is low"
                } else {
                    "Close to the Windows memory limit"
                }
                .into(),
            );
        }
        if self.forecast.is_some() {
            return self.forecast.clone();
        }
        if let Some((delta, span)) = self.change()
            && delta <= -1024
            && self.current.free.is_some_and(|v| v < 8192)
        {
            return Some(format!(
                "{} used in {span}s",
                saqr::text::size((-delta) as u64 * saqr::text::MIB)
            ));
        }
        None
    }
}
#[test]
fn trends_ignore_gaps_and_missing_samples() {
    let mut s = Status::default();
    s.current.time = 90;
    s.current.free = Some(6100);
    s.history.push(Sample {
        time: 59,
        free: Some(8100),
        ..Default::default()
    });
    assert_eq!(s.change(), None);
    assert!(s.warning().is_none());
    s.history[0].time = 60;
    assert_eq!(s.change(), Some((-2000, 30)));
    assert!(s.warning().is_some());
    s.current.free = None;
    assert!(s.warning().is_none());
    s.current.commit = Some(85);
    s.current.limit = Some(100);
    assert!(s.pressure());
}
impl Status {
    pub fn parse(s: &str) -> Option<Self> {
        let mut lines = s.lines();
        let v: Vec<_> = lines.next()?.split('\t').collect();
        if v.len() != 17 || v[0] != "S2" {
            return None;
        }
        let mut data = Self {
            version: v[1].into(),
            state: v[2].into(),
            mode: v[3].into(),
            paused: v[4].parse().ok()?,
            lab: v[5].into(),
            lowered: v[8].parse().ok()?,
            current: Sample::parse(v[15], &v[11..15])?,
            game: v[16].parse().ok()?,
            ..Default::default()
        };
        for line in lines {
            let parts: Vec<_> = line.split('\t').collect();
            match parts.as_slice() {
                ["k", reason] => data.insights.reason = reason.to_string(),
                ["j", t, msg] => {
                    data.insights.reviewed = t.parse().ok()?;
                    data.insights.development = msg.to_string();
                }
                ["d", label, count, bytes, old, size] => data.insights.folders.push((
                    label.to_string(),
                    count.parse().ok()?,
                    bytes.parse().ok()?,
                    old.parse().ok()?,
                    size.parse().ok()?,
                )),
                ["dup", n, size] => {
                    data.insights.duplicates = (n.parse().ok()?, size.parse().ok()?)
                }
                ["i", state, t, msg] => {
                    data.insights.active = state.to_string();
                    data.insights.checked = t.parse().ok()?;
                    data.insights.writers = msg.to_string();
                }
                ["w", name, n] => data
                    .insights
                    .notes
                    .push((name.to_string(), n.parse().ok()?)),
                ["N", situation, enter, reason] => {
                    data.auto = Auto {
                        situation: situation.to_string(),
                        enter_cpu: if enter.is_empty() {
                            None
                        } else {
                            Some(enter.parse().ok()?)
                        },
                        reason: reason.to_string(),
                    }
                }
                ["R", id, name, seconds, cores, days] => data.suggestions.push(Suggestion {
                    id: id.parse().ok()?,
                    name: name.to_string(),
                    seconds: seconds.parse().ok()?,
                    cores: cores.parse().ok()?,
                    days: days.parse().ok()?,
                }),
                ["K", v] => data.storage = saqr::storage::View::parse(v)?,
                ["Y", note] => data.forecast = Some(note.to_string()),
                ["L", id, name, mib] => {
                    data.offer = Some((id.parse().ok()?, name.to_string(), mib.parse().ok()?))
                }
                ["U", note] => data.outcome = Some(note.to_string()),
                ["Z", msg] => data.retry = Some(msg.to_string()),
                ["J", on, id] => {
                    data.frames_enabled = on.parse().ok()?;
                    data.recorder_id = id.parse().ok()?;
                }
                ["Q", sec] => data.checking = Some(sec.parse().ok()?),
                ["V", end, _, notes] => {
                    data.review = Some(CheckResult {
                        end: end.parse().ok()?,
                        notes: notes.split('|').map(str::to_owned).collect(),
                    })
                }
                ["D", "failed"] => data.history_error = true,
                ["D", "game"] => data.game_error = true,
                ["P", n] => data.periods = Some(n.parse().ok()?),
                ["G", end, data_row] => {
                    data.recap = Some((end.parse().ok()?, saqr::session::Recap::parse(data_row)?))
                }
                [
                    "I",
                    uptime,
                    runs,
                    seconds,
                    lowered,
                    restored,
                    ended,
                    external,
                ] => {
                    data.impact = Impact {
                        uptime: uptime.parse().ok()?,
                        runs: runs.parse().ok()?,
                        seconds: seconds.parse().ok()?,
                        lowered: lowered.parse().ok()?,
                        restored: restored.parse().ok()?,
                        ended: ended.parse().ok()?,
                        external: external.parse().ok()?,
                    };
                }
                ["B", fields @ ..] => {
                    data.activity = Some(saqr::activity::Activity::parse(fields)?)
                }
                ["F", name] => data.foreground = name.to_string(),
                ["H", time, rest @ ..] => data.history.push(Sample::parse(time, rest)?),
                ["E", t, title, detail] => {
                    data.events
                        .push((t.parse().ok()?, title.to_string(), detail.to_string()))
                }
                ["A", pid, n, label] => {
                    data.active
                        .push((pid.parse().ok()?, n.parse().ok()?, label.to_string()))
                }
                _ => return None,
            }
        }
        let i = &data.impact;
        if i.lowered
            != i.restored
                .checked_add(i.external)?
                .checked_add(i.ended)?
                .checked_add(data.lowered as u64)?
        {
            return None;
        }
        Some(data)
    }
}
fn trusted(pid: u32) -> bool {
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return false;
        }
        let _guard = OwnedHandle::from_raw_handle(raw);
        let mut buf = [0u16; 4096];
        let mut n = buf.len() as u32;
        QueryFullProcessImageNameW(raw, 0, buf.as_mut_ptr(), &mut n) != 0
            && home()
                .join("SAQR.exe")
                .to_string_lossy()
                .eq_ignore_ascii_case(&String::from_utf16_lossy(&buf[..n as usize]))
    }
}
pub fn exchange(cmd: u8) -> io::Result<String> {
    send(&[cmd])
}
fn send(payload: &[u8]) -> io::Result<String> {
    let mut pid = 0;
    unsafe {
        let hwnd = FindWindowW(w!("SAQR"), null());
        if hwnd.is_null() || GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
            return Err(io::ErrorKind::NotConnected.into());
        }
    }
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(format!(r"\\.\pipe\SAQR-Studio-v2-{pid}"))?;
    let mut peer = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut peer) } == 0
        || peer != pid
        || !trusted(peer)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    pipe.write_all(payload)?;
    let mut len = [0; 4];
    pipe.read_exact(&mut len)?;
    let count = u32::from_le_bytes(len);
    if count > 131072 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0; count as usize];
    pipe.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| io::ErrorKind::InvalidData.into())
}
#[derive(Default)]
pub struct Report {
    pub frames: Option<crate::frames::Report>,
    pub name: String,
    pub heat: Option<String>,
    pub when: u64,
}
fn reports() -> Vec<Report> {
    let mut files: Vec<_> = fs::read_dir(home().join("captures"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let f = entry.path().join("summary.txt");
            Some((
                f.metadata().ok()?.modified().ok()?,
                entry.file_name().into_string().ok()?,
                f,
            ))
        })
        .collect();
    files.sort_by_key(|x| std::cmp::Reverse(x.0));
    files
        .into_iter()
        .take(10)
        .filter_map(|(time, name, path)| {
            let mut content = String::new();
            fs::File::open(&path)
                .ok()?
                .take(16384)
                .read_to_string(&mut content)
                .ok()?;
            let heat = content
                .lines()
                .find_map(|v| v.strip_prefix("GPU check | "))
                .map(str::to_owned);
            let when = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(Report {
                frames: crate::frames::read(path.parent()?, &content),
                name,
                heat,
                when,
            })
        })
        .collect()
}
#[derive(Default)]
pub struct Data {
    pub sessions: Option<Arc<Vec<(u64, saqr::session::Recap)>>>,
    pub days: Option<Arc<Vec<saqr::daily::Day>>>,
    pub receipts: Option<Arc<Vec<saqr::storage::Receipt>>>,
    pub online: bool,
    pub status: Status,
    pub total: u64,
    pub groups: Option<Arc<Snapshot>>,
    pub extra: [Option<f64>; 4],
    pub reports: Arc<Vec<Report>>,
    pub error: bool,
}
pub enum Request {
    Targeted(u8, u128),
    Control(u8),
    Page(usize),
}
fn refresh_seconds(page: usize, s: Option<&Status>) -> u64 {
    match page {
        5 => 4,
        1 | 3
            if s.is_some_and(|s| {
                s.checking.is_none()
                    && s.forecast.is_none()
                    && !s.pressure()
                    && s.current.free.is_some_and(|v| v >= 8192)
                    && s.current.committed().is_some_and(|v| v < 75.)
            }) =>
        {
            8
        }
        1 | 3 => 2,
        _ => 4,
    }
}
#[test]
fn speed_up_app_checks_only_when_needed() {
    let mut s = Status::default();
    s.current.free = Some(8900);
    s.current.limit = Some(40000);
    s.current.commit = Some(20000);
    assert_eq!(refresh_seconds(3, Some(&s)), 8);
    s.forecast = Some("rising".into());
    assert_eq!(refresh_seconds(3, Some(&s)), 2);
    s.forecast = None;
    s.current.free = Some(4500);
    assert_eq!(refresh_seconds(1, Some(&s)), 2);
}
pub fn watch() -> (mpsc::Sender<Request>, async_channel::Receiver<Data>) {
    let (tx, rx) = mpsc::channel();
    let (out, updates) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let mut m = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe {
            GlobalMemoryStatusEx(&mut m);
        }
        let mut groups = None;
        let mut days = None;
        let mut receipts = None;
        let mut sessions = None;
        let mut counters = None;
        let mut extra = [None; 4];
        let mut list = Arc::new(vec![]);
        let mut page = 0;
        let mut refresh = Instant::now();
        let mut error = false;
        loop {
            // No polling or process walks while minimized. Retain the controller history.
            let minimized = unsafe {
                let hwnd = FindWindowW(null(), w!("SAQR Studio"));
                !hwnd.is_null() && IsIconic(hwnd) != 0
            };
            if minimized {
                std::thread::sleep(Duration::from_millis(750));
                continue;
            }
            let status = exchange(b'?')
                .ok()
                .and_then(|s| Status::parse(&s))
                .filter(|s| now().saturating_sub(s.current.time) < 35);
            let cadence = refresh_seconds(page, status.as_ref());
            if cadence == 2 && refresh > Instant::now() + Duration::from_secs(2) {
                refresh = Instant::now();
            }
            if Instant::now() >= refresh {
                sessions = if page == 5 {
                    saqr::session::reports(&home()).ok().map(Arc::new)
                } else {
                    None
                };
                days = if page == 5 {
                    saqr::daily::read(&home()).ok().map(Arc::new)
                } else {
                    None
                };
                receipts = if page == 6 {
                    saqr::storage::receipts(&home()).ok().map(Arc::new)
                } else {
                    None
                };
                groups = if matches!(page, 1 | 3) {
                    if counters.is_none() {
                        counters = saqr::counters::Counters::open();
                    }
                    extra = counters
                        .as_ref()
                        .map(saqr::counters::Counters::collect)
                        .unwrap_or_default();
                    snapshot().ok().map(Arc::new)
                } else {
                    counters = None;
                    extra = [None; 4];
                    None
                };
                if page == 4 || (page == 0 && status.as_ref().is_some_and(|s| s.lab == "frames")) {
                    list = Arc::new(reports())
                }
                refresh = Instant::now() + Duration::from_secs(cadence);
            }
            if out
                .send_blocking(Data {
                    online: status.is_some(),
                    status: status.unwrap_or_default(),
                    total: m.ullTotalPhys >> 20,
                    groups: groups.clone(),
                    days: days.clone(),
                    receipts: receipts.clone(),
                    sessions: sessions.clone(),
                    extra,
                    reports: list.clone(),
                    error,
                })
                .is_err()
            {
                break;
            }
            error = false;
            let pause = if page == 5 { cadence } else { 1 };
            match rx.recv_timeout(Duration::from_secs(pause)) {
                Ok(Request::Targeted(command, id)) => {
                    let mut msg = vec![command];
                    msg.extend(id.to_le_bytes());
                    error = send(&msg).is_err();
                    std::thread::sleep(Duration::from_millis(150));
                    refresh = Instant::now();
                }
                Ok(Request::Control(c)) => {
                    error = exchange(c).is_err();
                    std::thread::sleep(Duration::from_millis(100));
                    refresh = Instant::now();
                }
                Ok(Request::Page(p)) => {
                    page = p;
                    refresh = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
    });
    (tx, updates)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_controller() {
        let data = "S2\t0.10.0\tWork - regulating\tAuto\tfalse\tidle\t3\t1\t2\t8\t3\t93.5\t8192\t12288\t24576\t100\tfalse\nI\t9\t1\t3\t4\t1\t1\t0\nH\t99\t\t8192\t12288\t24576\nA\t123\t2\tnode.exe\nE\t100\tWork\tTest\n";
        let sample=Status::parse(&format!("{data}k\tPaused\ni\t\t22\tWrite results\nw\tnode.exe\t524288\nj\t15\tComplete\nd\tDependencies\t2\t3000\t1\t2000\ndup\t2\t129\n")).unwrap().insights;
        assert_eq!(sample.notes, vec![("node.exe".into(), 524288)]);
        assert_eq!(sample.duplicates, (2, 129));
        assert_eq!(sample.folders[0].4, 2000);
        assert_eq!(sample.reason, "Paused");
        let s = Status::parse(data).unwrap();
        let report = Status::parse(&format!("{data}Q\t7\nV\t90\t6500\tone|two\n")).unwrap();
        assert_eq!(report.checking, Some(7));
        let r = report.review.unwrap();
        assert_eq!(r.notes, ["one", "two"]);
        assert_eq!(s.active[0].1, s.lowered);
        assert_eq!(s.impact.lowered, 4);
        let test = Status::parse(&format!("{data}P\t3\nG\t100\t7200,1080,3,16,16,true\n")).unwrap();
        assert_eq!(test.periods, Some(3));
        assert_eq!(test.recap.unwrap().1.managed, 1080);
        assert!(Status::parse(&format!("{data}G\t100\t7200,1080,3,16,15,true\n")).is_none());
        assert!(Status::parse(&data.replace("I\t9\t1\t3\t4", "I\t9\t1\t3\t8")).is_none());
        assert_eq!(s.current.ram(32768), Some(75.));
        assert_eq!(s.current.committed(), Some(50.));
        assert_eq!(s.history[0].cpu, None);
        assert_eq!(s.events[0].2, "Test");
        assert!(Status::parse(&data.replace("S2", "S3")).is_none());
        assert!(Status::parse("S2\t").is_none());
    }
    #[test]
    fn auto_and_suggestions_round_trip() {
        let data = "S2\t0.37.0\tWork - observing\tAuto\tfalse\tidle\t0\t0\t0\t0\t0\t80\t8192\t12288\t24576\t100\tfalse\nN\tDeveloping\t75\tYou’re working.\nR\t340282366920938463463374607431768211455\trustc\t700\t3.1\t2\n";
        let s = Status::parse(data).unwrap();
        assert!(s.busy());
        assert_eq!(s.auto.reason, "You’re working.");
        assert_eq!(s.suggestions[0].id, u128::MAX);
        let away = Status::parse(&data.replace("Developing\t75", "Away\t")).unwrap();
        assert!(!away.busy() && away.auto.enter_cpu.is_none());
        assert!(Status::parse(&data.replace("\t700\t", "\tmany\t")).is_none());
    }
    #[test]
    fn trim_offer_is_bound_to_the_reviewed_worker() {
        let data = "S2\t0.24.0\tWork - observing\tAuto\tfalse\tidle\t0\t0\t0\t0\t0\t10\t8192\t12288\t24576\t100\tfalse\nI\t9\t0\t0\t0\t0\t0\t0\nL\t2400000000000000000000\tNode.js\t531\nU\tSkipped\n";
        let s = Status::parse(data).unwrap();
        assert_eq!(s.offer.unwrap().0, 2400000000000000000000);
        assert_eq!(s.outcome.unwrap(), "Skipped");
    }
    #[test]
    fn missing_measurements_are_not_zero() {
        let s = Sample::default();
        assert!(s.ram(32768).is_none());
        assert!(s.committed().is_none())
    }
}
