//! The one place that turns numbers and program names into words people read.
pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;
/// Uses the same 1024-based units and labels as Windows.
pub fn size(bytes: u64) -> String {
    if bytes >= GIB {
        format!("{:.1} GB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{} MB", bytes / MIB)
    } else if bytes > 0 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        "0 MB".into()
    }
}
pub fn app(image: &str) -> String {
    if image.is_empty() {
        return String::new();
    }
    let lower = image.to_ascii_lowercase();
    let known = match lower.as_str() {
        "node.exe" => "Node.js",
        "python.exe" | "pythonw.exe" => "Python",
        "bun.exe" => "Bun",
        "vmmemwsl" | "vmmemwsl.exe" => "Docker and Linux",
        "memory compression" => "Windows",
        "adobe premiere pro.exe" => "Premiere Pro",
        "afterfx.exe" => "After Effects",
        "chrome.exe" => "Chrome",
        "msedge.exe" => "Edge",
        "explorer.exe" => "File Explorer",
        "saqr.exe" => "SAQR",
        "saqr-studio.exe" => "SAQR Studio",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let label = crate::identity::display_label(&lower);
    if label != lower.trim_end_matches(".exe") {
        return label;
    }
    let stem = match lower.strip_suffix(".exe") {
        Some(s) => &image[..s.len()],
        None => image,
    };
    // Unreal games all end in this suffix, and many are just named Client.
    let stem = match stem.len().checked_sub("-Win64-Shipping".len()) {
        Some(n) if lower[n..].starts_with("-win64-shipping") => &stem[..n],
        _ => stem,
    };
    if stem.eq_ignore_ascii_case("client") {
        return "Your game".into();
    }
    let clean: String = stem
        .chars()
        .filter(|c| !c.is_control() && *c != '|')
        .take(48)
        .collect();
    let mut chars = clean.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
#[test]
fn sizes_and_names_read_naturally() {
    assert_eq!(size(0), "0 MB");
    assert_eq!(size(1), "1 KB");
    assert_eq!(size(700 * MIB), "700 MB");
    assert_eq!(size(3 * GIB / 2), "1.5 GB");
    assert_eq!(app("node.exe"), "Node.js");
    assert_eq!(app("Code.exe"), "VS Code");
    assert_eq!(app("blender.exe"), "Blender");
    assert_eq!(app("OBS64.EXE"), "OBS64");
    assert_eq!(app("bad\t|name"), "Badname");
    assert_eq!(app(""), "");
    assert_eq!(app("Client-Win64-Shipping.exe"), "Your game");
    assert_eq!(app("Hogwarts-Win64-Shipping.exe"), "Hogwarts");
    assert_eq!(app("éé.exe"), "Éé");
}
