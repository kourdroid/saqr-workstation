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
    overlap: Option<String>,
    complete: bool,
    recorder: Option<u32>,
}
struct Metrics {
    whole: bool,
    app: [String; 3],
    worst: String,
    dropped: String,
    slow: String,
}
fn parse(line: &str, full: bool) -> Option<Metrics> {
    let v: Vec<_> = line.trim_end().split(',').collect();
    if v.len() != 18 || v[3].parse::<u64>().ok()? == 0 {
        return None;
    }
    v[0].parse::<u64>().ok()?;
    let metric = |i: usize| -> Option<String> {
        if v[i].is_empty() {
            return Some("N/A".into());
        }
        let n = v[i].parse::<f64>().ok()?;
        (n.is_finite() && n >= 0.).then(|| format!("{n:.0}"))
    };
    if v[4].is_empty() {
        return None;
    }
    Some(Metrics {
        whole: full,
        app: [metric(4)?, metric(5)?, metric(6)?],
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
        overlap: value("Slow windows | "),
        complete,
        recorder: summary
            .lines()
            .next()?
            .split_once(" | Recorder ")
            .and_then(|(_, v)| v.parse().ok()),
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
                .map(|m| format!("{} FPS, 1% low {}", m.app[0], m.app[1]))
                .unwrap_or_else(|| "Recording".into())
        } else {
            "Frame rate".into()
        };
        row()
            .justify_between()
            .child(text(info, 14., INK))
            .child(self.link("go-frames", "Details", 4, cx))
    }
    pub(super) fn frame_panel(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let on = s.frames_enabled;
        let state = if !self.data.online {
            "SAQR is off"
        } else if s.lab == "frames" {
            "Recording"
        } else if !on {
            "Auto record is off"
        } else if s.mode == "Work" {
            "Off in Work mode"
        } else {
            "Records every game"
        };
        let mut d = panel().gap(px(16.)).child(
            row()
                .justify_between()
                .child(
                    row()
                        .gap(px(12.))
                        .child(title("Frame rate"))
                        .child(text(state, 13., DIM)),
                )
                .when(self.data.online, |r| {
                    r.child(self.button(
                        if on {
                            "Stop auto record"
                        } else {
                            "Turn on auto record"
                        },
                        ICONS[4],
                        Action::Cmd(if on { b'N' } else { b'F' }),
                        false,
                        cx,
                    ))
                }),
        );
        if !can_trace() && on {
            d = d.child(text(
                "Windows is blocking FPS. Sign out and back in if you just allowed it.",
                14.,
                0xf1bf73,
            ));
        }
        let Some((i, r)) = self.latest_frames() else {
            return d.child(text("No games recorded yet", 14., DIM));
        };
        if let Some(m) = &r.metrics {
            let [average, low, lowest] = m.app.clone();
            d = d
                .child(stats([
                    ("Average FPS", average),
                    ("1% low", low),
                    ("0.1% low", lowest),
                ]))
                .child(stats([
                    ("Longest frame", format!("{} ms", m.worst)),
                    ("Stutters", m.slow.clone()),
                    ("Dropped frames", m.dropped.clone()),
                ]));
        } else {
            d = d.child(text(
                r.status.clone().unwrap_or_else(|| "No FPS readings".into()),
                14.,
                DIM,
            ));
        }
        if let Some(note) = &r.overlap {
            d = d.child(text(note.clone(), 14., INK));
        }
        let scope = match &r.metrics {
            Some(m) if !m.whole => "Last 10 seconds",
            _ => "Last game",
        };
        d.child(
            row()
                .justify_between()
                .child(text(
                    format!("{scope}  ·  {}", ago(self.data.reports[i].when)),
                    12.,
                    SUB,
                ))
                .child(self.button("Open files", FOLDER, Action::Timeline(i), false, cx)),
        )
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
        assert_eq!(v.app, ["70", "25", "N/A"]);
        assert!(parse("0,1,2", true).is_none());
        assert!(parse("0,,a,10,NaN,,,1,2,3,4,5,6,7,,,,8", true).is_none());
    }
}
