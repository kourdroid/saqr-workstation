use super::*;
use saqr::storage::{CRITICAL, Drive, GIB, LOW, NAMES, Receipt, View};
const AMBER: u32 = 0xeeb868;
const LETTERS: [&str; 2] = ["C:", "D:"];
fn size(n: u64) -> String {
    if n >= GIB {
        format!("{:.1} GiB", n as f64 / GIB as f64)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n != 0 {
        format!("{} KiB", n.div_ceil(1024))
    } else {
        "0 B".into()
    }
}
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
        return card
            .child(title(name))
            .child(text("Drive unavailable", 15., DIM));
    }
    let free = (d.free as f32 / d.total as f32).clamp(0., 1.);
    let msg = if d.to_critical > 0 {
        format!(
            "At this pace, under 10 GiB free in about {} min",
            d.to_critical
        )
    } else if d.loss >= 64 << 20 && d.minutes > 0 {
        format!("{} less free space in {} min", size(d.loss), d.minutes)
    } else if d.free < CRITICAL {
        format!("Free {} more to reach 10 GiB.", size(CRITICAL - d.free))
    } else if d.low() {
        format!("{} short of the 30 GiB reserve", size(LOW - d.free))
    } else {
        "Enough space for now".into()
    };
    card.child(row().justify_between().child(title(name)).child(text(
        format!("{:.1}% free", free * 100.),
        13.,
        tone(d),
    )))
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
    .child(text(msg, 13., DIM))
}
fn watch(v: &View) -> Div {
    let mut list = panel().child(
        row()
            .justify_between()
            .child(title("What grew?"))
            .child(text(
                if v.previous > 0 {
                    format!("Compared with {}", ago(v.previous))
                } else {
                    "Waiting for two complete scans".into()
                },
                13.,
                DIM,
            )),
    );
    if v.checked == 0 {
        return list.child(text(
            "I’ll check selected folders in the background.",
            14.,
            DIM,
        ));
    }
    let mut ids: Vec<_> = (0..NAMES.len()).filter(|&i| v.sizes[i] > 0).collect();
    ids.sort_by_key(|&i| std::cmp::Reverse((v.growth[i], v.sizes[i])));
    if v.previous > 0 {
        let note = if let Some(&i) = ids.first().filter(|&&i| v.growth[i] >= 1 << 20) {
            format!(
                "{} grew the most, adding {} on {}",
                NAMES[i],
                size(v.growth[i]),
                LETTERS[v.drives[i] as usize]
            )
        } else {
            "No monitored location grew by 1 MiB or more.".into()
        };
        list = list.child(text(note, 14., SOFT));
    }
    for i in ids {
        let delta = if v.growth[i] > 0 {
            format!("+{}", size(v.growth[i]))
        } else {
            String::new()
        };
        let tag = if let Some(&n) = v.eligible.get(i) {
            if n > 0 {
                format!("{} eligible", size(n))
            } else {
                "Nothing expired".into()
            }
        } else {
            "Watch only".into()
        };
        list = list.child(
            row()
                .gap(px(10.))
                .child(text(LETTERS[v.drives[i] as usize], 13., SUB).w(px(22.)))
                .child(text(NAMES[i], 14., INK).flex_1().min_w_0())
                .child(text(delta, 13., AMBER).w(px(100.)).text_right())
                .child(text(size(v.sizes[i]), 14., INK).w(px(102.)).text_right())
                .child(text(tag, 13., DIM).w(px(145.)).text_right()),
        );
    }
    list.child(text("These are file sizes in selected locations. A virtual disk can occupy a different amount of space on Windows.",12.,SUB))
}
fn pending(v: &View) -> Vec<&'static str> {
    (0..NAMES.len())
        .filter(|&i| v.measured[i] == 0)
        .map(|i| NAMES[i])
        .collect()
}
fn verdict(r: &Receipt) -> String {
    let verb = if r.files == 0 && !r.complete {
        "No removals recorded".into()
    } else if r.files == 0 {
        "Nothing was removed".into()
    } else {
        format!(
            "{} {} removed ({})",
            r.files,
            if r.files == 1 { "file" } else { "files" },
            size(r.bytes)
        )
    };
    let stopped = if r.complete { "" } else { ", stopped early" };
    let skipped = if r.skipped > 0 {
        format!(", {} skipped", r.skipped)
    } else {
        String::new()
    };
    format!("{verb}{skipped}{stopped}")
}
fn refill(r: &Receipt) -> String {
    if r.bytes == 0 {
        String::new()
    } else if r.refill_at == 0 {
        "Refill not measured yet".into()
    } else if r.refill == 0 {
        "None of it came back".into()
    } else {
        format!("{} came back", size(r.refill))
    }
}
impl Studio {
    fn receipts(&self) -> Div {
        let mut d = panel().child(
            row()
                .justify_between()
                .child(title("Cleanup receipts"))
                .child(text("Five most recent", 12., SUB)),
        );
        let Some(list) = &self.data.receipts else {
            return d.child(text(
                "I can’t read storage-receipts.csv. I left the file as it is.",
                14.,
                WARN,
            ));
        };
        if list.is_empty() {
            return d.child(text(
                "No cleanups recorded yet. Each one will show what was removed, what it freed on C: and how much came back.",
                14.,
                DIM,
            ));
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
                            "{}  ·  {}  ·  C: free space {} to {}",
                            ago(r.at),
                            if r.automatic {
                                "Automatic"
                            } else {
                                "You asked for it"
                            },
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
                let mut note = format!("{}  {} free", LETTERS[i], size(d.free));
                if d.to_critical > 0 {
                    note.push_str(&format!("  •  ~{} min to 10 GiB", d.to_critical))
                } else if d.loss >= 2 * GIB && d.minutes > 0 {
                    note.push_str(&format!("  •  {} used in {} min", size(d.loss), d.minutes))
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
            .child(text(notes.join("      /      "), 14., color).flex_1())
            .child(self.link("storage-link", "Review storage", 6, cx))
    }
    fn development(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        let i = &self.data.status.insights;
        let mut h = row()
            .min_h(px(34.))
            .justify_between()
            .child(title("Development folders"));
        if ready {
            h = h.child(self.button("Review folders", FOLDER, Action::Cmd(b'J'), false, cx));
        }
        if i.active == "development" {
            h = h.child(text("Checking temporary folders…", 14., MINT));
        }
        let mut d = panel().child(h);
        if i.reviewed > 0 {
            d = d.child(text(
                format!("{}   /   {}", ago(i.reviewed), i.development),
                13.,
                SOFT,
            ));
            if let Some((name, _, bytes, _, _)) = i
                .folders
                .iter()
                .filter(|(name, _, n, _, _)| {
                    *n > 0
                        && (name.ends_with("SAQR debug builds") || name.ends_with("npm downloads"))
                })
                .max_by_key(|row| row.2)
            {
                let cost = if name.ends_with("npm downloads") {
                    "Clearing this cache may require downloading packages again."
                } else {
                    "These files can be rebuilt after testing finishes."
                };
                d = d.child(
                    text(format!("{name} uses {}. {cost}", size(*bytes)), 14., SOFT).w_full(),
                );
            }
            for (name, count, n, old, bytes) in &i.folders {
                d = d.child(
                    row()
                        .justify_between()
                        .child(text(
                            format!(
                                "{name}   ·   {count} {}",
                                if *count == 1 { "folder" } else { "folders" }
                            ),
                            14.,
                            INK,
                        ))
                        .child(text(
                            format!(
                                "{} total   /   {old} unchanged ({})",
                                size(*n),
                                size(*bytes)
                            ),
                            13.,
                            DIM,
                        )),
                );
            }
            if !i.folders.is_empty() {
                d = d.child(text(
                    format!(
                        "{} identical extra copies found ({}) in the files I compared.",
                        i.duplicates.0,
                        size(i.duplicates.1)
                    ),
                    14.,
                    SOFT,
                ));
            }
        }
        d.child(text("Review only. Folders with no changes for 14 days may still be in use. Sizes are estimates, not guaranteed savings.",13.,DIM))
    }
    fn writes(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        let i = &self.data.status.insights;
        let mut h = row()
            .min_h(px(34.))
            .justify_between()
            .child(title("Which apps are writing?"));
        if ready {
            h = h.child(self.button("Check for 5s", ICONS[2], Action::Cmd(b'I'), false, cx));
        }
        if i.active == "writes" {
            h = h.child(text("Measuring…", 14., MINT));
        }
        let mut d = panel().child(h);
        if i.checked > 0 {
            d = d.child(text(
                format!("{}  /  {}", ago(i.checked), i.writers),
                13.,
                SOFT,
            ));
            for (name, n) in &i.notes {
                d = d.child(
                    row()
                        .justify_between()
                        .child(text(name.clone(), 14., INK))
                        .child(text(size(*n), 14., MINT)),
                );
            }
        }
        d.child(text("App totals can include network traffic. Disk writes cover all drives. Writing data doesn’t always use more space.",13.,DIM))
    }
    pub(super) fn storage(&self, cx: &mut Context<Self>) -> Div {
        if !self.data.online {
            return panel().child(title("Storage is offline")).child(text(
                "Start the controller to check your drives.",
                14.,
                DIM,
            ));
        }
        let v = &self.data.status.storage;
        let ready = !v.held && !v.busy && self.data.status.insights.active.is_empty();
        let fresh = v.fresh(feed::now());
        let can_clear = ready && fresh && v.candidates() > 0;
        let headline = if v.clearing {
            "Clearing old cache files…".into()
        } else if v.busy {
            "Checking storage…".into()
        } else if v.checked == 0 {
            "Waiting for the first scan".into()
        } else if v.candidates() == 0 {
            "No expired caches to clear".into()
        } else {
            format!("{} in older caches on C:", size(v.candidates()))
        };
        let mut head = row()
            .min_h(px(34.))
            .gap(px(10.))
            .child(div().flex_1().child(title(headline)));
        if ready {
            head = head.child(self.button("Scan now", ICONS[5], Action::Cmd(b'S'), false, cx))
        }
        if can_clear {
            head = head.child(self.button(
                "Delete expired caches",
                ICONS[6],
                Action::Cmd(b'H'),
                true,
                cx,
            ))
        }
        let mut box1 = panel().child(head);
        if v.error {
            box1=box1.child(text("I couldn’t finish or save the last storage action. Check the SAQR folder and available space.",14.,WARN));
        }
        let waiting = if v.checked > 0 {
            pending(v)
        } else {
            Vec::new()
        };
        let state = if v.held {
            self.data.status.insights.reason.clone()
        } else if !waiting.is_empty() {
            format!(
                "Still to measure: {}. I pick up where I left off when the PC is calmer.",
                waiting.join(", ")
            )
        } else if v.checked == 0 {
            "I check free space on C: and D: at least once a minute.".into()
        } else if !fresh && v.candidates() > 0 {
            format!(
                "Last checked {}. Scan again to review what can be deleted.",
                ago(v.checked)
            )
        } else {
            format!(
                "Last checked {}. I look for Node, Jest, Go and Expo cache files at least 14 days old.",
                ago(v.checked)
            )
        };
        // Keep the controls below this status still when CPU pressure changes.
        let reason = &self.data.status.insights.reason;
        let hint = if !v.held
            && !reason.is_empty()
            && waiting.is_empty()
            && (fresh || v.candidates() == 0)
        {
            text(reason.clone(), 14., AMBER)
        } else {
            text(state, 14., SOFT)
        };
        box1 = box1.child(hint);
        if can_clear {
            box1=box1.child(text("Deletion is permanent. I recheck each file and stop at 4,096 files or 1 GiB. Some tools may need to rebuild or download files again.",13.,AMBER));
        }
        if v.cleaned > 0 {
            box1=box1.child(text(format!("Last cleanup {}   /   {} files removed ({})   •   {} skipped",ago(v.cleaned),v.removed,size(v.bytes),v.skipped),14.,INK))
                .child(text(format!("C: free space went from {} to {} during cleanup. Other apps can affect the difference.",size(v.before),size(v.after)),13.,DIM));
        }
        let toggle = self.button(
            if v.auto {
                "Turn off auto cleanup"
            } else {
                "Enable auto cleanup"
            },
            ICONS[6],
            Action::Cmd(if v.auto { b'D' } else { b'B' }),
            false,
            cx,
        );
        box1=box1.child(row().gap(px(20.)).pt(px(12.)).border_t_1().border_color(rgb(EDGE))
            .child(col().gap(px(5.)).flex_1().min_w_0().child(text(if v.auto{"Automatic cleanup is on"}else{"Automatic cleanup is off"},15.,INK))
            .child(text("If C: drops below 10 GiB free, I wait for 2 idle minutes before deleting expired caches.",13.,DIM).w_full()).child(text("Once a day at most. At least 64 MiB must qualify. I delete up to 1 GiB permanently.",13.,DIM).w_full())).child(toggle));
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
        assert_eq!(
            verdict(&r),
            "1 file removed (3.0 GiB), 2 skipped, stopped early"
        );
        assert_eq!(refill(&r), "Refill not measured yet");
        r.refill_at = 9;
        assert_eq!(refill(&r), "None of it came back");
        r.refill = GIB;
        assert_eq!(refill(&r), "1.0 GiB came back");
        r = Receipt {
            complete: true,
            ..Default::default()
        };
        assert_eq!(
            (verdict(&r), refill(&r)),
            ("Nothing was removed".into(), String::new())
        );
        r.complete = false;
        assert_eq!(verdict(&r), "No removals recorded, stopped early");
    }
}
