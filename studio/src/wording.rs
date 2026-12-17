//! Keeps what people read short and plain. Scans the text in every screen and message source.
const SOURCES: [(&str, &str); 14] = [
    ("main.rs", include_str!("main.rs")),
    ("brief.rs", include_str!("brief.rs")),
    ("storage.rs", include_str!("storage.rs")),
    ("frames.rs", include_str!("frames.rs")),
    ("feed.rs", include_str!("feed.rs")),
    ("visual.rs", include_str!("visual.rs")),
    ("bridge.rs", include_str!("../../src/bridge.rs")),
    ("suggest.rs", include_str!("../../src/suggest.rs")),
    ("coordination.rs", include_str!("../../src/coordination.rs")),
    ("memory_check.rs", include_str!("../../src/memory_check.rs")),
    ("review.rs", include_str!("../../src/review.rs")),
    ("forecast.rs", include_str!("../../src/forecast.rs")),
    ("recovery.rs", include_str!("../../src/recovery.rs")),
    ("storage/mod", include_str!("../../src/storage.rs")),
];
const WORDS: usize = 16;
const JARGON: [&str; 12] = [
    "GiB",
    "MiB",
    "PID",
    "thread",
    "threads",
    "commit",
    "priority",
    "priorities",
    "executable",
    "scheduling",
    "I’ll",
    "I’m",
];
fn literals(source: &str) -> Vec<String> {
    let shipped = source.split("#[cfg(test)]").next().unwrap_or_default();
    let mut out = Vec::new();
    for line in shipped.lines() {
        let line = line.trim_start();
        if line.starts_with("//") || line.contains("expect(") {
            continue;
        }
        let mut open: Option<String> = None;
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match (c, &mut open) {
                ('\\', Some(s)) => {
                    chars.next();
                    s.push(' ');
                }
                ('"', None) => open = Some(String::new()),
                ('"', Some(_)) => out.extend(open.take()),
                (c, Some(s)) => s.push(c),
                _ => {}
            }
        }
    }
    out
}
fn words(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphabetic()))
        .filter(|w| w.len() > 1 && w.chars().all(|c| c.is_alphabetic() || c == '’'))
        .collect()
}
fn problem(text: &str) -> Option<String> {
    let found = words(text);
    if found.len() < 2 {
        return None;
    }
    if found.len() > WORDS {
        return Some(format!(
            "{} words. Show a number or a short label instead of an explanation",
            found.len()
        ));
    }
    if text.contains('—') {
        return Some("has a long dash. Use a comma or a period".into());
    }
    found.iter().find(|w| JARGON.contains(w)).map(|w| {
        format!("says {w}. Say what it means for the person, such as \"slowed\" or \"free\"")
    })
}
#[test]
fn every_screen_stays_short_and_plain() {
    let bad: Vec<_> = SOURCES
        .iter()
        .flat_map(|(file, source)| {
            literals(source)
                .into_iter()
                .filter_map(move |s| problem(&s).map(|why| format!("{file}: \"{s}\" {why}")))
        })
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
#[test]
fn the_check_catches_what_it_should() {
    assert!(problem("Lowered priority on threads").is_some());
    assert!(problem("2.0 GiB free now").is_some());
    assert!(problem(&"word ".repeat(17)).is_some());
    assert!(problem("Memory is low").is_none());
    assert!(problem("M3 3h7v7H3z M14 3h7v7h-7z").is_none());
    assert!(literals("let a = \"x y\"; // \"no\"\n// \"gone\"").contains(&"x y".to_string()));
}
