use super::*;
use saqr::{
    storage::{CRITICAL, Drive, GIB, NAMES, Receipt, View},
    text::size,
};
const AMBER: u32 = 0xeeb868;
const LETTERS: [&str; 2] = ["C:", "D:"];
fn tone(d: Drive) -> u32 {
    match d.alert() {
        3 => WARN,
        1 | 2 => AMBER,
        _ => MINT,
    }
}
fn drive_card(name: &'static str, d: Drive) -> Div {
    let card = panel().flex_1().min_w_0().gap(px(8.));
    if d.total == 0 {
        return card.child(title(name)).child(text("Not found", 14., DIM));
    }
    let free = (d.free as f32 / d.total as f32).clamp(0., 1.);
    let msg = if d.to_critical > 0 {
        format!("Almost full in about {} min", d.to_critical)
    } else if d.free < CRITICAL {
        "Almost full".into()
    } else if d.loss >= 64 << 20 && d.minutes > 0 {
        format!("{} used in {} min", size(d.loss), d.minutes)
    } else if d.low() {
        "Getting full".into()
    } else {
        String::new()
    };
    card.child(
        row()
            .justify_between()
            .child(title(name))
            .child(text(msg, 13., tone(d))),
    )
    .child(
        row()
            .gap(px(8.))
            .child(text(size(d.free), 25., INK).font_weight(FontWeight::SEMIBOLD))
            .child(text(format!("free of {}", size(d.total)), 13., DIM)),
    )
    .child(
        row()
            .w_full()
            .h(px(7.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(0x38383d))
            .child(div().flex_1())
            .child(div().h_full().w(relative(free)).bg(rgb(tone(d)))),
    )
}
fn watch(v: &View) -> Div {
    let mut list = panel().child(
        row()
            .justify_between()
            .child(title("What’s growing"))
            .when(v.previous > 0, |d| {
                d.child(text(format!("Since {}", ago(v.previous)), 13., SUB))
            }),
    );
    let mut ids: Vec<_> = (0..NAMES.len()).filter(|&i| v.sizes[i] > 0).collect();
    if ids.is_empty() {
        return list.child(text("Not scanned yet", 14., DIM));
    }
    ids.sort_by_key(|&i| std::cmp::Reverse((v.growth[i], v.sizes[i])));
    for i in ids {
        let delta = if v.growth[i] > 0 {
            format!("+{}", size(v.growth[i]))
        } else {
            String::new()
        };
        list = list.child(
            row()
                .gap(px(10.))
                .child(text(LETTERS[v.drives[i] as usize], 13., SUB).w(px(22.)))
                .child(text(NAMES[i], 14., INK).flex_1().min_w_0())
                .child(text(delta, 13., AMBER).w(px(100.)).text_right())
                .child(text(size(v.sizes[i]), 14., INK).w(px(102.)).text_right()),
        );
    }
    list
}
fn pending(v: &View) -> usize {
    v.measured.iter().filter(|&&at| at == 0).count()
}
fn verdict(r: &Receipt) -> String {
    let mut parts = vec![if r.files > 0 {
        format!("{} freed", size(r.bytes))
    } else {
        "Nothing removed".into()
    }];
    if r.skipped > 0 {
        parts.push(format!("{} skipped", r.skipped));
    }
    if !r.complete {
        parts.push("stopped early".into());
    }
    parts.join(", ")
}
fn refill(r: &Receipt) -> String {
    if r.bytes == 0 || r.refill_at == 0 || r.refill == 0 {
        String::new()
    } else {
        format!("{} came back", size(r.refill))
    }
}
impl Studio {
    fn receipts(&self) -> Div {
        let mut d = panel().child(title("Cleaned"));
        let Some(list) = &self.data.receipts else {
            return d.child(text("Unavailable", 14., DIM));
        };
        if list.is_empty() {
            return d.child(text("Nothing yet", 14., DIM));
        }
        for r in list.iter().rev().take(5) {
            d = d.child(
                col()
                    .gap(px(5.))
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .child(
                        row()
                            .justify_between()
                            .child(text(verdict(r), 14., INK))
                            .child(text(refill(r), 13., AMBER)),
                    )
                    .child(text(
                        format!(
                            "{}  ·  {}  ·  C: {} to {} free",
                            ago(r.at),
                            if r.automatic { "Auto" } else { "By you" },
                            size(r.before),
                            size(r.after)
                        ),
                        13.,
                        DIM,
                    )),
            );
        }
        d
    }
    pub(super) fn storage_link(&self, cx: &mut Context<Self>) -> Div {
        let drives = self.data.status.storage.disks;
        let mut notes = Vec::new();
        for (i, d) in drives.iter().enumerate() {
            if d.alert() > 0 {
                let mut note = format!("{} {} free", LETTERS[i], size(d.free));
                if d.to_critical > 0 {
                    note.push_str(&format!(", almost full in about {} min", d.to_critical))
                } else if d.loss >= 2 * GIB && d.minutes > 0 {
                    note.push_str(&format!(", {} used in {} min", size(d.loss), d.minutes))
                }
                notes.push(note);
            }
        }
        let color = if drives.iter().any(|d| d.alert() == 3) {
            WARN
        } else {
            AMBER
        };
        row()
            .gap(px(10.))
            .child(icon(ICONS[6], color, 16.))
            .child(text(notes.join("     "), 14., color).flex_1())
            .child(self.link("storage-link", "Storage", 6, cx))
    }
    fn development(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        let i = &self.data.status.insights;
        let mut d = panel().child(
            row()
                .min_h(px(34.))
                .justify_between()
                .child(title("Project folders"))
                .when(ready, |h| {
                    h.child(self.button("Check folders", FOLDER, Action::Cmd(b'J'), false, cx))
                })
                .when(i.active == "development", |h| {
                    h.child(text("Checking", 14., MINT))
                }),
        );
        if i.reviewed == 0 {
            return d.when(i.active != "development", |d| {
                d.child(text("Not checked yet", 14., DIM))
            });
        }
        for (name, _, bytes, _, old) in i.folders.iter().filter(|f| f.2 > 0) {
            d = d.child(
                row()
                    .gap(px(16.))
                    .child(text(name.clone(), 14., INK).flex_1().min_w_0())
                    .when(*old > 0, |d| {
                        d.child(text(
                            format!("{} untouched for 14 days", size(*old)),
                            13.,
                            DIM,
                        ))
                    })
                    .child(text(size(*bytes), 14., INK).w(px(92.)).text_right()),
            );
        }
        if i.duplicates.1 > 0 {
            d = d.child(pair("Duplicate files", size(i.duplicates.1)));
        }
        d.child(text(
            format!("{}  ·  {}", ago(i.reviewed), i.development),
            12.,
            SUB,
        ))
    }
    fn writes(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        let i = &self.data.status.insights;
        let mut d = panel().child(
            row()
                .min_h(px(34.))
                .justify_between()
                .child(title("Disk and network writes"))
                .when(ready, |h| {
                    h.child(self.button("Check writes", ICONS[2], Action::Cmd(b'I'), false, cx))
                })
                .when(i.active == "writes", |h| {
                    h.child(text("Checking", 14., MINT))
                }),
        );
        if i.checked == 0 {
            return d.when(i.active != "writes", |d| {
                d.child(text("Not checked yet", 14., DIM))
            });
        }
        for (name, n) in &i.notes {
            d = d.child(
                row()
                    .justify_between()
                    .child(text(saqr::text::app(name), 14., INK))
                    .child(text(size(*n), 14., INK)),
            );
        }
        d.child(text(
            format!("{}  ·  {}", ago(i.checked), i.writers),
            12.,
            SUB,
        ))
    }
    pub(super) fn storage(&self, cx: &mut Context<Self>) -> Div {
        if !self.data.online {
            return panel().child(title("SAQR is off"));
        }
        let v = &self.data.status.storage;
        let ready = !v.held && !v.busy && self.data.status.insights.active.is_empty();
        let fresh = v.fresh(feed::now());
        let can_clear = ready && fresh && v.candidates() > 0;
        let headline = if v.clearing {
            "Cleaning".into()
        } else if v.busy {
            "Scanning".into()
        } else if v.checked == 0 {
            "Not scanned yet".into()
        } else if v.candidates() == 0 {
            "Nothing to clean".into()
        } else {
            format!("{} to clean", size(v.candidates()))
        };
        let mut head = row()
            .min_h(px(34.))
            .gap(px(10.))
            .child(div().flex_1().child(title(headline)));
        if ready {
            head = head.child(self.button("Scan", ICONS[5], Action::Cmd(b'S'), false, cx))
        }
        if can_clear {
            head = head.child(self.button("Clean up", ICONS[6], Action::Cmd(b'H'), true, cx))
        }
        let mut box1 = panel().child(head);
        if v.error {
            box1 = box1.child(text("Last scan didn’t finish", 14., WARN));
        }
        let reason = &self.data.status.insights.reason;
        let left = if v.checked > 0 { pending(v) } else { 0 };
        // One line that never disappears, so the controls below it stay still.
        let state = if !reason.is_empty() {
            reason.clone()
        } else if left > 0 {
            format!("{left} folders left to measure")
        } else if v.checked == 0 {
            "Starts on its own".into()
        } else {
            format!("Scanned {}", ago(v.checked))
        };
        box1 = box1.child(text(state, 14., SOFT));
        if can_clear {
            box1 = box1.child(text(
                "Old Node, Jest, Go and Expo caches. Deleted for good.",
                13.,
                AMBER,
            ));
        }
        let toggle = self.button(
            if v.auto { "Turn off" } else { "Turn on" },
            ICONS[6],
            Action::Cmd(if v.auto { b'D' } else { b'B' }),
            false,
            cx,
        );
        box1=box1.child(row().gap(px(20.)).pt(px(12.)).border_t_1().border_color(rgb(EDGE))
            .child(col().gap(px(3.)).flex_1().min_w_0()
                .child(title(if v.auto { "Auto cleanup is on" } else { "Auto cleanup is off" }))
                .child(text("When C: drops below 10 GB. Deletes old caches for good, up to 1 GB a day.", 13., DIM).w_full()))
            .child(toggle));
        col()
            .gap(px(15.))
            .flex_none()
            .child(
                row()
                    .gap(px(15.))
                    .items_stretch()
                    .child(drive_card("C:", v.disks[0]))
                    .child(drive_card("D:", v.disks[1])),
            )
            .child(box1)
            .child(self.receipts())
            .child(self.writes(ready, cx))
            .child(self.development(ready, cx))
            .child(watch(v))
    }
}
#[cfg(test)]
mod tests {
    use super::{GIB, Receipt, refill, verdict};
    #[test]
    fn receipts_separate_removed_refilled_and_unknown() {
        let mut r = Receipt {
            files: 1,
            bytes: 3 * GIB,
            skipped: 2,
            ..Default::default()
        };
        assert_eq!(verdict(&r), "3.0 GB freed, 2 skipped, stopped early");
        assert_eq!(refill(&r), "");
        r.refill_at = 9;
        assert_eq!(refill(&r), "");
        r.refill = GIB;
        assert_eq!(refill(&r), "1.0 GB came back");
        r = Receipt {
            complete: true,
            ..Default::default()
        };
        assert_eq!(verdict(&r), "Nothing removed");
        r.complete = false;
        assert_eq!(verdict(&r), "Nothing removed, stopped early");
    }
}
