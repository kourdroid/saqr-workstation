#![windows_subsystem = "windows"]
mod brief;
mod docker;
mod feed;
mod frames;
mod storage;
mod visual;
#[cfg(test)]
mod wording;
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
    "Home", "Apps", "Activity", "Memory", "Games", "History", "Storage",
];
#[derive(Clone, Copy)]
enum Action {
    Start,
    Page(usize),
    Cmd(u8),
    Targeted(u8, u128),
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
                            s.notice = Some("That didn’t work. Try again.".into())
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
                    self.notice = Some("SAQR could not start".into());
                }
            }
            Action::Page(p) => {
                self.page = p;
                self.pointer_age = None;
                let _ = self.tx.send(Request::Page(p));
            }
            Action::Targeted(command, token) => {
                if self.data.online {
                    let _ = self.tx.send(Request::Targeted(command, token));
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
                    self.notice = Some("Folder not found".into())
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
                        self.notice = Some("Files not found".into());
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
                        self.notice = Some("Report not found".into())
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
                    .child(text("SAQR", 21., INK).font_weight(FontWeight::BOLD)),
            );
        for (i, name) in PAGES.iter().enumerate() {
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
                            .child(text(if self.data.online { "On" } else { "Off" }, 13., INK)),
                    )
                    .child(text(
                        if self.data.online {
                            format!("Version {}", self.data.status.version)
                        } else {
                            String::new()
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
        let slowed = s.slowed();
        row()
            .gap(px(12.))
            .child(metric(
                "CPU",
                CPU,
                pct(m.cpu),
                match s.auto.enter_cpu {
                    Some(limit) => format!("Steps in at {limit:.0}%"),
                    None => "Hands off".into(),
                },
                ACCENT,
            ))
            .child(metric(
                "Memory",
                ICONS[3],
                pct(m.ram(self.data.total)),
                format!("{} free", mem(m.free)),
                if s.pressure() { WARN } else { MINT },
            ))
            .child(metric(
                "Slowed now",
                ICONS[2],
                slowed.len().to_string(),
                if slowed.is_empty() {
                    "Everything at full speed".into()
                } else {
                    slowed.join(", ")
                },
                DIM,
            ))
    }
    fn activity(&self, short: bool, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let mut d = panel().flex_1().min_w_0().child(
            row()
                .justify_between()
                .child(title("Recent"))
                .when(short, |d| d.child(self.link("all", "View all", 2, cx))),
        );
        if s.events.is_empty() {
            d = d.child(text("Nothing yet", 13., DIM))
        }
        for (t, _, note) in s.events.iter().take(if short { 3 } else { 64 }) {
            d = d.child(
                row()
                    .gap(px(10.))
                    .child(dot(if note.starts_with("Slowed") {
                        ACCENT
                    } else {
                        MINT
                    }))
                    .child(text(note.clone(), 14., INK).flex_1().min_w_0().truncate())
                    .child(text(age(*t), 12., SUB)),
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
        let info = if s.paused {
            "Paused"
        } else if s.mode == "Auto" {
            brief::doing(&s.auto.situation)
        } else {
            ""
        };
        div().child(
            row()
                .justify_between()
                .gap(px(12.))
                .child(
                    row()
                        .flex_1()
                        .gap(px(10.))
                        .child(title(s.mode.clone()))
                        .child(text(info, 14., DIM)),
                )
                .child(choices),
        )
    }

    fn suggestion(&self, s: &feed::Suggestion, cx: &mut Context<Self>) -> Div {
        panel().p(px(18.)).child(
            row()
                .justify_between()
                .gap(px(16.))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(title(format!("Slow {} when your PC is busy?", s.name)))
                        .child(text(
                            format!(
                                "Used {:.1} cores in the background for {}",
                                s.cores,
                                elapsed(s.seconds)
                            ),
                            13.,
                            DIM,
                        )),
                )
                .child(self.button("Not now", PAUSE, Action::Targeted(b'Q', s.id), false, cx))
                .child(self.button("Allow", PLAY, Action::Targeted(b'K', s.id), true, cx)),
        )
    }
    fn summary(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let (headline, note) = brief::current(s);
        let report = s.recap.filter(|_| !self.show_overall);
        let (caption, when, results) = match report {
            Some((0, r)) => ("This game", "Live".into(), brief::game(r, s.lowered > 0)),
            Some((end, r)) => ("Last game", ago(end), brief::game(r, false)),
            None => ("Since start", elapsed(s.impact.uptime), brief::overview(s)),
        };
        let has_game = report.is_some();
        let mut right = col()
            .flex_1()
            .min_w_0()
            .gap(px(16.))
            .child(
                row()
                    .justify_between()
                    .child(title(caption))
                    .child(text(when, 12., SUB)),
            )
            .child(stats(results.stats));
        if results.unconfirmed {
            right = right.child(text("Some changes not confirmed", 13., WARN))
        }
        if s.game_error {
            right = right.child(text("Last game not saved", 13., WARN))
        }
        right = right.child(div().flex_1()).child(
            row()
                .justify_between()
                .child(self.link("history-card", "History", 5, cx))
                .when(s.recap.is_some(), |d| {
                    d.child(
                        row()
                            .id("recap-switch")
                            .cursor_pointer()
                            .py(px(4.))
                            .hover(|d| d.opacity(0.7))
                            .child(text(
                                if has_game { "Since start" } else { "Last game" },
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
                        .w(px(290.))
                        .flex_none()
                        .gap(px(6.))
                        .child(text(headline, 23., INK).font_weight(FontWeight::SEMIBOLD))
                        .when(!note.is_empty(), |d| d.child(text(note, 15., SOFT)))
                        .child(div().flex_1())
                        .child(row().child(if s.pressure() || s.forecast.is_some() {
                            self.link("why", "Check memory", 3, cx)
                        } else {
                            self.link("why", "Activity", 2, cx)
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
        let note = warning.unwrap_or_else(|| match s.checking {
            Some(sec) => format!(
                "Checking, {}s left",
                saqr::review::SECONDS.saturating_sub(sec)
            ),
            None => String::new(),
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
                            .child(text(mem(m.free), 26., INK).font_weight(FontWeight::SEMIBOLD))
                            .child(text("free", 13., DIM)),
                    )
                    .when(!note.is_empty() && !s.pressure(), |d| {
                        d.child(text(note, 14., if alert { WARN } else { DIM }))
                    }),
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
                        format!("{} used", pct(ram)),
                        format!("of {}", mem(Some(self.data.total))),
                    )),
            );
        }
        d.child(row().child(self.link("memory-card", "Details", 3, cx)))
    }
    fn impact(&self) -> Div {
        let i = &self.data.status.impact;
        panel()
            .gap(px(16.))
            .child(
                row()
                    .justify_between()
                    .child(title("Since start"))
                    .child(text(elapsed(i.uptime), 12., SUB)),
            )
            .child(stats([
                ("Times stepped in", i.runs.to_string()),
                ("Background slowed", elapsed(i.seconds)),
                ("Low memory", brief::times(self.data.status.periods)),
            ]))
    }
    fn docker_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut d = panel().child(row().justify_between().child(title("Docker")).child(
            self.button(
                if self.inspecting {
                    "Checking"
                } else {
                    "Check Docker"
                },
                ICONS[1],
                Action::Inspect,
                false,
                cx,
            ),
        ));
        let Some(data) = &self.inspection else {
            return d;
        };
        if data.available.is_some() {
            d = d.child(stats([
                ("Free inside Linux", mem(data.available)),
                ("Reusable cache", mem(data.inactive)),
                ("Swap", mem(data.swap)),
            ]));
        }
        match &data.containers {
            None => d = d.child(text("Docker is not running", 14., DIM)),
            Some(list) if list.is_empty() => {
                d = d.child(text("No containers running", 14., DIM));
            }
            Some(list) => {
                for c in list.iter().take(8) {
                    let used = (c.mib * saqr::text::MIB as f64) as u64;
                    d = d.child(
                        row()
                            .gap(px(12.))
                            .child(text(c.name.clone(), 14., INK).flex_1().min_w_0().truncate())
                            .child(text(format!("{} CPU", c.cpu), 13., DIM))
                            .child(
                                text(saqr::text::size(used), 14., INK)
                                    .w(px(92.))
                                    .text_right(),
                            ),
                    )
                }
                if list.len() > 8 {
                    d = d.child(text(format!("{} more", list.len() - 8), 12., SUB))
                }
            }
        }
        d
    }
    fn memory_check(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.data.status;
        let warning = s.warning();
        let color = if warning.is_some() { WARN } else { INK };
        let mut d = panel().gap(px(12.)).child(
            row()
                .justify_between()
                .gap(px(16.))
                .child(
                    row()
                        .gap(px(9.))
                        .child(
                            text(mem(s.current.free), 26., color).font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(text("free", 14., DIM)),
                )
                .child(row().child(match s.checking {
                    Some(sec) => text(
                        format!("{}s left", saqr::review::SECONDS.saturating_sub(sec)),
                        13.,
                        MINT,
                    ),
                    None => div().child(self.button(
                        "Check memory",
                        ICONS[5],
                        Action::Cmd(b'V'),
                        true,
                        cx,
                    )),
                })),
        );
        if let Some(note) = warning {
            d = d.child(text(note, 14., WARN));
        }
        if let Some(sec) = s.checking {
            let done = (sec as f32 / saqr::review::SECONDS as f32).min(1.);
            d = d.child(
                div().h(px(5.)).rounded_full().bg(rgb(EDGE)).child(
                    div()
                        .h_full()
                        .w(relative(done))
                        .bg(rgb(MINT))
                        .rounded_full(),
                ),
            );
        } else if let Some(r) = &s.review {
            for note in &r.notes {
                d = d.child(text(note.clone(), 14., INK))
            }
            d = d.child(text(format!("Checked {}", ago(r.end)), 12., SUB));
        }
        if let Some((token, name, mib)) = &s.offer {
            let heading = format!("{name} holds {} idle", mem(Some(*mib)));
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(col().flex_1().gap(px(3.)).child(title(heading)).child(text(
                        "May pause briefly when used again",
                        13.,
                        DIM,
                    )))
                    .child(self.button(
                        "Free up",
                        ICONS[3],
                        Action::Targeted(b'L', *token),
                        false,
                        cx,
                    )),
            );
        }
        if let Some(note) = &s.outcome {
            d = d.child(text(note.clone(), 14., MINT));
        }
        d
    }
    fn tray_only(&self, cx: &mut Context<Self>) -> Div {
        let used = self
            .data
            .groups
            .as_ref()
            .and_then(|g| g.groups.get("saqr-studio.exe"))
            .filter(|g| g.count == 1)
            .map(|g| saqr::text::size(g.resident));
        panel().child(
            row()
                .gap(px(16.))
                .child(
                    col()
                        .flex_1()
                        .gap(px(3.))
                        .child(title("Run in the background"))
                        .when_some(used, |d, n| {
                            d.child(text(format!("Closing this window frees {n}"), 13., DIM))
                        }),
                )
                .when(!self.inspecting, |d| {
                    d.child(self.button("Close window", ICONS[0], Action::TrayOnly, false, cx))
                }),
        )
    }
    fn largest(&self) -> Div {
        let mut d = panel().gap(px(11.)).child(title("Biggest apps"));
        let Some(groups) = &self.data.groups else {
            return d.child(text("Loading", 13., DIM));
        };
        let mut rows: Vec<_> = groups
            .groups
            .iter()
            .filter(|(n, _)| {
                n.as_str() != "memory compression"
                    && (n.as_str() != "vmmemwsl" || self.data.extra[2].is_none())
            })
            .map(|(n, g)| (saqr::text::app(n), g.resident))
            .collect();
        if let Some(bytes) = self.data.extra[2] {
            rows.push((saqr::text::app("vmmemwsl"), bytes as u64));
        }
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let max = rows.first().map_or(1, |x| x.1.max(1));
        for (name, n) in rows.into_iter().take(5) {
            let value = saqr::text::size(n);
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
        d
    }
    fn owners(&self) -> Option<Div> {
        let owners = &self.data.groups.as_ref()?.owners;
        if owners.is_empty() {
            return None;
        }
        let mut rows: Vec<_> = owners.iter().collect();
        rows.sort_by_key(|(_, g)| std::cmp::Reverse(g.resident));
        let mut d = panel().child(title("Dev tools started by"));
        for (name, g) in rows {
            let name = if name == "unresolved" { "Other" } else { name };
            d = d.child(pair(name.to_string(), saqr::text::size(g.resident)))
        }
        Some(d)
    }
    fn ranking(&self, cx: &mut Context<Self>) -> Div {
        let Some(groups) = &self.data.groups else {
            return panel().child(text("Loading", 14., DIM));
        };
        let mut items: Vec<_> = groups.groups.iter().collect();
        items.sort_by_key(|(_, g)| {
            std::cmp::Reverse(if self.by_commit { g.commit } else { g.resident })
        });
        let sort = self.button(
            if self.by_commit {
                "Sort by used"
            } else {
                "Sort by reserved"
            },
            "M6 5v14 M2 15l4 4 4-4 M13 6h9 M13 11h6 M13 16h3",
            Action::Sort,
            false,
            cx,
        );
        let mut d = panel().child(
            row()
                .justify_between()
                .child(title("Memory by app"))
                .child(sort),
        );
        let by_commit = self.by_commit;
        let line = |a: String, b: String, c: String, head: bool| {
            let n = if head { 12. } else { 14. };
            let color = |on: bool| match (head, on) {
                (true, _) => SUB,
                (_, true) => INK,
                _ => DIM,
            };
            row()
                .h(px(31.))
                .gap(px(12.))
                .border_b_1()
                .border_color(rgb(EDGE))
                .child(text(a, n, color(true)).flex_1().min_w_0().truncate())
                .child(text(b, n, color(!by_commit)).w(px(100.)).text_right())
                .child(text(c, n, color(by_commit)).w(px(100.)).text_right())
        };
        d = d.child(line("App".into(), "Used".into(), "Reserved".into(), true));
        for (name, g) in items {
            let name = saqr::text::app(name);
            d = d.child(line(
                if g.count > 1 {
                    format!("{name}  ×{}", g.count)
                } else {
                    name
                },
                saqr::text::size(g.resident),
                saqr::text::size(g.commit),
                false,
            ))
        }
        d
    }
    fn heat(&self, cx: &mut Context<Self>) -> Div {
        let idle = matches!(self.data.status.lab.as_str(), "idle" | "failed");
        let mut d = panel().child(
            row()
                .justify_between()
                .child(title("GPU heat"))
                .when(idle, |d| {
                    d.child(self.button("Check GPU", ICONS[2], Action::Cmd(b'T'), false, cx))
                }),
        );
        if let Some((when, message)) = self
            .data
            .reports
            .iter()
            .find_map(|r| r.heat.as_ref().map(|v| (r.when, v)))
        {
            d = d
                .child(text(message.clone(), 15., INK))
                .child(text(ago(when), 12., SUB));
        }
        d
    }
    fn lab(&self, cx: &mut Context<Self>) -> Div {
        let state = self.data.status.lab.as_str();
        let armed = state == "armed";
        let busy = matches!(state, "running" | "frames");
        let status = match state {
            "armed" => "Waiting for your game",
            "running" | "frames" => "Recording",
            "failed" => "Last recording failed",
            _ => "",
        };
        let mut buttons = row().gap(px(10.));
        if !busy && !armed {
            buttons =
                buttons.child(self.button("Memory, 30s", ICONS[3], Action::Cmd(b'M'), false, cx));
        }
        if !busy {
            buttons = buttons.child(self.button(
                if armed { "Cancel" } else { "Next game, 60s" },
                ICONS[4],
                Action::Cmd(if armed { b'X' } else { b'C' }),
                false,
                cx,
            ));
        }
        panel().child(
            row()
                .justify_between()
                .gap(px(16.))
                .child(
                    row()
                        .gap(px(12.))
                        .child(title("Record"))
                        .child(text(status, 13., ACCENT)),
                )
                .child(buttons),
        )
    }
    fn focus_time(&self, a: saqr::activity::Activity) -> Div {
        let total = a.total_ms();
        let mut d = panel().child(title("Your time since start"));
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
        d
    }
    fn history(&self) -> Div {
        let mut out = col().gap(px(15.));
        if self.data.online
            && let Some(activity) = self.data.status.activity
        {
            out = out.child(self.focus_time(activity));
        }
        if self.data.status.history_error {
            out = out.child(text("History could not be saved", 14., WARN));
        }
        let mut games = panel().child(title("Games"));
        if self.data.status.game_error {
            games = games.child(text("Last game not saved", 13., WARN));
        }
        match &self.data.sessions {
            None => games = games.child(text("Unavailable", 13., DIM)),
            Some(items) if items.is_empty() => {
                games = games.child(text("No games yet", 14., DIM));
            }
            Some(items) => {
                for (end, r) in items.iter().take(5) {
                    games = games.child(
                        row()
                            .items_start()
                            .gap(px(16.))
                            .pt(px(12.))
                            .border_t_1()
                            .border_color(rgb(EDGE))
                            .child(text(ago(*end), 13., SUB).w(px(90.)).pt(px(6.)))
                            .child(stats(brief::game(*r, false).stats).flex_1()),
                    );
                }
            }
        }
        out = out.child(games);
        let days = match &self.data.days {
            Some(days) if !days.is_empty() => days,
            _ => return out.child(panel().child(text("No history yet", 14., DIM))),
        };
        let mut table = panel().child(title("Last 14 days"));
        let cells = |values: [String; 6], header: bool| {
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
            ["Day", "On", "Gaming", "Slowed", "Low memory", "Least free"].map(str::to_string),
            true,
        ));
        for d in days.iter().rev() {
            table = table.child(
                cells(
                    [
                        d.date.clone(),
                        elapsed(d.observed),
                        elapsed(d.gaming),
                        elapsed(d.managed),
                        elapsed(d.pressure),
                        mem(d.free.map(|v| v as u64)),
                    ],
                    false,
                )
                .border_t_1()
                .border_color(rgb(EDGE)),
            );
        }
        out.child(table)
    }
    fn reports(&self, cx: &mut Context<Self>) -> Div {
        let mut d = panel().child(title("Recordings"));
        if self.data.reports.is_empty() {
            d = d.child(text("No recordings yet", 13., DIM))
        }
        for (i, r) in self.data.reports.iter().enumerate() {
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(
                        col()
                            .flex_1()
                            .child(text(report_name(&r.name), 14., INK))
                            .child(text(ago(r.when), 13., DIM)),
                    )
                    .child(div().id(("report", i)).child(self.button(
                        "Open",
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
                                        if s.paused {
                                            "Paused".to_string()
                                        } else {
                                            saqr::text::app(&s.foreground)
                                        }
                                    } else {
                                        "SAQR is off".into()
                                    },
                                    13.,
                                    DIM,
                                )),
                        ),
                )
                .child(if live {
                    self.button(
                        if s.paused { "Resume" } else { "Pause" },
                        if s.paused { PLAY } else { PAUSE },
                        Action::Cmd(if s.paused { b'R' } else { b'P' }),
                        s.paused,
                        cx,
                    )
                } else {
                    self.button("Start SAQR", PLAY, Action::Start, true, cx)
                }),
        );
        if let Some(n) = &self.notice {
            content = content.child(text(n.clone(), 13., ACCENT))
        }
        content = match self.page {
            0 => content
                .when(live, |d| d.child(self.modes(cx)))
                .when(live && s.storage.disks.iter().any(|d| d.alert() > 0), |d| {
                    d.child(self.storage_link(cx))
                })
                .when(live, |d| {
                    d.child(self.summary(cx))
                        .when_some(s.suggestions.first(), |d, item| {
                            d.child(self.suggestion(item, cx))
                        })
                        .when(s.game || s.lab == "frames", |d| {
                            d.child(self.frame_link(cx))
                        })
                        .child(
                            row()
                                .items_start()
                                .gap(px(15.))
                                .child(self.graph(cx))
                                .child(self.memory_card(cx)),
                        )
                        .child(self.activity(true, cx))
                })
                .when(!live, |d| {
                    d.child(
                        panel().child(
                            row()
                                .justify_between()
                                .child(title("SAQR is off"))
                                .child(self.link("offline", "History", 5, cx)),
                        ),
                    )
                }),
            1 => content
                .child(self.ranking(cx))
                .when_some(self.owners(), |d, owners| d.child(owners)),
            2 => content
                .when(live, |d| d.child(self.impact()).child(self.metrics()))
                .child(self.activity(false, cx).flex_none()),
            3 => content
                .child(self.memory_check(cx))
                .child(self.largest())
                .child(self.docker_panel(cx))
                .when(live, |d| d.child(self.tray_only(cx))),
            6 => content.child(self.storage(cx)),
            5 => content.child(self.history()),
            _ => content
                .child(self.frame_panel(cx))
                .child(self.heat(cx))
                .child(self.lab(cx))
                .child(self.reports(cx)),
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
fn report_name(folder: &str) -> &'static str {
    if folder.starts_with("game-") {
        "Game session"
    } else if folder.starts_with("memory-") {
        "Memory"
    } else {
        "Performance"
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
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--recap") {
        if let Some(s) = feed::exchange(b'?').ok().and_then(|x| Status::parse(&x)) {
            println!("{}", brief::overview(&s).line());
            if let Some((end, r)) = s.recap {
                println!("{}", brief::game(r, s.lowered > 0 && end == 0).line());
            }
            return;
        }
        std::process::exit(1);
    }
    if std::env::args().nth(1).as_deref() == Some("--auto") {
        if let Some(a) = feed::exchange(b'?')
            .ok()
            .and_then(|x| Status::parse(&x))
            .map(|s| s.auto)
        {
            println!("{}|{:?}|{}", a.situation, a.enter_cpu, a.reason);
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
