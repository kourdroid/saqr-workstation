//! Only configured game paths can activate automatic Gaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    #[default]
    Work,
    Focus,
    Gaming,
}
impl Profile {
    pub fn select(image: &str, mode: &str, game: bool) -> Self {
        match mode {
            "Work" => Self::Work,
            "Gaming" => Self::Gaming,
            _ if game => Self::Gaming,
            "Auto"
                if matches!(
                    category(image, false),
                    "Development" | "Build tools" | "Creative" | "Virtualization"
                ) =>
            {
                Self::Focus
            }
            _ => Self::Work,
        }
    }
    pub fn cpu(self) -> u8 {
        match self {
            Self::Work => 90,
            Self::Focus => 85,
            Self::Gaming => 80,
        }
    }
}
#[test]
fn automatic_and_manual_rules() {
    for image in ["Code.exe", "Blender.exe", "rustc.exe", "emulator.exe"] {
        assert_eq!(Profile::select(image, "Auto", false), Profile::Focus);
        assert_eq!(Profile::select(image, "Work", false), Profile::Work);
        assert_eq!(Profile::select(image, "Auto", true), Profile::Gaming);
    }
    assert_eq!(Profile::select("chrome.exe", "Auto", false), Profile::Work);
    assert_eq!(
        Profile::select("code.exe", "Games only", false),
        Profile::Work
    );
    assert_eq!(Profile::select("foo.exe", "Work", true), Profile::Work);
    assert_eq!(Profile::select("foo.exe", "Gaming", false), Profile::Gaming);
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
