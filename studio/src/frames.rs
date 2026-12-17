//! A bounded view of the last complete window, or the final game totals.
use super::*;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::OnceLock,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, WinBuiltinAdministratorsSid,
    WinBuiltinPerfLoggingUsersSid,
};

fn can_trace() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        [WinBuiltinPerfLoggingUsersSid, WinBuiltinAdministratorsSid]
            .into_iter()
            .any(|kind| {
                let mut sid = [0u32; 20];
                let mut bytes = size_of_val(&sid) as u32;
                let mut member = 0;
                unsafe {
                    CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut bytes) != 0
                        && CheckTokenMembership(null_mut(), sid.as_mut_ptr().cast(), &mut member)
                            != 0
                        && member != 0
                }
            })
    })
}
pub struct Report {
    metrics: Option<Metrics>,
    status: Option<String>,
    moments: Vec<String>,
    minimum: Option<String>,
    overlap: Option<String>,
    complete: bool,
    recorder: Option<u32>,
}
struct Metrics {
    time: String,
    frames: String,
    app: [String; 3],
    display: [String; 3],
    p99: String,
    worst: String,
    dropped: String,
    slow: String,
}
fn parse(line: &str, full: bool) -> Option<Metrics> {
    let v: Vec<_> = line.trim_end().split(',').collect();
    if v.len() != 18 || v[3].parse::<u64>().ok()? == 0 {
        return None;
    }
    let ms = v[0].parse::<u64>().ok()?;
    let time = if let Ok(t) = v[1].parse::<u64>() {
        format!(
            "{:02}:{:02}:{:02} UTC",
            t / 3600000 % 24,
            t / 60000 % 60,
            t / 1000 % 60
        )
    } else {
        format!("+{}s", ms / 1000)
    };
    let metric = |i: usize| -> Option<String> {
        if v[i].is_empty() {
            return Some("·".into());
        }
        let n = v[i].parse::<f64>().ok()?;
        (n.is_finite() && n >= 0.).then(|| format!("{n:.1}"))
    };
    if v[4].is_empty() {
        return None;
    }
    let name = if full { "Session" } else { "10 s window" };
    Some(Metrics {
        time: format!("{name} starting at {time}"),
        frames: v[3].into(),
        app: [metric(4)?, metric(5)?, metric(6)?],
        display: [metric(14)?, metric(15)?, metric(16)?],
        p99: metric(8)?,
        worst: metric(9)?,
        dropped: v[13].parse::<u64>().ok()?.to_string(),
        slow: v[12].parse::<u64>().ok()?.to_string(),
    })
}
fn last(path: &Path, full: bool) -> Option<Metrics> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(1024))).ok()?;
    let mut s = String::new();
    f.take(1024).read_to_string(&mut s).ok()?;
    let (finished, _) = s.rsplit_once('\n')?;
    parse(finished.lines().next_back()?, full)
}
pub fn read(dir: &Path, summary: &str) -> Option<Report> {
    if !summary.contains("| Game session |") && !dir.join("session.csv").is_file() {
        return None;
    }
    let value = |key: &str| {
        summary
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .map(str::to_owned)
    };
    let complete = summary.lines().any(|s| s == "Session complete");
    Some(Report {
        metrics: last(&dir.join("session.csv"), true)
            .or_else(|| last(&dir.join("windows.csv"), false)),
        status: value("Frame status | "),
        minimum: value("Memory minimum | "),
        overlap: value("Slow windows | "),
        complete,
        recorder: summary
            .lines()
            .next()?
            .split_once(" | Recorder ")
            .and_then(|(_, v)| v.parse().ok()),
        moments: summary
            .lines()
            .filter_map(|s| s.strip_prefix("Moment | ").map(str::to_owned))
            .take(3)
            .collect(),
    })
}
impl Studio {
    fn latest_frames(&self) -> Option<(usize, &Report)> {
        self.data.reports.iter().enumerate().find_map(|(i, r)| {
            let f = r.frames.as_ref()?;
            let active = self.data.status.recorder_id;
            (active == 0 || f.recorder == Some(active)).then_some((i, f))
        })
    }
    pub(super) fn frame_link(&self, cx: &mut Context<Self>) -> Div {
        let info = if self.data.status.lab == "frames" {
            self.latest_frames()
                .and_then(|(_, r)| (!r.complete).then_some(r.metrics.as_ref()).flatten())
                .map(|m| {
                    format!(
                        "{} FPS   /   {} FPS 1% low   /   {}",
                        m.app[0], m.app[1], m.time
                    )
                })
                .unwrap_or_else(|| "Recording game readings".into())
        } else {
            "Game performance".into()
        };
        row()
            .justify_between()
            .child(text(info, 14., INK))
            .child(self.link("go-frames", "View in Lab", 4, cx))
    }
    pub(super) fn frame_panel(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let on = s.frames_enabled;
        let mut d = panel().child(
            row()
                .justify_between()
                .child(title("How smooth was my game?"))
                .when(self.data.online, |r| {
                    r.child(self.button(
                        if on {
                            "Stop auto recording"
                        } else {
                            "Turn on auto recording"
                        },
                        ICONS[4],
                        Action::Cmd(if on { b'N' } else { b'F' }),
                        false,
                        cx,
                    ))
                }),
        );
        let msg = if !self.data.online {
            "Start the controller to capture your next game."
        } else if !on {
            "Automatic game recording is off."
        } else if s.lab == "frames" {
            "Recording now. I skip frames while you’re in another app. FPS updates every 10 seconds when available."
        } else if s.mode == "Work" {
            "Auto recording is on hold in Work mode. Choose Auto or Gaming before you play."
        } else if s.paused {
            "Recording will resume when you unpause SAQR and return to a configured game."
        } else {
            "In Auto or Gaming, I record when you open a configured game. Switch to Work to stop."
        };
        d = d.child(text(msg, 14., DIM));
        if !can_trace() && on {
            d=d.child(text("Windows hasn’t granted this session access to FPS. If you just joined Performance Log Users, sign out of Windows and back in once. I can still record system readings.",14.,0xf1bf73));
        }
        let Some((i, r)) = self.latest_frames() else {
            let note = if s.lab == "frames" {
                "Waiting for the first readings…"
            } else {
                "Here you’ll see average FPS, 1% and 0.1% lows, and when frames took longest."
            };
            return d.child(text(note, 15., INK));
        };
        let when = ago(self.data.reports[i].when);
        d = d.child(
            row()
                .justify_between()
                .child(label(format!("Latest report   /   {when}")))
                .child(self.button(
                    "Open timeline files",
                    FOLDER,
                    Action::Timeline(i),
                    false,
                    cx,
                )),
        );
        if let Some(note) = &r.status {
            d = d.child(text(
                note.replace(" Sensor recording continues.", ""),
                14.,
                SOFT,
            ));
        }
        if let Some(m) = &r.metrics {
            d = d.child(text(
                format!("{}   •   {} frames", m.time, m.frames),
                13.,
                SUB,
            ));
            let mut values = row().gap(px(14.));
            for (i, name) in ["Average FPS", "1% low", "0.1% low"].iter().enumerate() {
                values = values.child(
                    col()
                        .flex_1()
                        .gap(px(4.))
                        .child(label(*name))
                        .child(text(m.app[i].clone(), 28., MINT).font_weight(FontWeight::SEMIBOLD))
                        .child(text(format!("On screen   {}", m.display[i]), 14., SOFT)),
                );
            }
            d=d.child(values).child(text("The top numbers show what the game produced. Lows show the pace of the slowest frames. A dot means there isn’t enough data.",13.,SUB))
                .child(text(format!("99% took up to {} ms   •   Longest {} ms   •   {} over 50 ms   •   {} dropped",m.p99,m.worst,m.slow,m.dropped),14.,INK));
        } else if r.status.is_none() {
            d = d.child(text("No complete frame readings yet.", 14., DIM));
        }
        if let Some(note) = &r.overlap {
            d = d.child(text(note.clone(), 14., SOFT)).child(text(
                "Nearby readings can help explain a slowdown. They can’t prove its cause.",
                13.,
                SUB,
            ));
        }
        if !r.moments.is_empty() {
            d = d.child(label("Slowest moments and nearby readings"));
            for moment in &r.moments {
                if let Some((at, info)) = moment.split_once(" | ") {
                    d = d.child(col().child(text(at.to_owned(), 14., INK)).child(text(
                        info.to_owned(),
                        13.,
                        DIM,
                    )));
                }
            }
        }
        if let Some(m) = &r.minimum {
            d = d.child(text(format!("Least free RAM   /   {m}"), 13., DIM));
        }
        d
    }
}
#[cfg(test)]
mod tests {
    use super::parse;
    #[test]
    fn short_windows_show_missing_lows() {
        let v = parse(
            "10000,1760000012345,0x1,200,70.00,25.22,,16,22,44,10320,1,0,2,60,21,,198",
            false,
        )
        .unwrap();
        assert_eq!(v.app, ["70.0", "25.2", "·"]);
        assert!(v.time.contains("UTC"));
        assert!(parse("0,1,2", true).is_none());
        assert!(parse("0,,a,10,NaN,,,1,2,3,4,5,6,7,,,,8", true).is_none());
    }
}
