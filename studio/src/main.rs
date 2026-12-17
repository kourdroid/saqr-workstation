#![windows_subsystem = "windows"]
mod brief;
mod docker;
mod feed;
mod frames;
mod storage;
mod visual;
use feed::{Data, Request, Status, home};
use gpui::{prelude::*, *};
use std::{
    ptr::{null, null_mut},
    sync::mpsc,
};
use visual::*;
use windows_sys::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow},
    },
    w,
};
const PAGES: [&str; 7] = [
    "Overview", "Apps", "Activity", "Memory", "Lab", "History", "Storage",
];
#[derive(Clone, Copy)]
enum Action {
    Start,
    Page(usize),
    Cmd(u8),
    Trim(u128),
    Sort,
    Chart(bool),
    Inspect,
    TrayOnly,
    Folder,
    Report(usize),
    Timeline(usize),
}
struct Studio {
    page: usize,
    inspecting: bool,
    inspection: Option<docker::Inspection>,
    delta: Option<i64>,
    ram_chart: bool,
    show_overall: bool,
    pointer_age: Option<u8>,
    by_commit: bool,
    data: Data,
    tx: mpsc::Sender<Request>,
    notice: Option<String>,
}
impl Studio {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = feed::watch();
        cx.spawn(async move |this, cx| {
            while let Ok(d) = rx.recv().await {
                if this
                    .update(cx, |s, cx| {
                        if d.error {
                            s.notice =
                                Some("Command failed. Check the controller connection.".into())
                        }
                        if d.status.recap.map(|v| v.0) != s.data.status.recap.map(|v| v.0) {
                            s.show_overall = false;
                        }
                        s.data = d;
                        cx.notify()
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            page: 0,
            inspecting: false,
            inspection: None,
            delta: None,
            ram_chart: false,
            show_overall: false,
            pointer_age: None,
            by_commit: false,
            data: Data::default(),
            tx,
            notice: None,
        }
    }
    fn act(&mut self, a: Action, cx: &mut Context<Self>) {
        self.notice = None;
        match a {
            Action::Start => {
                if !self.data.online
                    && std::process::Command::new(home().join("SAQR.exe"))
                        .current_dir(home())
                        .spawn()
                        .is_err()
                {
                    self.notice =
                        Some("Could not start SAQR.exe. Check the installation folder.".into());
                }
            }
            Action::Page(p) => {
                self.page = p;
                self.pointer_age = None;
                let _ = self.tx.send(Request::Page(p));
            }
            Action::Trim(token) => {
                if self.data.online {
                    let _ = self.tx.send(Request::Trim(token));
                }
            }
            Action::Cmd(c) => {
                if self.data.online {
                    let _ = self.tx.send(Request::Control(c));
                }
            }
            Action::TrayOnly => {
                if self.data.online && !self.inspecting {
                    cx.quit();
                }
            }
            Action::Inspect => {
                if self.inspecting {
                    return;
                }
                self.inspecting = true;
                let task = cx.background_executor().spawn(async { docker::inspect() });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |s, cx| {
                        s.delta = s
                            .inspection
                            .as_ref()
                            .and_then(|old| old.host_free)
                            .zip(result.host_free)
                            .map(|(before, after)| after as i64 - before as i64);
                        s.inspection = Some(result);
                        s.inspecting = false;
                        cx.notify()
                    });
                })
                .detach();
            }
            Action::Chart(ram) => self.ram_chart = ram,
            Action::Sort => self.by_commit = !self.by_commit,
            Action::Folder => {
                if std::process::Command::new(windows_dir().join("explorer.exe"))
                    .arg(home())
                    .spawn()
                    .is_err()
                {
                    self.notice = Some("Could not open the SAQR folder.".into())
                }
            }
            Action::Timeline(i) => {
                if let Some(r) = self.data.reports.get(i) {
                    let path = home().join("captures").join(&r.name);
                    if !path.is_dir()
                        || std::process::Command::new(windows_dir().join("explorer.exe"))
                            .arg(path)
                            .spawn()
                            .is_err()
                    {
                        self.notice = Some("Could not open the timeline folder.".into());
                    }
                }
            }
            Action::Report(i) => {
                if let Some(r) = self.data.reports.get(i) {
                    let file = home().join("captures").join(&r.name).join("summary.txt");
                    if !file.is_file()
                        || std::process::Command::new(windows_dir().join("System32/notepad.exe"))
                            .arg(file)
                            .spawn()
                            .is_err()
                    {
                        self.notice = Some("Could not open this report.".into())
                    }
                }
            }
        }
        cx.notify()
    }
    fn button(
        &self,
        name: impl Into<SharedString>,
        path: &str,
        a: Action,
        accent: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = name.into();
        let on = !matches!(a, Action::Cmd(_)) || self.data.online;
        let color = if !on {
            SUB
        } else if accent {
            BG
        } else {
            INK
        };
        row()
            .id(name.clone())
            .flex_none()
            .gap(px(8.))
            .px(px(13.))
            .h(px(34.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(if accent && on { ACCENT } else { 0x343437 }))
            .bg(rgb(if accent && on { ACCENT } else { 0x222225 }))
            .when(on, |d| {
                d.cursor_pointer()
                    .hover(move |d| d.bg(rgb(if accent { 0xdddddf } else { 0x303033 })))
                    .on_click(cx.listener(move |this, _, _, cx| this.act(a, cx)))
            })
            .child(icon(path, color, 15.))
            .child(text(name, 13., color).font_weight(FontWeight::SEMIBOLD))
    }
    fn nav(&self, cx: &mut Context<Self>) -> Div {
        let mut sidebar = col()
            .w(px(184.))
            .h_full()
            .flex_none()
            .bg(rgb(SIDE))
            .px(px(13.))
            .py(px(22.))
            .child(
                row()
                    .gap(px(7.))
                    .pl(px(5.))
                    .mb(px(32.))
                    .child(mark())
                    .child(
                        col()
                            .child(text("SAQR", 21., INK).font_weight(FontWeight::BOLD))
                            .child(text("STUDIO", 11., SUB).font_weight(FontWeight::SEMIBOLD)),
                    ),
            );
        for (i, name) in PAGES.iter().enumerate() {
            if i == 0 || i == 3 {
                sidebar = sidebar.child(
                    label(if i == 0 { "MONITOR" } else { "DIAGNOSTICS" })
                        .ml(px(12.))
                        .mb(px(9.))
                        .when(i == 3, |d| d.mt(px(25.))),
                )
            }
            let active = self.page == i;
            let c = if active { ACCENT } else { DIM };
            sidebar = sidebar.child(
                row()
                    .id(*name)
                    .h(px(40.))
                    .mb(px(4.))
                    .rounded(px(7.))
                    .px(px(12.))
                    .gap(px(12.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(0x202023)))
                    .when(!active, |d| d.hover(|x| x.bg(rgb(0x18181a))))
                    .on_click(cx.listener(move |s, _, _, cx| s.act(Action::Page(i), cx)))
                    .child(icon(ICONS[i], c, 17.))
                    .child(text(*name, 14., c).font_weight(FontWeight::MEDIUM)),
            );
        }
        sidebar
            .child(div().flex_1())
            .child(
                row()
                    .id("folder")
                    .cursor_pointer()
                    .p(px(10.))
                    .gap(px(9.))
                    .hover(|d| d.bg(rgb(EDGE)))
                    .rounded(px(6.))
                    .child(icon(FOLDER, DIM, 15.))
                    .child(text("SAQR folder", 13., DIM))
                    .on_click(cx.listener(|s, _, _, cx| s.act(Action::Folder, cx))),
            )
            .child(
                col()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .mt(px(11.))
                    .pt(px(16.))
                    .gap(px(5.))
                    .pl(px(9.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(dot(if self.data.online { MINT } else { ACCENT }))
                            .child(text(
                                if self.data.online {
                                    "Connected"
                                } else {
                                    "Reconnecting"
                                },
                                13.,
                                INK,
                            )),
                    )
                    .child(text(
                        if self.data.online {
                            format!("Controller v{}", self.data.status.version)
                        } else {
                            "Waiting for SAQR".into()
                        },
                        12.,
                        SUB,
                    )),
            )
    }
    fn graph(&self, cx: &mut Context<Self>) -> Div {
        let mut tabs = row().gap(px(3.)).bg(rgb(BG)).p(px(3.)).rounded(px(8.));
        for (name, ram) in [("CPU", false), ("RAM", true)] {
            let selected = self.ram_chart == ram;
            tabs = tabs.child(
                row()
                    .id(name)
                    .cursor_pointer()
                    .rounded(px(6.))
                    .px(px(12.))
                    .h(px(23.))
                    .when(selected, |d| d.bg(rgb(0x343437)))
                    .child(text(name, 12., if selected { INK } else { DIM }))
                    .on_click(cx.listener(move |s, _, _, cx| s.act(Action::Chart(ram), cx))),
            );
        }
        chart(
            &self.data.status,
            self.data.total,
            self.ram_chart,
            tabs,
            self.pointer_age,
            cx,
        )
    }
    fn metrics(&self) -> Div {
        let s = &self.data.status;
        let m = &s.current;
        row()
            .gap(px(12.))
            .child(metric(
                "CPU usage",
                CPU,
                pct(m.cpu),
                if self.data.online {
                    format!(
                        "{} logical processors",
                        std::thread::available_parallelism().map_or(1, |v| v.get())
                    )
                } else {
                    "Waiting for sample".into()
                },
                ACCENT,
            ))
            .child(metric(
                if m.free.is_some_and(|v| v < 5120) {
                    "Low RAM"
                } else {
                    "Physical RAM"
                },
                ICONS[3],
                pct(m.ram(self.data.total)),
                format!("{} available", gib(m.free)),
                if m.free.is_some_and(|v| v < 5120) {
                    WARN
                } else {
                    MINT
                },
            ))
            .child(metric(
                if m.committed().is_some_and(|v| v >= 85.) {
                    "High commit"
                } else {
                    "System commit"
                },
                ICONS[1],
                pct(m.committed()),
                format!("{} / {}", gib(m.commit).replace(" GiB", ""), gib(m.limit)),
                if m.committed().is_some_and(|v| v >= 85.) {
                    WARN
                } else {
                    SOFT
                },
            ))
            .child(metric(
                "Managed threads",
                ICONS[2],
                if self.data.online {
                    s.lowered.to_string()
                } else {
                    "N/A".into()
                },
                if self.data.online {
                    format!("{} busy  ·  {} tracked", s.busy, s.tracked)
                } else {
                    "No connection".into()
                },
                DIM,
            ))
    }
    fn activity(&self, short: bool, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let mut d = panel().flex_1().min_w_0().child(
            row()
                .justify_between()
                .child(title(if short {
                    "Recent activity"
                } else {
                    "Controller decisions"
                }))
                .when(short, |d| {
                    d.child(
                        row()
                            .id("all")
                            .cursor_pointer()
                            .gap(px(5.))
                            .child(text("View all", 12., ACCENT))
                            .child(icon(ARROW, ACCENT, 14.))
                            .on_click(cx.listener(|s, _, _, cx| s.act(Action::Page(2), cx))),
                    )
                }),
        );
        if s.events.is_empty() {
            d = d.child(text("Waiting for a controller event.", 13., DIM))
        }
        for (t, name, detail) in s
            .events
            .iter()
            .filter(|(_, name, _)| !short || !name.contains(" / PID "))
            .take(if short { 2 } else { 64 })
        {
            let (name, detail) = if short {
                brief::event(name, detail)
            } else {
                (name.clone(), detail.clone())
            };
            d = d.child(
                row()
                    .gap(px(10.))
                    .items_start()
                    .child(
                        dot(if name.contains("Watching") || name.contains("restored") {
                            MINT
                        } else {
                            ACCENT
                        })
                        .mt(px(6.)),
                    )
                    .child(
                        col()
                            .flex_1()
                            .gap(px(3.))
                            .child(
                                row()
                                    .justify_between()
                                    .child(text(name, 13., INK).font_weight(FontWeight::SEMIBOLD))
                                    .child(text(age(*t), 12., SUB)),
                            )
                            .when(!detail.is_empty(), |d| d.child(text(detail, 13., DIM))),
                    ),
            );
        }
        d
    }
    fn modes(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let mut choices = row().gap(px(4.)).p(px(4.)).bg(rgb(BG)).rounded(px(9.));
        for (name, key, path) in [
            ("Auto", b'A', ICONS[2]),
            ("Work", b'W', "M3 7h18v13H3z M8 7V4h8v3 M3 12h18 M12 11v3"),
            (
                "Gaming",
                b'G',
                "M7 6h10q3 0 4 6l1 6q-1 3-4 1l-3-3H9l-3 3q-3 2-4-1l1-6Q4 6 7 6 M6 11h4 M8 9v4 M15 12h1 M18 10h1",
            ),
        ] {
            let selected = s.mode == name;
            let c = if selected { BG } else { DIM };
            choices = choices.child(
                row()
                    .id(name)
                    .cursor_pointer()
                    .rounded(px(6.))
                    .px(px(16.))
                    .h(px(35.))
                    .gap(px(8.))
                    .when(selected, |d| d.bg(rgb(ACCENT)))
                    .when(!selected, |d| d.hover(|x| x.bg(rgb(EDGE))))
                    .child(icon(path, c, 17.))
                    .child(text(name, 14., c).font_weight(FontWeight::SEMIBOLD))
                    .on_click(cx.listener(move |this, _, _, cx| this.act(Action::Cmd(key), cx))),
            );
        }
        let info = match s.mode.as_str() {
            "Auto" if s.game => "I switched to Gaming for your game.",
            "Auto" if s.profile() == saqr::workload::Profile::Focus => {
                "I step in earlier for this app if the processor gets busy."
            }
            "Auto" => "I switch to Gaming when a game on your list is in focus.",
            "Gaming" => "I step in sooner if the processor gets busy.",
            "Work" => "I use your work settings even when you play.",
            _ => "I only step in while a game on your list is in focus.",
        };
        div().child(
            row()
                .justify_between()
                .gap(px(12.))
                .child(
                    col()
                        .flex_1()
                        .gap(px(3.))
                        .child(title(if s.paused {
                            format!("{} selected  /  Paused", s.mode)
                        } else {
                            format!("{} mode", s.mode)
                        }))
                        .child(text(
                            if s.paused {
                                "Resume to apply your selected mode."
                            } else {
                                info
                            },
                            13.,
                            DIM,
                        )),
                )
                .child(choices),
        )
    }

    fn summary(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let (headline, why) = brief::current(s);
        let report = s.recap.filter(|_| !self.show_overall);
        let (caption, when, summary) = match report {
            Some((0, r)) => (
                "This game",
                "Live".into(),
                brief::game(r, true, s.lowered > 0),
            ),
            Some((end, r)) => ("Last game", ago(end), brief::game(r, false, false)),
            None => (
                "Since I started",
                elapsed(s.impact.uptime),
                brief::overview(s),
            ),
        };
        let has_game = report.is_some();
        let mut right = col()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .justify_between()
            .child(
                row()
                    .justify_between()
                    .child(title(caption))
                    .child(text(when, 12., SUB)),
            )
            .child(text(summary, 15., INK));
        if s.game_error {
            right = right.child(text(
                "I couldn't save the last game. Check the SAQR folder.",
                13.,
                WARN,
            ))
        }
        right = right.child(
            row()
                .justify_between()
                .child(self.link(
                    "history-card",
                    if has_game {
                        "Game history"
                    } else {
                        "Time in focus"
                    },
                    5,
                    cx,
                ))
                .when(s.recap.is_some(), |d| {
                    d.child(
                        row()
                            .id("recap-switch")
                            .cursor_pointer()
                            .py(px(4.))
                            .hover(|d| d.opacity(0.7))
                            .child(text(
                                if has_game {
                                    "Since startup"
                                } else {
                                    "Game recap"
                                },
                                13.,
                                DIM,
                            ))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.show_overall = !s.show_overall;
                                cx.notify();
                            })),
                    )
                }),
        );
        panel().p(px(24.)).child(
            row()
                .items_stretch()
                .gap(px(24.))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(10.))
                        .justify_between()
                        .child(text(headline, 23., INK).font_weight(FontWeight::SEMIBOLD))
                        .child(text(why, 15., SOFT))
                        .child(row().child(if s.pressure() || s.forecast.is_some() {
                            self.link("why", "Check memory", 3, cx)
                        } else {
                            self.link("why", "See my decisions", 2, cx)
                        })),
                )
                .child(div().w(px(1.)).bg(rgb(EDGE)))
                .child(right),
        )
    }
    fn link(
        &self,
        id: &'static str,
        name: &'static str,
        page: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id(id)
            .cursor_pointer()
            .gap(px(7.))
            .py(px(4.))
            .hover(|x| x.opacity(0.72))
            .child(text(name, 13., INK).font_weight(FontWeight::SEMIBOLD))
            .child(icon(ARROW, ACCENT, 15.))
            .on_click(cx.listener(move |s, _, _, cx| s.act(Action::Page(page), cx)))
    }
    fn memory_card(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let m = &s.current;
        let ram = m.ram(self.data.total);
        let warning = s.warning();
        let alert = warning.is_some();
        let note = warning.unwrap_or_else(|| {
            if let Some(sec) = s.checking {
                return format!(
                    "Checking which apps are growing. {}s left.",
                    saqr::review::SECONDS.saturating_sub(sec)
                );
            }
            if let Some(r) = &s.review
                && feed::now().saturating_sub(r.end) < 300
            {
                return "Your latest memory check is ready.".into();
            }
            if ram.is_some() {
                "You have memory to spare.".into()
            } else {
                "Waiting for a memory reading.".into()
            }
        });
        let mut d = panel()
            .w(px(302.))
            .min_h(px(292.))
            .justify_between()
            .child(
                row()
                    .justify_between()
                    .child(title("Memory"))
                    .child(icon(ICONS[3], DIM, 18.)),
            )
            .child(
                col()
                    .gap(px(4.))
                    .child(
                        row()
                            .gap(px(9.))
                            .child(text(gib(m.free), 26., INK).font_weight(FontWeight::SEMIBOLD))
                            .child(text("available", 13., DIM)),
                    )
                    .child(text(note, 14., if alert { WARN } else { DIM })),
            );
        if let Some(used) = ram {
            d = d.child(
                col()
                    .gap(px(10.))
                    .child(
                        div().h(px(6.)).rounded_full().bg(rgb(EDGE)).child(
                            div()
                                .h_full()
                                .w(relative(used.clamp(0., 100.) / 100.))
                                .rounded_full()
                                .bg(rgb(if alert { WARN } else { 0xd1d1d6 })),
                        ),
                    )
                    .child(pair(
                        format!("{} in use", pct(ram)),
                        format!("{} total", gib(Some(self.data.total))),
                    )),
            );
        }
        d.child(row().child(self.link(
            "memory-card",
            if s.review.is_some() {
                "View memory check"
            } else {
                "See what’s using memory"
            },
            3,
            cx,
        )))
    }
    fn impact(&self) -> Div {
        let s = &self.data.status;
        let i = &s.impact;
        let headline = if s.state == "Restoring" || (s.paused && s.lowered > 0) {
            "Restoring priorities".into()
        } else if s.paused {
            "Paused by you".into()
        } else if s.lowered > 0 {
            format!("Managing {} background threads", s.lowered)
        } else if s.state == "Ready" {
            "Waiting for an eligible app".into()
        } else if i.runs > 0 {
            "No threads managed right now".into()
        } else {
            "No priority changes yet".into()
        };
        let foreground = if s.foreground.is_empty() {
            "No foreground app"
        } else {
            &s.foreground
        };
        let why = if s.state == "Restoring" || (s.paused && s.lowered > 0) {
            "Some threads still need to be restored. SAQR will retry.".into()
        } else if s.paused {
            "Resume when you want SAQR to manage background work.".into()
        } else if s.lowered > 0 {
            format!(
                "{} is in focus. Busy background threads now run below normal priority.",
                foreground
            )
        } else if s.state == "Ready" {
            "No scheduling rule is active right now.".into()
        } else if s
            .current
            .cpu
            .is_some_and(|x| x < f32::from(s.profile().cpu()))
        {
            format!(
                "{} is in focus. CPU load is below the {}% trigger.",
                foreground,
                s.profile().cpu()
            )
        } else {
            format!(
                "{} is in focus. Waiting for sustained load from eligible workers.",
                foreground
            )
        };
        let amount = |label: &'static str, value: String| {
            col()
                .flex_1()
                .gap(px(2.))
                .child(text(value, 19., INK).font_weight(FontWeight::SEMIBOLD))
                .child(text(label, 12., DIM))
        };
        let mut d = panel()
            .gap(px(11.))
            .child(
                row()
                    .justify_between()
                    .child(title("What SAQR did"))
                    .child(text(
                        format!("Since startup   /   {}", elapsed(i.uptime)),
                        12.,
                        SUB,
                    )),
            )
            .child(
                col()
                    .gap(px(3.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(dot(if s.paused { ACCENT } else { MINT }))
                            .child(text(headline, 16., INK).font_weight(FontWeight::SEMIBOLD)),
                    )
                    .child(text(why, 13., DIM)),
            )
            .child(
                col()
                    .gap(px(8.))
                    .pt(px(9.))
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .child(
                        row()
                            .child(amount("Interventions", i.runs.to_string()))
                            .child(amount("Time managing", elapsed(i.seconds))),
                    )
                    .child(
                        row()
                            .child(amount("Priorities lowered", i.lowered.to_string()))
                            .child(amount("Priorities restored", i.restored.to_string())),
                    ),
            );
        if !i.last.is_empty() {
            d = d.child(text(format!("Last action   /   {}", i.last), 12., DIM))
        }
        d=d.child(pair("Game focus events",i.games.to_string())).child(pair("Background process scans",i.checks.to_string())).child(pair("Threads that finished",i.ended.to_string())).child(pair("Changes made elsewhere",i.external.to_string()))
            .child(text("I count each stretch of time I lowered priority once, even if I changed several threads. The same thread can change more than once.",13.,DIM));
        d
    }
    fn policy(&self, _cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let gaming = s.profile() == saqr::workload::Profile::Gaming;
        panel()
            .flex_1()
            .min_w_0()
            .flex_none()
            .child(title("Scheduling rules"))
            .child(pair("Foreground", s.foreground.clone()))
            .child(pair(
                "CPU threshold",
                format!(
                    "{}% for {} samples",
                    s.profile().cpu(),
                    if gaming { 2 } else { 3 }
                ),
            ))
            .child(pair(
                "Per worker",
                if gaming { "0.25 core" } else { "0.50 core" },
            ))
    }
    fn workers(&self) -> Div {
        let s = &self.data.status;
        let mut d = panel().child(title("Adjusted workers"));
        if s.active.is_empty() {
            d = d.child(text(
                if self.data.online {
                    "No threads currently have their priority lowered by SAQR."
                } else {
                    "Waiting for the controller."
                },
                13.,
                DIM,
            ))
        }
        for (pid, n, label) in &s.active {
            d = d.child(pair(
                format!("{label}   /   PID {pid}"),
                format!("{n} threads below normal"),
            ))
        }
        d
    }
    fn docker_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut d = panel().child(row().justify_between().child(title("Docker & WSL")).child(
            self.button(
                if self.inspecting {
                    "Inspecting…"
                } else if self.inspection.is_some() {
                    "Refresh snapshot"
                } else {
                    "Inspect memory"
                },
                ICONS[1],
                Action::Inspect,
                false,
                cx,
            ),
        ));
        let Some(data) = &self.inspection else {
            return d.child(text(
                "Check local containers, available Linux memory and inactive file pages.",
                13.,
                DIM,
            ));
        };
        let count = data
            .containers
            .as_ref()
            .map_or("Local Docker engine unavailable".into(), |v| {
                format!("{} containers measured", v.len())
            });
        d = d.child(pair(count, age(data.time)));
        if let Some(change) = self.delta {
            d = d.child(text(
                format!(
                    "Windows available RAM changed by {change:+} MiB since your last snapshot."
                ),
                13.,
                DIM,
            ))
        }
        if data.available.is_some() {
            d = d
                .child(
                    row()
                        .justify_between()
                        .child(pair("Linux available", gib(data.available)))
                        .child(pair("Inactive files", gib(data.inactive)))
                        .child(pair(
                            "Swap used",
                            data.swap.map_or("N/A".into(), |v| format!("{v} MiB")),
                        )),
                )
                .child(text(
                    "Linux can reuse some file pages. These figures overlap Windows memory totals.",
                    12.,
                    SUB,
                ));
        } else {
            d = d.child(text("Docker Desktop WSL counters unavailable.", 13., DIM))
        }
        if let Some(list) = &data.containers {
            for c in list.iter().take(8) {
                d = d.child(
                    row()
                        .gap(px(12.))
                        .child(text(c.name.clone(), 13., INK).flex_1().truncate())
                        .child(text(format!("CPU {}", c.cpu), 12., DIM))
                        .child(
                            text(format!("{:.1} MiB", c.mib), 13., INK)
                                .w(px(108.))
                                .text_right(),
                        ),
                )
            }
            if list.len() > 8 {
                d = d.child(text("Showing the eight largest containers.", 12., SUB))
            }
        }
        d
    }
    fn memory_check(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let mut head = row()
            .justify_between()
            .child(title("What’s using your memory?"));
        if let Some(secs) = s.checking {
            head = head.child(text(
                format!(
                    "Checking   ·   {}s left",
                    saqr::review::SECONDS.saturating_sub(secs)
                ),
                13.,
                MINT,
            ));
        } else {
            head = head.child(self.button(
                if s.review.is_some() {
                    "Check again"
                } else {
                    "Check for 30s"
                },
                ICONS[5],
                Action::Cmd(b'V'),
                true,
                cx,
            ));
        }
        let mut d = panel().gap(px(11.)).child(head);
        if !self.data.online {
            return d.child(text("Start SAQR to run a memory check. You can still see which apps use the most RAM below.",14.,DIM));
        }
        let summary = match s.warning() {
            Some(w) => w,
            None if s.current.free.is_none() || s.current.committed().is_none() => {
                "Waiting for a Windows memory reading.".into()
            }
            None => format!(
                "{} available. You don’t need to close anything for memory right now.",
                gib(s.current.free)
            ),
        };
        d = d.child(
            text(summary, 16., if s.warning().is_some() { WARN } else { INK })
                .font_weight(FontWeight::MEDIUM),
        );
        if let Some(sec) = s.checking {
            d=d.child(div().h(px(5.)).rounded_full().bg(rgb(EDGE))
                .child(div().h_full().w(relative((sec as f32/saqr::review::SECONDS as f32).min(1.))).bg(rgb(MINT)).rounded_full()))
                .child(text("I’m comparing the same apps four times. The check continues if you close Studio.",14.,DIM));
        } else if let Some(r) = &s.review {
            d = d.child(label(format!("LAST CHECK   /   {}", ago(r.end))));
            for note in &r.notes {
                d = d.child(text(note.clone(), 14., INK))
            }
            if let Some((before, now)) = r.available.zip(s.current.free) {
                let change = now as i64 - before as i64;
                d=d.child(text(format!("Available RAM has changed by {change:+} MiB since then. Other apps can affect this number."),13.,DIM));
            }
        } else {
            d=d.child(text("I’ll check which apps grow when memory fills up or starts falling fast. You can also start a check now.",14.,DIM));
        }
        if let Some((token, name, mib)) = &s.offer {
            d=d.child(row().gap(px(16.)).child(col().flex_1().gap(px(4.))
                .child(title(format!("{name} held {mib} MiB with little activity")))
                .child(text("A trim asks Windows to move pages out of RAM. The app stays open but may pause when it needs them again.",13.,DIM)))
                .child(self.button("Trim this worker",ICONS[3],Action::Trim(*token),false,cx)));
        }
        if let Some(note) = &s.outcome {
            d = d
                .child(label("LAST TRIM REQUEST"))
                .child(text(note.clone(), 14., INK));
        }
        d.child(text(
            "I only trim a worker if you ask. I remember up to six checks until SAQR restarts.",
            12.,
            SUB,
        ))
    }
    fn tray_only(&self, cx: &mut Context<Self>) -> Div {
        let studio = self
            .data
            .groups
            .as_ref()
            .and_then(|g| g.groups.get("saqr-studio.exe"))
            .filter(|g| g.count == 1);
        let note = studio.map_or_else(
            || "Close this window to release Studio’s memory.".into(),
            |g| {
                format!(
                    "Studio is using about {} MiB of private RAM. Closing it releases that memory.",
                    g.resident >> 20
                )
            },
        );
        panel().child(
            row()
                .gap(px(16.))
                .child(
                    col()
                        .flex_1()
                        .gap(px(5.))
                        .child(title("Keep SAQR running without this window"))
                        .child(text(note, 14., DIM))
                        .child(text(
                            "Reopen Studio from the tray or the Start menu.",
                            13.,
                            SUB,
                        )),
                )
                .when(!self.inspecting, |d| {
                    d.child(self.button("Tray only", ICONS[0], Action::TrayOnly, false, cx))
                }),
        )
    }
    fn largest(&self) -> Div {
        let mut d = panel().gap(px(11.)).child(title("Largest memory users"));
        let Some(groups) = &self.data.groups else {
            return d.child(text("Waiting for the next app list.", 13., DIM));
        };
        let mut rows: Vec<_> = groups
            .groups
            .iter()
            .filter(|(n, _)| {
                n.as_str() != "memory compression"
                    && (n.as_str() != "vmmemwsl" || self.data.extra[2].is_none())
            })
            .map(|(n, g)| (n.trim_end_matches(".exe").to_string(), g.resident))
            .collect();
        if let Some(bytes) = self.data.extra[2] {
            rows.push(("Linux & Docker (WSL)".into(), bytes as u64));
        }
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let max = rows.first().map_or(1, |x| x.1.max(1));
        for (name, n) in rows.into_iter().take(5) {
            let value = if n >= 1 << 30 {
                gib(Some(n >> 20))
            } else {
                format!("{} MiB", n >> 20)
            };
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(text(name, 14., INK).w(px(184.)).truncate())
                    .child(
                        div().flex_1().h(px(6.)).bg(rgb(EDGE)).rounded_full().child(
                            div()
                                .w(relative(n as f32 / max as f32))
                                .h_full()
                                .bg(rgb(0xbdbdc3))
                                .rounded_full(),
                        ),
                    )
                    .child(text(value, 14., INK).w(px(92.)).text_right()),
            );
        }
        d.child(text("Private RAM by app. A large app may be doing useful work. Windows compression is shown separately below.",12.,SUB))
    }
    fn owners(&self) -> Div {
        let mut d=panel().child(title("Who launched the development workers?")).child(text("I traced runtimes and build tools back to their likely launchers. Their memory is already included in the app list.",12.,DIM));
        if let Some(groups) = &self.data.groups {
            let mut owners: Vec<_> = groups.owners.iter().collect();
            owners.sort_by_key(|(_, g)| std::cmp::Reverse(g.resident));
            if owners.is_empty() {
                d = d.child(text("No readable development workers.", 13., DIM))
            }
            for (name, g) in owners {
                d = d.child(pair(
                    name.clone(),
                    format!(
                        "{} processes   /   {:.0} MiB private",
                        g.count,
                        g.resident as f64 / 1048576.
                    ),
                ))
            }
        }
        d
    }
    fn special(&self) -> Div {
        let [input, _, wsl, compression] = self.data.extra;
        let bytes =
            |n: Option<f64>| n.map_or("Unavailable".into(), |n| format!("{:.1} MiB", n / 1048576.));
        panel().gap(px(8.)).child(title("Windows counters"))
        .child(row().justify_between().child(pair("WSL private RAM",bytes(wsl))).child(pair("Compressed RAM",bytes(compression))).child(pair("Pages read / s",input.map_or("Unavailable".into(),|v|format!("{v:.0}")))))
        .child(text("Separate counters can overlap the list below. Page reads include file-backed data.",12.,DIM))
    }
    fn ranking(&self, cx: &mut Context<Self>) -> Div {
        let Some(groups) = &self.data.groups else {
            return panel().child(text("Reading process memory…", 14., DIM));
        };
        let mut items: Vec<_> = groups.groups.iter().collect();
        items.sort_by_key(|(_, g)| {
            std::cmp::Reverse(if self.by_commit { g.commit } else { g.resident })
        });
        let sort_name = if self.by_commit {
            "Sort by RAM"
        } else {
            "Sort by commit"
        };
        let sort = self.button(
            sort_name,
            "M6 5v14 M2 15l4 4 4-4 M13 6h9 M13 11h6 M13 16h3",
            Action::Sort,
            false,
            cx,
        );
        let mut d=panel().child(row().justify_between().child(title("Memory by application")).child(sort))
 .child(text(format!("Grouped by executable every 4 seconds. {} processes inaccessible or exited. Shared pages excluded.",groups.skipped),12.,DIM));
        let line = |a: String, b: String, c: String, e: String, head: bool| {
            let color = if head { SUB } else { INK };
            let n = if head { 12. } else { 13. };
            row()
                .h(px(31.))
                .gap(px(12.))
                .border_b_1()
                .border_color(rgb(EDGE))
                .child(text(a, n, color).flex_1().truncate())
                .child(text(b, n, color).w(px(80.)).text_right())
                .child(
                    text(c, n, if self.by_commit { color } else { MINT })
                        .w(px(128.))
                        .text_right(),
                )
                .child(
                    text(e, n, if self.by_commit { SOFT } else { color })
                        .w(px(132.))
                        .text_right(),
                )
        };
        d = d.child(line(
            "Executable".into(),
            "Processes".into(),
            "Private RAM".into(),
            "Private commit".into(),
            true,
        ));
        let mib = |v: u64| format!("{:.1} MiB", v as f64 / 1048576.);
        for (name, g) in items
            .into_iter()
            .take(if self.page == 3 { 8 } else { usize::MAX })
        {
            d = d.child(line(
                name.clone(),
                g.count.to_string(),
                mib(g.resident),
                mib(g.commit),
                false,
            ))
        }
        d
    }
    fn heat(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let mut head = row()
            .justify_between()
            .child(title("Is heat slowing down my GPU?"));
        if matches!(s.lab.as_str(), "idle" | "failed") {
            head = head.child(self.button("Check for 30s", ICONS[2], Action::Cmd(b'T'), true, cx));
        } else {
            head = head.child(text(
                match s.lab.as_str() {
                    "armed" => "Waiting for your game",
                    "running" | "frames" => "Recording in Lab…",
                    _ => "Controller offline",
                },
                13.,
                DIM,
            ));
        }
        let mut d = panel().child(head);
        if let Some((when, message)) = self
            .data
            .reports
            .iter()
            .find_map(|r| r.heat.as_ref().map(|v| (r.when, v)))
        {
            d = d
                .child(text(
                    format!("Last GPU check   /   {}", ago(when)),
                    12.,
                    SUB,
                ))
                .child(text(message.clone(), 16., INK));
        } else {
            d=d.child(text("I can check the graphics card’s temperature, power use and whether it slowed down because of heat.",15.,INK));
        }
        d.child(text("Checking can wake the NVIDIA GPU. CPU temperature and fan speed aren’t available here. I won’t change cooling settings.",13.,DIM))
    }
    fn lab(&self, cx: &mut Context<Self>) -> Div {
        let lab = self.data.status.lab.as_str();
        let armed = lab == "armed";
        let busy = matches!(lab, "running" | "frames");
        let mut d = panel().child(row().justify_between().child(title("SAQR Lab")).child(text(
            match lab {
                "armed" => "Waiting for game focus",
                "running" => "Recording",
                "frames" => "Recording a game session",
                "failed" => "Last capture failed",
                "idle" => "Ready",
                _ => "Disconnected",
            },
            13.,
            if busy || armed { ACCENT } else { DIM },
        )));
        if !busy && !armed {
            let note = "Track memory pressure, paging and private memory changes for 30 seconds.";
            let info = col()
                .flex_1()
                .child(text("Memory diagnostic", 14., INK))
                .child(text(note, 13., DIM));
            let record = self.button("Record 30 s", ICONS[3], Action::Cmd(b'M'), true, cx);
            d = d.child(row().gap(px(18.)).child(info).child(record));
        }
        if !busy && (self.page == 4 || armed) {
            let note = "Record 60 seconds when a configured game gains focus within five minutes. GPU sampling may wake the discrete GPU.";
            let info = col()
                .flex_1()
                .child(text("Game diagnostic", 14., INK))
                .child(text(note, 13., DIM));
            let control = self.button(
                if armed {
                    "Cancel capture"
                } else {
                    "Arm next game"
                },
                ICONS[4],
                Action::Cmd(if armed { b'X' } else { b'C' }),
                false,
                cx,
            );
            d = d.child(row().gap(px(18.)).child(info).child(control));
        }
        d
    }
    fn focus_time(&self, a: saqr::activity::Activity) -> Div {
        let total = a.total_ms();
        let mut d = panel()
            .child(
                row()
                    .justify_between()
                    .child(title("Time in focus"))
                    .child(text("Since SAQR started", 12., SUB)),
            )
            .child(text(brief::busy_report(a), 15., INK));
        let mut groups = saqr::activity::GROUPS
            .into_iter()
            .zip(a.focus_ms)
            .collect::<Vec<_>>();
        groups.sort_by_key(|(_, ms)| std::cmp::Reverse(*ms));
        for (name, ms) in groups.into_iter().filter(|(_, ms)| *ms > 0) {
            let length = if ms < 1000 {
                "<1s".to_string()
            } else {
                elapsed(ms / 1000)
            };
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(text(name, 14., DIM).w(px(154.)))
                    .child(
                        div().flex_1().h(px(6.)).rounded_full().bg(rgb(EDGE)).child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(rgb(MINT))
                                .w(relative(ms as f32 / total as f32)),
                        ),
                    )
                    .child(text(length, 14., INK).w(px(84.)).text_right()),
            );
        }
        d.child(text("I count the app in front while I’m monitoring it. Pauses and gaps in readings are left out.",12.,SUB))
    }
    fn history(&self) -> Div {
        let mut out = col().gap(px(15.));
        if self.data.online
            && let Some(activity) = self.data.status.activity
        {
            out = out.child(self.focus_time(activity));
        }
        if self.data.status.history_error {
            out = out.child(text(
                "SAQR could not update its local history. Saved totals may be out of date.",
                14.,
                WARN,
            ));
        }
        let mut games = panel().child(
            row()
                .justify_between()
                .child(title("Game recaps"))
                .child(text("Five most recent sessions", 12., SUB)),
        );
        if self.data.status.game_error {
            games = games.child(text("I couldn’t save your last game recap.", 13., WARN));
        }
        if let Some(items) = &self.data.sessions {
            if items.is_empty() {
                games=games.child(text("When you switch away from a game on your list, I’ll show how long it was in focus, what I changed and whether memory ran low.",14.,DIM));
            }
            for (end, r) in items.iter().take(5) {
                games = games.child(
                    col()
                        .gap(px(5.))
                        .pt(px(10.))
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .child(text(format!("Ended {}", ago(*end)), 12., SUB))
                        .child(text(brief::game(*r, false, false), 15., INK)),
                );
            }
        } else {
            games = games.child(text(
                "Game reports are unavailable. Check the SAQR folder if this continues.",
                13.,
                DIM,
            ));
        }
        out = out.child(games);
        let Some(days) = &self.data.days else {
            return out.child(panel().child(text(
                "Waiting for local history. If this persists, check saqr-daily.csv.",
                14.,
                DIM,
            )));
        };
        let Some(today) = days.last() else {
            return out.child(panel().child(text(
                "No readings yet. Start the controller to record history.",
                14.,
                DIM,
            )));
        };
        out = out.child(
            panel()
                .child(
                    row()
                        .justify_between()
                        .child(title("Latest daily summary"))
                        .child(text(today.date.clone(), 13., SUB)),
                )
                .child(text(brief::day(today), 15., INK))
                .child(text(
                    format!(
                        "Peak CPU {}    /    {} priority changes    /    {} restored",
                        today.peak.map_or("N/A".into(), |p| format!("{p}%")),
                        today.lowered,
                        today.restored
                    ),
                    13.,
                    DIM,
                )),
        );
        let mut table = panel().child(
            row()
                .justify_between()
                .child(title("Daily activity"))
                .child(text("Last 14 recorded days", 12., SUB)),
        );
        let cells = |values: [String; 7], header: bool| {
            let mut r = row().gap(px(5.)).py(px(6.));
            for (i, val) in values.into_iter().enumerate() {
                r = r.child(
                    text(
                        val,
                        if header { 12. } else { 13. },
                        if header { SUB } else { INK },
                    )
                    .flex_1()
                    .when(i > 0, |v| v.text_right()),
                )
            }
            r
        };
        table = table.child(cells(
            [
                "Date",
                "Observed",
                "In game",
                "Low memory",
                "Managing",
                "Restores",
                "Min. free",
            ]
            .map(str::to_string),
            true,
        ));
        for d in days.iter().rev() {
            table = table.child(
                cells(
                    [
                        d.date.clone(),
                        elapsed(d.observed),
                        elapsed(d.gaming),
                        elapsed(d.pressure),
                        elapsed(d.managed),
                        d.restored.to_string(),
                        gib(d.free.map(|v| v as u64)),
                    ],
                    false,
                )
                .border_t_1()
                .border_color(rgb(EDGE)),
            );
        }
        out.child(table).child(panel().child(title("What counts?"))
            .child(text("In game counts time with a game on your list in focus. Managing counts time I gave background work a lower priority.",13.,DIM))
            .child(text("I flag low memory below 5 GiB available or when Windows has promised apps 85% of its memory limit. One warning lasts until the next healthy reading.",13.,DIM))
            .child(text("I save daily totals on this PC every minute and after I finish making changes. I don’t save app names in these reports.",13.,SUB)))
    }
    fn reports(&self, cx: &mut Context<Self>) -> Div {
        let mut d = panel().child(title("Local reports"));
        if self.data.reports.is_empty() {
            d = d.child(text("Completed summaries will appear here.", 13., DIM))
        }
        for (i, r) in self.data.reports.iter().enumerate() {
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(
                        col()
                            .flex_1()
                            .child(text(r.name.clone(), 13., INK))
                            .child(text(r.brief.clone(), 13., DIM)),
                    )
                    .child(div().id(("report", i)).child(self.button(
                        "Open report",
                        ARROW,
                        Action::Report(i),
                        false,
                        cx,
                    ))),
            )
        }
        d
    }
}
impl Render for Studio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.data.status;
        let live = self.data.online;
        let mut content = col().gap(px(15.)).p(px(24.)).w_full().child(
            row()
                .justify_between()
                .child(
                    col()
                        .gap(px(4.))
                        .child(text(PAGES[self.page], 25., INK).font_weight(FontWeight::SEMIBOLD))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(dot(if !live || s.paused { ACCENT } else { MINT }))
                                .child(text(
                                    if live {
                                        format!(
                                            "{}   /   {}   /   {}",
                                            saqr::workload::category(&s.foreground, s.game),
                                            if s.paused {
                                                "Paused"
                                            } else if s.lowered > 0 {
                                                "Managing background work"
                                            } else if s.game {
                                                "Game in focus"
                                            } else {
                                                "Watching your laptop"
                                            },
                                            age(s.current.time)
                                        )
                                    } else {
                                        "Controller offline   /   Retrying automatically".into()
                                    },
                                    13.,
                                    DIM,
                                )),
                        ),
                )
                .child(if live {
                    self.button(
                        if s.paused {
                            "Resume"
                        } else {
                            "Pause & restore"
                        },
                        if s.paused { PLAY } else { PAUSE },
                        Action::Cmd(if s.paused { b'R' } else { b'P' }),
                        s.paused,
                        cx,
                    )
                } else {
                    self.button("Start controller", PLAY, Action::Start, true, cx)
                }),
        );
        if let Some(n) = &self.notice {
            content = content.child(text(n.clone(), 13., ACCENT))
        }
        content = match self.page {
            0 => content
                .when(live, |d| d.child(self.modes(cx)))
                .when(live && s.storage.disks.iter().any(|d|d.alert()>0),|d|d.child(self.storage_link(cx)))
                .when(live,|d|d.child(self.summary(cx)).when(s.game || s.lab=="frames",|d|d.child(self.frame_link(cx))).child(row().items_start().gap(px(15.)).child(self.graph(cx)).child(self.memory_card(cx))).child(self.activity(true,cx)))
                .when(!live,|d|d.child(panel().child(title("SAQR is offline")).child(text("Start the controller to see what’s happening. Your saved reports are still in History.",15.,DIM)).child(row().child(self.link("offline","View history",5,cx))))),
            1 => content
                .child(self.workers())
                .child(self.owners())
                .child(self.special())
                .child(self.ranking(cx)),
            2 => content
                .when(live, |d| d.child(self.impact()).child(self.metrics()).child(self.policy(cx)))
                .child(self.workers())
                .child(self.activity(false, cx).flex_none()),
            3 => content
                .child(self.memory_check(cx))
                .child(self.largest())
                .when(live, |d|d.child(self.tray_only(cx)))
                .child(self.docker_panel(cx))
                .child(self.metrics())
                .child(self.special())
                .child(self.lab(cx))
                .child(self.ranking(cx)),
            6 => content.child(self.storage(cx)),
            5 => content.child(row().child(self.link("frame-history","Game frame reports in Lab",4,cx))).child(self.history()),
            _ => content.child(self.frame_panel(cx)).child(self.heat(cx)).child(self.lab(cx)).child(self.reports(cx)),
        };
        row()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .font_family("Segoe UI")
            .child(self.nav(cx))
            .child(
                div()
                    .id(("page", self.page))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
fn windows_dir() -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--storage-insights") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|s| Status::parse(&s)) {
            let i = s.insights;
            println!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}",
                i.active,
                i.checked,
                i.reviewed,
                i.notes.len(),
                i.folders.len(),
                i.writers,
                i.development,
                i.reason,
                i.duplicates.0
            );
        } else {
            std::process::exit(1)
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--storage-report") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|s| Status::parse(&s)) {
            print!("{}", s.storage.encode());
        } else {
            std::process::exit(1)
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--inspect-memory") {
        let data = docker::inspect();
        let count = data.containers.as_ref().map(Vec::len);
        println!(
            "containers={count:?} available_mib={:?} inactive_mib={:?} swap_mib={:?}",
            data.available, data.inactive, data.swap
        );
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--memory-report") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|x| Status::parse(&x)) {
            if let Some(n) = s.checking {
                println!("Checking {n}");
            }
            if let Some(r) = s.review {
                println!("Review {}\n{}", r.end, r.notes.join("\n"));
            }
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--time-report") {
        if let Some(a) = feed::exchange(b'?')
            .ok()
            .and_then(|x| Status::parse(&x))
            .and_then(|s| s.activity)
        {
            print!("{}", a.encode());
            println!("{}", brief::busy_report(a));
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--recap") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|x| Status::parse(&x)) {
            println!("{}", brief::overview(&s));
            if let Some((end, r)) = s.recap {
                println!("{}", brief::game(r, end == 0, s.lowered > 0 && end == 0));
            }
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--impact") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|x| Status::parse(&x)) {
            let i = s.impact;
            println!(
                "{} {} {} {} {} {} {}",
                i.runs, i.seconds, i.lowered, i.restored, i.ended, i.external, s.lowered
            );
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--probe") {
        let response = feed::exchange(b'?');
        if let Err(err) = &response {
            eprintln!("Probe failed {err}")
        }
        std::process::exit(if response.ok().and_then(|s| Status::parse(&s)).is_some() {
            0
        } else {
            1
        });
    }
    unsafe {
        let mutex = CreateMutexW(null_mut(), 0, w!("Local\\SAQRStudio-v1"));
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let win = FindWindowW(null(), w!("SAQR Studio"));
            if !win.is_null() {
                ShowWindow(win, SW_RESTORE);
                SetForegroundWindow(win);
            }
            return;
        }
    }
    gpui_platform::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let mut sz = size(px(1180.), px(822.));
        if let Some(display) = cx.primary_display() {
            let area = display.visible_bounds().size;
            sz.width = sz.width.min(area.width - px(28.));
            sz.height = sz.height.min(area.height - px(54.));
        }
        let bounds = Bounds::centered(None, sz, cx);
        cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("SAQR Studio".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.), px(540.))),
                ..Default::default()
            },
            |_, cx| cx.new(Studio::new),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
