//! App categories come from exact executable names, games from evidence about their path.
use crate::brain::Front;

/// What the focused app means to Auto under the selected mode.
pub fn front(image: &str, mode: &str, game: bool) -> Front {
    if mode == "Gaming" || game && mode != "Work" {
        return Front::Game;
    }
    match category(image, false) {
        "Development" => Front::Development,
        "Build tools" => Front::Build,
        "Creative" => Front::Creative,
        "Virtualization" => Front::Vm,
        "Browser" => Front::Browser,
        "Terminal" => Front::Terminal,
        "No focus" => Front::None,
        _ => Front::Other,
    }
}
#[test]
fn modes_override_what_is_in_front() {
    for (image, mode, game, want) in [
        ("Code.exe", "Auto", false, Front::Development),
        ("Blender.exe", "Auto", false, Front::Creative),
        ("rustc.exe", "Auto", false, Front::Build),
        ("emulator.exe", "Auto", false, Front::Vm),
        ("foo.exe", "Auto", true, Front::Game),
        ("foo.exe", "Work", true, Front::Other),
        ("foo.exe", "Games only", true, Front::Game),
        ("chrome.exe", "Gaming", false, Front::Game),
        ("", "Auto", false, Front::None),
    ] {
        assert_eq!(front(image, mode, game), want, "{image} {mode}");
    }
}
pub fn category(image: &str, game: bool) -> &'static str {
    if game {
        return "Gaming";
    }
    match image.to_ascii_lowercase().as_str() {
        "code.exe" | "devenv.exe" | "cursor.exe" | "rustrover64.exe" | "studio64.exe"
        | "idea64.exe" | "zed.exe" | "t3 code (beta).exe" | "t3 code.exe" | "codex.exe"
        | "webstorm64.exe" | "pycharm64.exe" => "Development",
        "cargo.exe" | "rustc.exe" | "cl.exe" | "clang.exe" | "clang++.exe" | "gcc.exe"
        | "ninja.exe" | "msbuild.exe" | "cmake.exe" | "gradle.exe" | "g++.exe" => "Build tools",
        "blender.exe"
        | "afterfx.exe"
        | "adobe premiere pro.exe"
        | "resolve.exe"
        | "ffmpeg.exe"
        | "photoshop.exe"
        | "aerender.exe" => "Creative",
        "qemu-system-x86_64.exe"
        | "emulator.exe"
        | "docker desktop.exe"
        | "vmware.exe"
        | "virtualboxvm.exe" => "Virtualization",
        "firefox.exe" | "chrome.exe" | "msedge.exe" | "brave.exe" | "opera.exe" => "Browser",
        "windowsterminal.exe"
        | "powershell.exe"
        | "pwsh.exe"
        | "cmd.exe"
        | "wezterm-gui.exe"
        | "conhost.exe" => "Terminal",
        "saqr-studio.exe" => "SAQR Studio",
        "" => "No focus",
        _ => "Desktop",
    }
}
#[test]
fn category_uses_game_identity_and_exact_names() {
    assert_eq!(category("Client-Win64-Shipping.exe", false), "Desktop");
    assert_eq!(category("Code.exe", true), "Gaming");
    assert_eq!(category("Blender.EXE", false), "Creative");
    assert_eq!(category("rustc.exe", false), "Build tools");
    assert_eq!(category("not-code.exe", false), "Desktop");
}
