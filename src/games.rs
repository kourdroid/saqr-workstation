//! Deterministic, evidence-based detection of running games.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::Read;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetShellWindow, GetWindowRect, IsIconic, IsWindowVisible,
};

const ENGINE_UNREAL: &str = "Unreal";
const ENGINE_UNITY: &str = "Unity";
const LIBRARY_STEAM: &str = "Steam";
const LIBRARY_EPIC: &str = "Epic";

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_EPIC_MANIFESTS: usize = 256;
const CACHE_CAPACITY: usize = 64;
const REDISCOVER_INTERVAL: Duration = Duration::from_secs(10 * 60);

const BLOCKED_STEMS: &[&str] = &[
    "3dsmax",
    "adobe premiere pro",
    "afterfx",
    "arc",
    "aseprite",
    "battle.net",
    "blender",
    "brave",
    "chrome",
    "code",
    "cursor",
    "devenv",
    "eadesktop",
    "epicgameslauncher",
    "epicwebhelper",
    "firefox",
    "galaxyclient",
    "godot",
    "houdini",
    "idea64",
    "launcher",
    "lossless scaling",
    "maya",
    "mpc-hc64",
    "mpv",
    "msedge",
    "msiafterburner",
    "obs64",
    "opera",
    "photoshop",
    "potplayermini64",
    "resolve",
    "rider64",
    "riotclientservices",
    "riotclientux",
    "rtss",
    "soundpad",
    "spotify",
    "steam",
    "steamtours",
    "steamwebhelper",
    "ubisoftconnect",
    "ue4editor",
    "unity",
    "unity hub",
    "unityhub",
    "unrealeditor",
    "upc",
    "vivaldi",
    "vlc",
    "vrdashboard",
    "vrmonitor",
    "vrserver",
    "wallpaper32",
    "wallpaper64",
    "wallpaper_engine",
    "wmplayer",
];

const BLOCKED_FRAGMENTS: &[&str] = &[
    "battleye",
    "crashhandler",
    "crashreport",
    "easyanticheat",
    "installer",
    "redist",
    "setup",
    "unins",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Library(&'static str),
    Engine(&'static str),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Libraries {
    pub roots: Vec<(String, &'static str)>,
}

impl Libraries {
    pub fn discover() -> Self {
        let mut roots = Vec::new();
        if let Some(steam) =
            registry_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        {
            let steamapps = Path::new(&steam).join("steamapps");
            add_root(
                &mut roots,
                &steamapps.join("common").to_string_lossy(),
                LIBRARY_STEAM,
            );
            if let Some(vdf) = read_limited(&steamapps.join("libraryfolders.vdf")) {
                for library in Self::parse_steam(&vdf) {
                    let common = Path::new(&library).join("steamapps").join("common");
                    add_root(&mut roots, &common.to_string_lossy(), LIBRARY_STEAM);
                }
            }
        }
        if let Some(program_data) = std::env::var_os("ProgramData") {
            let manifests = PathBuf::from(program_data)
                .join("Epic")
                .join("EpicGamesLauncher")
                .join("Data")
                .join("Manifests");
            for manifest in epic_manifests(&manifests) {
                if let Some(item) = read_limited(&manifest)
                    && let Some(location) = Self::parse_epic(&item)
                {
                    add_root(&mut roots, &location, LIBRARY_EPIC);
                }
            }
        }
        Self { roots }
    }

    pub fn parse_steam(vdf: &str) -> Vec<String> {
        let tokens = vdf_tokens(vdf);
        let mut paths = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            if let Token::Text(key) = &tokens[i]
                && let Some(Token::Text(value)) = tokens.get(i + 1)
            {
                if key.eq_ignore_ascii_case("path") && !value.is_empty() {
                    paths.push(value.clone());
                }
                i += 2;
                continue;
            }
            i += 1;
        }
        paths
    }

    pub fn parse_epic(item_json: &str) -> Option<String> {
        let bytes = item_json.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'"' {
                i += 1;
                continue;
            }
            let (key, after_key) = json_string(item_json, i)?;
            let mut cursor = skip_ws(bytes, after_key);
            if cursor >= bytes.len() || bytes[cursor] != b':' {
                i = after_key;
                continue;
            }
            cursor = skip_ws(bytes, cursor + 1);
            if cursor < bytes.len() && bytes[cursor] == b'"' {
                let (value, after_value) = json_string(item_json, cursor)?;
                if key.eq_ignore_ascii_case("InstallLocation") {
                    return (!value.is_empty()).then_some(value);
                }
                i = after_value;
            } else {
                i = cursor;
            }
        }
        None
    }
}

pub fn judge(
    path: &str,
    fullscreen: bool,
    libs: &Libraries,
    exists: &dyn Fn(&str) -> bool,
) -> Option<Why> {
    if path.ends_with(['\\', '/']) {
        return None;
    }
    let normalized = normalize(path)?;
    let lower = normalized.to_lowercase();
    if lower[2..].starts_with("\\windows\\") {
        return None;
    }
    let split = normalized.rfind('\\')?;
    let dir = &normalized[..split];
    let file = &normalized[split + 1..];
    let file_lower = file.to_lowercase();
    let stem_lower = file_lower
        .rsplit_once('.')
        .map_or(file_lower.as_str(), |(stem, _)| stem);
    if blocked_name(&file_lower, stem_lower) {
        return None;
    }
    if let Some(engine) = engine_evidence(&lower, &file_lower, dir, file, exists) {
        return Some(Why::Engine(engine));
    }
    if fullscreen {
        return library_hit(&lower, libs);
    }
    None
}

fn blocked_name(file_lower: &str, stem_lower: &str) -> bool {
    BLOCKED_STEMS.contains(&stem_lower)
        || BLOCKED_FRAGMENTS
            .iter()
            .any(|fragment| file_lower.contains(fragment))
        || stem_lower.ends_with("launcher")
        || (stem_lower.contains("substance") && stem_lower.contains("painter"))
}

fn engine_evidence(
    lower: &str,
    file_lower: &str,
    dir: &str,
    file: &str,
    exists: &dyn Fn(&str) -> bool,
) -> Option<&'static str> {
    let unreal_name =
        file_lower.ends_with("-win64-shipping.exe") || file_lower.ends_with("-wingdk-shipping.exe");
    let unreal_dir =
        lower.contains("\\binaries\\win64\\") || lower.contains("\\binaries\\wingdk\\");
    if unreal_name && unreal_dir {
        return Some(ENGINE_UNREAL);
    }
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if exists(&format!("{dir}\\UnityPlayer.dll")) {
        let data_dir = format!("{dir}\\{stem}_Data");
        if exists(&format!("{data_dir}\\globalgamemanagers"))
            || exists(&format!("{data_dir}\\data.unity3d"))
        {
            return Some(ENGINE_UNITY);
        }
    }
    None
}

fn library_hit(lower_path: &str, libs: &Libraries) -> Option<Why> {
    for (root, label) in &libs.roots {
        let Some(root) = clean_root(root) else {
            continue;
        };
        if let Some(rest) = lower_path.strip_prefix(&root)
            && rest.starts_with('\\')
        {
            return Some(Why::Library(label));
        }
    }
    None
}

fn with_backslashes(path: &str) -> String {
    if path.contains('/') {
        path.replace('/', "\\")
    } else {
        path.to_string()
    }
}

fn normalize(path: &str) -> Option<String> {
    let slashed = with_backslashes(path);
    let bytes = slashed.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return None;
    }
    let mut out = String::with_capacity(slashed.len());
    out.push(bytes[0] as char);
    out.push(':');
    out.push('\\');
    let mut pending_sep = false;
    for ch in slashed[3..].chars() {
        if ch == '\\' {
            pending_sep = true;
            continue;
        }
        if pending_sep {
            if out.len() > 3 {
                out.push('\\');
            }
            pending_sep = false;
        }
        out.push(ch);
    }
    if out.len() <= 3 || out.split('\\').any(|part| part == "..") {
        return None;
    }
    Some(out)
}

fn is_windows_root(lower: &str) -> bool {
    if lower.as_bytes().get(2) != Some(&b'\\') {
        return false;
    }
    let rest = &lower[2..];
    rest == "\\windows" || rest.starts_with("\\windows\\")
}

fn clean_root(raw: &str) -> Option<String> {
    let lower = normalize(raw)?.to_lowercase();
    if is_windows_root(&lower) {
        return None;
    }
    Some(lower)
}

fn add_root(roots: &mut Vec<(String, &'static str)>, raw: &str, label: &'static str) {
    let Some(root) = clean_root(raw) else {
        return;
    };
    if !roots.iter().any(|(existing, _)| existing == &root) {
        roots.push((root, label));
    }
}

fn read_limited(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn epic_manifests(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("item"))
        })
        .collect();
    manifests.sort();
    manifests.truncate(MAX_EPIC_MANIFESTS);
    manifests
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn registry_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<String> {
    let subkey = wide(subkey);
    let value = wide(value);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut size: u32 = 0;
    // SAFETY: both names are NUL-terminated; a null data pointer requests the required size.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` is writable for `size` bytes as declared.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let slice = &buffer[..units];
    let end = slice
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]);
    (!text.is_empty()).then_some(text)
}

fn file_exists(path: &str) -> bool {
    let path = wide(path);
    // SAFETY: `path` is NUL-terminated and valid for the duration of the call.
    let attributes = unsafe { GetFileAttributesW(path.as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY) == 0
}

enum Token {
    Text(String),
    Open,
    Close,
}

fn vdf_tokens(vdf: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = vdf.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                let mut text = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some('\\') => text.push('\\'),
                            Some('"') => text.push('"'),
                            Some(other) => {
                                text.push('\\');
                                text.push(other);
                            }
                            None => text.push('\\'),
                        },
                        _ => text.push(c),
                    }
                }
                if closed {
                    tokens.push(Token::Text(text));
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            _ => {}
        }
    }
    tokens
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn json_string(s: &str, start: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i + 1)),
            b'\\' => {
                i += 1;
                let escaped = *bytes.get(i)?;
                match escaped {
                    b'"' => {
                        out.push('"');
                        i += 1;
                    }
                    b'\\' => {
                        out.push('\\');
                        i += 1;
                    }
                    b'/' => {
                        out.push('/');
                        i += 1;
                    }
                    b'b' => {
                        out.push('\u{8}');
                        i += 1;
                    }
                    b'f' => {
                        out.push('\u{c}');
                        i += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        i += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        i += 1;
                    }
                    b't' => {
                        out.push('\t');
                        i += 1;
                    }
                    b'u' => {
                        let (ch, next) = unicode_escape(s, i + 1)?;
                        out.push(ch);
                        i = next;
                    }
                    _ => {
                        let ch = s[i..].chars().next()?;
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            _ => {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

fn hex4(bytes: &[u8], start: usize) -> Option<u16> {
    let digits = bytes.get(start..start + 4)?;
    let mut value = 0u16;
    for &digit in digits {
        let nibble = (digit as char).to_digit(16)?;
        value = (value << 4) | nibble as u16;
    }
    Some(value)
}

fn unicode_escape(s: &str, start: usize) -> Option<(char, usize)> {
    let bytes = s.as_bytes();
    let unit = hex4(bytes, start)?;
    let after = start + 4;
    match unit {
        0xD800..=0xDBFF => {
            if bytes.get(after) == Some(&b'\\')
                && bytes.get(after + 1) == Some(&b'u')
                && let Some(low) = hex4(bytes, after + 2)
                && (0xDC00..=0xDFFF).contains(&low)
            {
                let code = 0x10000 + (((unit - 0xD800) as u32) << 10) + (low - 0xDC00) as u32;
                let ch = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                return Some((ch, after + 6));
            }
            Some((char::REPLACEMENT_CHARACTER, after))
        }
        0xDC00..=0xDFFF => Some((char::REPLACEMENT_CHARACTER, after)),
        _ => Some((
            char::from_u32(unit as u32).unwrap_or(char::REPLACEMENT_CHARACTER),
            after,
        )),
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: `buffer` is valid for writes of `buffer.len()` UTF-16 units.
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    let len = (len as usize).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn is_shell_window(hwnd: HWND) -> bool {
    // SAFETY: both functions take no arguments and return window handles.
    let (shell, desktop) = unsafe { (GetShellWindow(), GetDesktopWindow()) };
    if hwnd == shell || hwnd == desktop {
        return true;
    }
    let name = class_name(hwnd);
    name.eq_ignore_ascii_case("Progman") || name.eq_ignore_ascii_case("WorkerW")
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is valid for writes.
    (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then_some(rect)
}

fn monitor_rect(hwnd: HWND) -> Option<RECT> {
    // SAFETY: `MonitorFromWindow` accepts any window handle and never returns a dangling handle.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` is initialized and `info` is valid for writes.
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcMonitor)
}

/// Reports whether `hwnd` is a visible, non-minimised window covering its whole monitor.
pub fn covers_monitor(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd = hwnd as HWND;
    if is_shell_window(hwnd) {
        return false;
    }
    // SAFETY: plain queries on a window handle; invalid handles report invisible.
    let (visible, minimized) = unsafe { (IsWindowVisible(hwnd), IsIconic(hwnd)) };
    if visible == 0 || minimized != 0 {
        return false;
    }
    let (Some(rect), Some(monitor)) = (window_rect(hwnd), monitor_rect(hwnd)) else {
        return false;
    };
    rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom
}

struct CacheEntry {
    key: String,
    fullscreen: bool,
    verdict: Option<Why>,
}

#[derive(Default)]
pub struct Detector {
    libraries: Option<Libraries>,
    discovered_at: Option<Instant>,
    cache: VecDeque<CacheEntry>,
    games: HashMap<String, Why>,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check(&mut self, path: &str, hwnd: isize) -> Option<Why> {
        let fullscreen = covers_monitor(hwnd);
        self.check_with(
            path,
            fullscreen,
            Instant::now(),
            Libraries::discover,
            &file_exists,
        )
    }

    fn check_with(
        &mut self,
        path: &str,
        fullscreen: bool,
        now: Instant,
        discover: impl FnOnce() -> Libraries,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<Why> {
        let key = cache_key(path);
        if let Some(verdict) = self.cached(&key, fullscreen) {
            return verdict;
        }
        if let Some(&why) = self.games.get(key.as_str()) {
            self.remember(key, fullscreen, Some(why));
            return Some(why);
        }
        if self.libs_stale(now) {
            self.libraries = Some(discover());
            self.discovered_at = Some(now);
        }
        let libraries = self
            .libraries
            .as_ref()
            .expect("libraries are discovered before judging");
        let verdict = judge(path, fullscreen, libraries, exists);
        if let Some(why) = verdict {
            self.games.insert(key.clone(), why);
        }
        self.remember(key, fullscreen, verdict);
        verdict
    }

    /// Games found this session, lowercased.
    pub fn found(&self) -> impl Iterator<Item = &str> {
        self.games.keys().map(String::as_str)
    }
    /// Whether `path` is a game, or would count as one when shown full screen.
    pub fn could_be_game(&self, path: &str) -> bool {
        let empty = Libraries::default();
        self.games.contains_key(cache_key(path).as_str())
            || judge(
                path,
                true,
                self.libraries.as_ref().unwrap_or(&empty),
                &file_exists,
            )
            .is_some()
    }

    fn libs_stale(&self, now: Instant) -> bool {
        match self.discovered_at {
            Some(at) => now.saturating_duration_since(at) >= REDISCOVER_INTERVAL,
            None => true,
        }
    }

    fn cached(&self, key: &str, fullscreen: bool) -> Option<Option<Why>> {
        self.cache
            .iter()
            .rev()
            .find(|entry| entry.fullscreen == fullscreen && entry.key == key)
            .map(|entry| entry.verdict)
    }

    fn remember(&mut self, key: String, fullscreen: bool, verdict: Option<Why>) {
        if self.cache.len() >= CACHE_CAPACITY {
            self.cache.pop_front();
        }
        self.cache.push_back(CacheEntry {
            key,
            fullscreen,
            verdict,
        });
    }
}

fn cache_key(path: &str) -> String {
    with_backslashes(path).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    const BLOCKED_EXACT_NAMES: &[&str] = &[
        "chrome",
        "msedge",
        "firefox",
        "brave",
        "opera",
        "vivaldi",
        "arc",
        "steam",
        "steamwebhelper",
        "epicgameslauncher",
        "epicwebhelper",
        "launcher",
        "battle.net",
        "riotclientservices",
        "riotclientux",
        "galaxyclient",
        "eadesktop",
        "upc",
        "ubisoftconnect",
        "code",
        "cursor",
        "devenv",
        "rider64",
        "idea64",
        "unity",
        "unityhub",
        "unity hub",
        "unrealeditor",
        "ue4editor",
        "godot",
        "blender",
        "houdini",
        "maya",
        "3dsmax",
        "substance painter",
        "substance painter 2024",
        "substance_painter",
        "substancepainter",
        "adobe substance 3d painter",
        "photoshop",
        "afterfx",
        "adobe premiere pro",
        "resolve",
        "obs64",
        "aseprite",
        "vlc",
        "mpv",
        "mpc-hc64",
        "wmplayer",
        "potplayermini64",
        "spotify",
        "wallpaper32",
        "wallpaper64",
        "wallpaper_engine",
        "steamtours",
        "vrmonitor",
        "vrserver",
        "vrdashboard",
        "soundpad",
        "lossless scaling",
        "rtss",
        "msiafterburner",
    ];

    fn make_libs(entries: &[(&str, &'static str)]) -> Libraries {
        Libraries {
            roots: entries
                .iter()
                .map(|(root, label)| (root.to_string(), *label))
                .collect(),
        }
    }

    fn no_files(_: &str) -> bool {
        false
    }

    fn files(names: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |path| {
            let lower = path.replace('/', "\\").to_lowercase();
            names.iter().any(|name| lower == *name)
        }
    }

    #[test]
    fn rejects_invalid_path_shapes() {
        let libs = make_libs(&[("c:\\games", "Steam"), ("c:\\", "Epic")]);
        let bad = [
            "",
            "game.exe",
            "games\\game.exe",
            "c:game.exe",
            "c:",
            "c:\\",
            "\\\\server\\share\\game.exe",
            "//server/share/game.exe",
            "\\\\?\\C:\\Games\\game.exe",
            "\\\\.\\PhysicalDrive0",
            "\\Device\\HarddiskVolume1\\game.exe",
            "/games/game.exe",
            "1:\\games\\game.exe",
            "C:\\Games\\game.exe\\",
            "C:\\Games\\game.exe/",
            "C:\\Games\\",
            "C:\\Games/",
        ];
        for path in bad {
            assert_eq!(judge(path, true, &libs, &no_files), None, "path = {path:?}");
        }
    }

    #[test]
    fn accepts_drive_absolute_paths_with_either_separator() {
        let libs = make_libs(&[("c:\\games", "Steam")]);
        assert_eq!(
            judge("C:\\Games\\game.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            judge("C:/Games/game.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            judge("c:\\\\Games\\\\game.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
        assert_eq!(judge("C:/Games/game.exe", false, &libs, &no_files), None);
    }

    #[test]
    fn rejects_parent_components() {
        let libs = make_libs(&[("c:\\games", "Steam")]);
        assert_eq!(
            judge("C:\\games\\..\\Windows\\game.exe", true, &libs, &no_files),
            None
        );
        assert_eq!(
            judge("C:\\games\\sub\\..\\game.exe", true, &libs, &no_files),
            None
        );
        assert_eq!(
            judge("C:\\games\\game..v2.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
    }

    #[test]
    fn rejects_windows_directory_at_drive_root() {
        let libs = make_libs(&[("c:\\windows", "Steam"), ("c:\\windows\\games", "Epic")]);
        let unreal = "C:\\Windows\\Games\\Client\\Binaries\\Win64\\Client-Win64-Shipping.exe";
        assert_eq!(judge(unreal, true, &libs, &no_files), None);
        assert_eq!(
            judge(
                "c:/windows/system32/Client/Binaries/Win64/Client-Win64-Shipping.exe",
                true,
                &libs,
                &no_files
            ),
            None
        );
        assert_eq!(judge("C:\\WINDOWS\\game.exe", true, &libs, &no_files), None);
        assert_eq!(
            judge(
                "d:\\windows\\game.exe",
                true,
                &make_libs(&[("d:\\windows", "Steam")]),
                &no_files
            ),
            None
        );
    }

    #[test]
    fn allows_windows_named_folders_outside_the_drive_root() {
        let libs = make_libs(&[("d:\\games\\windows", "Steam")]);
        assert_eq!(
            judge(
                "D:\\Games\\Windows\\Client\\Binaries\\Win64\\Client-Win64-Shipping.exe",
                false,
                &libs,
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "C:\\Windows.old\\Games\\Client\\Binaries\\Win64\\Client-Win64-Shipping.exe",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge("D:\\Games\\Windows\\game.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
    }

    #[test]
    fn rejects_blocked_program_names_even_with_library_and_fullscreen() {
        let libs = make_libs(&[("d:\\steamlibrary\\steamapps\\common", "Steam")]);
        for name in BLOCKED_EXACT_NAMES {
            let path = format!("D:\\SteamLibrary\\steamapps\\common\\SomeGame\\{name}.exe");
            assert_eq!(judge(&path, true, &libs, &no_files), None, "name = {name}");
            let upper = format!(
                "D:\\SteamLibrary\\steamapps\\common\\SomeGame\\{}.EXE",
                name.to_uppercase()
            );
            assert_eq!(judge(&upper, true, &libs, &no_files), None, "name = {name}");
        }
    }

    #[test]
    fn rejects_blocked_substrings_and_launcher_suffix() {
        let libs = make_libs(&[("d:\\games", "Steam")]);
        let blocked = [
            "GameCrashReport.exe",
            "UnityCrashHandler64.exe",
            "GameInstaller.exe",
            "Installer.exe",
            "setup.exe",
            "GameSetup.exe",
            "unins000.exe",
            "GameUninstall.exe",
            "vcredist_x64.exe",
            "EasyAntiCheat_Setup.exe",
            "BattlEye.exe",
            "battleye_launcher.exe",
            "SomeLauncher.exe",
            "GameLAUNCHER.EXE",
            "x-launcher.exe",
        ];
        for name in blocked {
            assert_eq!(
                judge(&format!("D:\\Games\\{name}"), true, &libs, &no_files),
                None,
                "name = {name}"
            );
        }
    }

    #[test]
    fn allows_names_that_only_resemble_blocked_ones() {
        let libs = make_libs(&[("d:\\games", "Steam")]);
        let allowed = [
            "game.exe",
            "launcherx.exe",
            "game_launcher_x.exe",
            "blackchrome.exe",
            "mygame.exe",
        ];
        for name in allowed {
            assert_eq!(
                judge(&format!("D:\\Games\\{name}"), true, &libs, &no_files),
                Some(Why::Library("Steam")),
                "name = {name}"
            );
        }
        assert_eq!(
            judge("D:\\Games\\Chrome\\game.exe", true, &libs, &no_files),
            Some(Why::Library("Steam"))
        );
    }

    #[test]
    fn blocked_names_win_over_engine_evidence() {
        let libs = make_libs(&[("d:\\games", "Steam"), ("d:\\games\\unitygame", "Epic")]);
        let unreal = "D:\\Games\\Client\\Binaries\\Win64\\Setup-Win64-Shipping.exe";
        assert_eq!(judge(unreal, true, &libs, &no_files), None);
        let unity = "D:\\Games\\unitygame\\Blender.exe";
        let exists = files(&[
            "d:\\games\\unitygame\\unityplayer.dll",
            "d:\\games\\unitygame\\blender_data\\globalgamemanagers",
        ]);
        assert_eq!(judge(unity, false, &libs, &exists), None);
    }

    #[test]
    fn detects_unreal_shipping_binaries() {
        let passing = "D:\\Games\\Wuthering Waves\\Wuthering Waves Game\\Client\\Binaries\\Win64\\Client-Win64-Shipping.exe";
        assert_eq!(
            judge(passing, false, &Libraries::default(), &no_files),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "d:/games/foo/Binaries/Win64/Foo-Win64-Shipping.EXE",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "E:\\Games\\Bar\\Binaries\\WinGDK\\Bar-WinGDK-Shipping.exe",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "E:/Games/Bar/Binaries/WinGDK/Bar-WinGDK-Shipping.exe",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Binaries\\WinGDK\\Foo-Win64-Shipping.exe",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Binaries\\Win64\\Foo-WinGDK-Shipping.exe",
                false,
                &Libraries::default(),
                &no_files
            ),
            Some(Why::Engine("Unreal"))
        );
    }

    #[test]
    fn rejects_incomplete_unreal_evidence() {
        let none = |path: &str| judge(path, false, &Libraries::default(), &no_files);
        assert_eq!(none("D:\\Games\\Foo\\Binaries\\Win64\\Foo.exe"), None);
        assert_eq!(none("D:\\Games\\Foo\\Client\\Foo-Win64-Shipping.exe"), None);
        assert_eq!(
            none("D:\\Games\\Foo\\mybinaries\\Win64\\Foo-Win64-Shipping.exe"),
            None
        );
        assert_eq!(
            none("D:\\Games\\Foo\\Binaries\\Win64x\\Foo-Win64-Shipping.exe"),
            None
        );
        assert_eq!(
            none("D:\\Games\\Foo\\Binaries\\Win64\\Foo-Win64-Debug.exe"),
            None
        );
        assert_eq!(
            none("D:\\Games\\Foo\\Binaries\\Win64\\Foo-Win64-Shipping.exe.bak"),
            None
        );
        assert_eq!(
            none("D:\\Games\\Foo\\Binaries\\Win64\\Foo-Win64-Shipping"),
            None
        );
    }

    #[test]
    fn unreal_evidence_skips_file_probes() {
        let calls = Cell::new(0);
        let probe = |_: &str| {
            calls.set(calls.get() + 1);
            true
        };
        let path = "D:\\Games\\Foo\\Binaries\\Win64\\Foo-Win64-Shipping.exe";
        assert_eq!(
            judge(path, false, &Libraries::default(), &probe),
            Some(Why::Engine("Unreal"))
        );
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn detects_unity_via_player_dll_and_data() {
        let exists = files(&[
            "d:\\games\\mygame\\unityplayer.dll",
            "d:\\games\\mygame\\mygame_data\\globalgamemanagers",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\MyGame\\MyGame.exe",
                false,
                &Libraries::default(),
                &exists
            ),
            Some(Why::Engine("Unity"))
        );
        let streamed = files(&[
            "d:\\games\\mygame\\unityplayer.dll",
            "d:\\games\\mygame\\mygame_data\\data.unity3d",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\MyGame\\MyGame.exe",
                false,
                &Libraries::default(),
                &streamed
            ),
            Some(Why::Engine("Unity"))
        );
        assert_eq!(
            judge(
                "d:/games/MyGame/MyGame.exe",
                false,
                &Libraries::default(),
                &streamed
            ),
            Some(Why::Engine("Unity"))
        );
    }

    #[test]
    fn unity_probes_the_expected_paths() {
        let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let probe = |path: &str| {
            seen.borrow_mut().push(path.to_string());
            false
        };
        assert_eq!(
            judge(
                "D:/Games/Café/Café.exe",
                false,
                &Libraries::default(),
                &probe
            ),
            None
        );
        assert_eq!(
            *seen.borrow(),
            vec!["D:\\Games\\Café\\UnityPlayer.dll".to_string()]
        );
    }

    #[test]
    fn unity_requires_consistent_stem_and_player_dll() {
        let stem_mismatch = files(&[
            "d:\\games\\foo\\unityplayer.dll",
            "d:\\games\\foo\\bar_data\\globalgamemanagers",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Foo.exe",
                false,
                &Libraries::default(),
                &stem_mismatch
            ),
            None
        );
        let no_player = files(&[
            "d:\\games\\foo\\foo_data\\globalgamemanagers",
            "d:\\games\\foo\\foo_data\\data.unity3d",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Foo.exe",
                false,
                &Libraries::default(),
                &no_player
            ),
            None
        );
        let no_data = files(&["d:\\games\\foo\\unityplayer.dll"]);
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Foo.exe",
                false,
                &Libraries::default(),
                &no_data
            ),
            None
        );
        let libs = make_libs(&[("d:\\games", "Steam")]);
        assert_eq!(
            judge("D:\\Games\\Foo\\Foo.exe", true, &libs, &no_data),
            Some(Why::Library("Steam"))
        );
    }

    #[test]
    fn unity_stops_probing_after_missing_player_dll() {
        let calls = Cell::new(0);
        let probe = |_: &str| {
            calls.set(calls.get() + 1);
            false
        };
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\Foo.exe",
                false,
                &Libraries::default(),
                &probe
            ),
            None
        );
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn unity_handles_dotted_and_unicode_stems() {
        let dotted = files(&[
            "d:\\games\\foo\\unityplayer.dll",
            "d:\\games\\foo\\my.game_data\\data.unity3d",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\Foo\\My.Game.exe",
                false,
                &Libraries::default(),
                &dotted
            ),
            Some(Why::Engine("Unity"))
        );
        let unicode = files(&[
            "d:\\games\\café\\unityplayer.dll",
            "d:\\games\\café\\café_data\\globalgamemanagers",
        ]);
        assert_eq!(
            judge(
                "D:\\Games\\Café\\Café.exe",
                false,
                &Libraries::default(),
                &unicode
            ),
            Some(Why::Engine("Unity"))
        );
    }

    #[test]
    fn engine_evidence_wins_over_library() {
        let libs = make_libs(&[("d:\\games", "Steam")]);
        let unreal = "D:\\Games\\Foo\\Client\\Binaries\\Win64\\Foo-Win64-Shipping.exe";
        assert_eq!(
            judge(unreal, true, &libs, &no_files),
            Some(Why::Engine("Unreal"))
        );
        let unity = "D:\\Games\\Foo\\Foo.exe";
        let exists = files(&[
            "d:\\games\\foo\\unityplayer.dll",
            "d:\\games\\foo\\foo_data\\data.unity3d",
        ]);
        assert_eq!(
            judge(unity, true, &libs, &exists),
            Some(Why::Engine("Unity"))
        );
    }

    #[test]
    fn library_evidence_requires_fullscreen_and_component_boundary() {
        let steam = make_libs(&[("d:\\steamapps\\common", "Steam")]);
        assert_eq!(
            judge(
                "D:\\SteamApps\\common\\Game\\game.exe",
                true,
                &steam,
                &no_files
            ),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            judge("D:\\SteamApps\\common\\game.exe", true, &steam, &no_files),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            judge(
                "D:\\SteamApps\\common\\Game\\game.exe",
                false,
                &steam,
                &no_files
            ),
            None
        );
        assert_eq!(
            judge("D:\\SteamApps\\common2\\x.exe", true, &steam, &no_files),
            None
        );
        assert_eq!(
            judge("D:\\SteamApps\\common", true, &steam, &no_files),
            None
        );
        assert_eq!(
            judge("D:\\SteamApps\\commonx\\game.exe", true, &steam, &no_files),
            None
        );
        assert_eq!(
            judge("C:\\SteamApps\\common\\game.exe", true, &steam, &no_files),
            None
        );
    }

    #[test]
    fn library_roots_are_normalized() {
        let roots = [
            "D:\\SteamLibrary\\steamapps\\common",
            "D:/SteamLibrary/steamapps/common/",
            "d:\\steamlibrary\\steamapps\\common\\\\",
            "D:\\STEAMLIBRARY\\STEAMAPPS\\COMMON",
        ];
        for root in roots {
            let libs = make_libs(&[(root, "Steam")]);
            assert_eq!(
                judge(
                    "d:\\steamlibrary\\steamapps\\common\\Game\\bin\\game.exe",
                    true,
                    &libs,
                    &no_files
                ),
                Some(Why::Library("Steam")),
                "root = {root}"
            );
        }
    }

    #[test]
    fn epic_roots_are_single_game_folders() {
        let epic = make_libs(&[("C:\\Program Files\\Epic Games\\MyGame", "Epic")]);
        assert_eq!(
            judge(
                "c:\\program files\\epic games\\mygame\\MyGame.exe",
                true,
                &epic,
                &no_files
            ),
            Some(Why::Library("Epic"))
        );
        assert_eq!(
            judge(
                "C:\\Program Files\\Epic Games\\MyGame2\\MyGame.exe",
                true,
                &epic,
                &no_files
            ),
            None
        );
        assert_eq!(
            judge(
                "C:\\Program Files\\Epic Games\\Other\\Other.exe",
                true,
                &epic,
                &no_files
            ),
            None
        );
        assert_eq!(
            judge(
                "C:\\Program Files\\Epic Games\\MyGame\\MyGame.exe",
                false,
                &epic,
                &no_files
            ),
            None
        );
    }

    #[test]
    fn invalid_library_roots_are_ignored() {
        let bad_roots = [
            "",
            "c:\\",
            "D:",
            "D:\\",
            "relative\\root",
            "\\\\server\\share\\games",
            "1:\\games",
            "d:\\games\\..\\games",
            "c:\\windows",
            "c:\\windows\\system32",
        ];
        for root in bad_roots {
            let libs = make_libs(&[(root, "Steam")]);
            for path in ["D:\\Games\\game.exe", "C:\\Windows\\game.exe"] {
                assert_eq!(
                    judge(path, true, &libs, &no_files),
                    None,
                    "root = {root:?}, path = {path:?}"
                );
            }
        }
    }

    #[test]
    fn first_matching_library_wins() {
        let libs = make_libs(&[
            ("d:\\steamapps\\common", "Steam"),
            ("d:\\steamapps\\common\\EpicThing", "Epic"),
        ]);
        assert_eq!(
            judge(
                "D:\\SteamApps\\common\\EpicThing\\game.exe",
                true,
                &libs,
                &no_files
            ),
            Some(Why::Library("Steam"))
        );
        let libs = make_libs(&[("d:\\games\\a", "Epic"), ("d:\\games\\a\\b", "Steam")]);
        assert_eq!(
            judge("D:\\Games\\a\\b\\game.exe", true, &libs, &no_files),
            Some(Why::Library("Epic"))
        );
    }

    #[test]
    fn clean_root_normalizes_and_validates() {
        assert_eq!(
            clean_root("D:/SteamLibrary/steamapps/common/"),
            Some("d:\\steamlibrary\\steamapps\\common".to_string())
        );
        assert_eq!(
            clean_root("D:\\\\SteamLibrary\\\\steamapps\\\\common"),
            Some("d:\\steamlibrary\\steamapps\\common".to_string())
        );
        assert_eq!(
            clean_root("E:\\游戏\\Steam"),
            Some("e:\\游戏\\steam".to_string())
        );
        let bad = [
            "",
            "c:\\",
            "C:",
            "C:/",
            "relative\\dir",
            "\\\\server\\share\\games",
            "\\\\.\\C:\\games",
            "c:\\windows",
            "c:\\windows\\system32",
            "d:\\games\\..\\other",
            "d:\\games\\..",
            "1:\\games",
        ];
        for root in bad {
            assert_eq!(clean_root(root), None, "root = {root}");
        }
    }

    #[test]
    fn parses_steam_library_folders() {
        let vdf = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"contentid"		"123456789"
		"totalsize"		"0"
		"apps"
		{
			"228980"		"100"
			"1234560"		"200"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"label"		"games"
		"apps"
		{
			"440"		"300"
		}
	}
	"2"
	{
		"path"		"E:\\Steam Library\\Unicode 游戏"
		"label"		""
	}
}
"#;
        assert_eq!(
            Libraries::parse_steam(vdf),
            vec![
                "C:\\Program Files (x86)\\Steam".to_string(),
                "D:\\SteamLibrary".to_string(),
                "E:\\Steam Library\\Unicode 游戏".to_string(),
            ]
        );
    }

    #[test]
    fn parses_steam_paths_with_single_and_escaped_backslashes() {
        let vdf = "\"path\" \"D:\\SteamLibrary\"\n\"path\" \"E:\\\\Escaped\\\\Quote\\\"Here\" \"path\" \"F:/Forward/Slash\"";
        assert_eq!(
            Libraries::parse_steam(vdf),
            vec![
                "D:\\SteamLibrary".to_string(),
                "E:\\Escaped\\Quote\"Here".to_string(),
                "F:/Forward/Slash".to_string(),
            ]
        );
    }

    #[test]
    fn steam_parser_tolerates_malformed_input() {
        assert_eq!(Libraries::parse_steam(""), Vec::<String>::new());
        assert_eq!(Libraries::parse_steam("\"path\""), Vec::<String>::new());
        assert_eq!(Libraries::parse_steam("\"path\" \""), Vec::<String>::new());
        assert_eq!(
            Libraries::parse_steam("\"path\" \"D:\\Steam\\"),
            Vec::<String>::new()
        );
        assert_eq!(
            Libraries::parse_steam("\"path\" { \"x\" \"y\" }"),
            Vec::<String>::new()
        );
        assert_eq!(
            Libraries::parse_steam("\"path\" \"\""),
            Vec::<String>::new()
        );
        assert_eq!(
            Libraries::parse_steam("\"contentpath\" \"D:\\NotALibrary\""),
            Vec::<String>::new()
        );
        assert_eq!(
            Libraries::parse_steam("\"Path\" \"D:\\SteamLibrary\""),
            vec!["D:\\SteamLibrary".to_string()]
        );
        assert_eq!(
            Libraries::parse_steam(
                "\"libraryfolders\"\n{\n // \"path\" \"D:\\\\Old\"\n \"0\" { \"path\" \"E:\\\\New\" }\n}"
            ),
            vec!["E:\\New".to_string()]
        );
        assert_eq!(
            Libraries::parse_steam("\"path\" \"D:\\\\游戏\\\"库\""),
            vec!["D:\\游戏\"库".to_string()]
        );
        for broken in [
            "\"path\" \"",
            "\"path\" \"D:\\Steam\\",
            "\"libraryfolders\" {",
            "}}}}",
            "\"a\" \"path\"",
            "\"\" \"\" \"\"",
            "\"path\" \"\\\\\"",
        ] {
            let _ = Libraries::parse_steam(broken);
        }
    }

    #[test]
    fn parses_epic_install_location() {
        let item = r#"{
  "FormatVersion": "0.1",
  "AppName": "CaféGame",
  "InstallLocation": "D:\\EpicGames\\Café",
  "LaunchExecutable": "Game.exe"
}"#;
        assert_eq!(
            Libraries::parse_epic(item),
            Some("D:\\EpicGames\\Café".to_string())
        );
    }

    #[test]
    fn parses_epic_json_escapes() {
        let item =
            r#"{"InstallLocation": "D:\/Games\/Foo\/\u00e9t\u00e9 \"quoted\" \\slash \b\f\n\r\t"}"#;
        assert_eq!(
            Libraries::parse_epic(item),
            Some("D:/Games/Foo/été \"quoted\" \\slash \u{8}\u{c}\n\r\t".to_string())
        );
        let emoji = r#"{"InstallLocation": "D:\\Games\\\ud83d\ude00"}"#;
        assert_eq!(
            Libraries::parse_epic(emoji),
            Some("D:\\Games\\😀".to_string())
        );
        let lone = r#"{"InstallLocation": "D:\\Games\\\ud83dX"}"#;
        assert_eq!(
            Libraries::parse_epic(lone),
            Some("D:\\Games\\\u{fffd}X".to_string())
        );
        let low_first = r#"{"InstallLocation": "A\udc00B"}"#;
        assert_eq!(
            Libraries::parse_epic(low_first),
            Some("A\u{fffd}B".to_string())
        );
    }

    #[test]
    fn epic_parser_handles_layout_and_nesting() {
        let pretty =
            "{\n\t\"Manifest\": {\n\t\t\"installlocation\" : \t \"C:\\\\Games\\\\X\"\n\t}\n}";
        assert_eq!(
            Libraries::parse_epic(pretty),
            Some("C:\\Games\\X".to_string())
        );
        let value_trap = r#"{"Note": "InstallLocation", "Other": "C:\\Games\\Wrong"}"#;
        assert_eq!(Libraries::parse_epic(value_trap), None);
        let non_string =
            r#"{"InstallLocation": null, "Other": "x", "InstallLocation": "C:\\Games\\Right"}"#;
        assert_eq!(
            Libraries::parse_epic(non_string),
            Some("C:\\Games\\Right".to_string())
        );
        let trailing = r#"{"InstallLocation": "C:\\Games\\X"} trailing garbage {"#;
        assert_eq!(
            Libraries::parse_epic(trailing),
            Some("C:\\Games\\X".to_string())
        );
    }

    #[test]
    fn epic_parser_rejects_missing_or_malformed_values() {
        let malformed = [
            "",
            "{",
            "\"InstallLocation\"",
            "{\"InstallLocation\": }",
            "{\"InstallLocation\": \"unterminated",
            "{\"InstallLocation\": \"D:\\\\Games\\\"}",
            "{\"InstallLocation\": \"D:\\\\Games\\\\\\u12\"}",
            "{\"InstallLocation\": \"D:\\\\Games\\\\\\uZZZZ\"}",
            "{\"InstallLocation\": \"D:\\\\Games\\",
            "{\"InstallLocation\": \"D:\\\\Games\\\\\\u12",
            "{\"Broken\": \"unterminated",
            "{\"InstallLocation\": \"\"}",
            "{\"Other\": \"C:\\\\Games\\\\X\"}",
            "{\"Other\": \"InstallLocation\"}",
            "[1, 2, 3]",
            "null",
        ];
        for item in malformed {
            assert_eq!(Libraries::parse_epic(item), None, "item = {item:?}");
        }
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn below(&mut self, n: u64) -> usize {
            (self.next() % n) as usize
        }
    }

    fn push_random(rng: &mut Rng, out: &mut String, alphabet: &[char], max_len: usize) {
        let len = rng.below(max_len as u64 + 1);
        for _ in 0..len {
            out.push(alphabet[rng.below(alphabet.len() as u64)]);
        }
    }

    #[test]
    fn parser_fuzz_never_panics() {
        let alphabet: Vec<char> = "\"\\{}/pathPATH D:u01f,[]xneslociIv\n\t游戏é"
            .chars()
            .collect();
        let mut rng = Rng(0x5eed_1234_abcd_9876);
        for _ in 0..3000 {
            let mut input = String::new();
            push_random(&mut rng, &mut input, &alphabet, 64);
            let steam = Libraries::parse_steam(&input);
            assert!(steam.len() <= input.len());
            assert!(steam.iter().all(|entry| !entry.is_empty()));
            if let Some(location) = Libraries::parse_epic(&input) {
                assert!(!location.is_empty());
            }
        }
    }

    fn vdf_escape(text: &str) -> String {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }

    fn json_escape(text: &str) -> String {
        let mut out = String::from("\"");
        for ch in text.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c if (c as u32) > 0x7f => {
                    let mut units = [0u16; 2];
                    for unit in c.encode_utf16(&mut units).iter() {
                        out.push_str(&format!("\\u{:04x}", unit));
                    }
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    #[test]
    fn steam_parser_roundtrips_generated_vdf() {
        let alphabet: Vec<char> = "abZ09 \\\":/._-游戏é库".chars().collect();
        let mut rng = Rng(0x0bad_c0de_1357_9bdf);
        for _ in 0..300 {
            let count = 1 + rng.below(4);
            let mut paths = Vec::new();
            for _ in 0..count {
                let mut path = String::new();
                while path.is_empty() {
                    push_random(&mut rng, &mut path, &alphabet, 24);
                }
                paths.push(path);
            }
            let mut vdf = String::from("\"libraryfolders\"\n{\n");
            for (index, path) in paths.iter().enumerate() {
                vdf.push_str(&format!(
                    "\t\"{index}\"\n\t{{\n\t\t\"path\"\t\t{}\n\t\t\"label\"\t\t\"\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"10\" \"20\"\n\t\t}}\n\t}}\n",
                    vdf_escape(path)
                ));
            }
            vdf.push_str("}\n");
            assert_eq!(Libraries::parse_steam(&vdf), paths);
        }
    }

    #[test]
    fn epic_parser_roundtrips_generated_json() {
        let alphabet: Vec<char> = "abZ09 \"\\/\n\t{}[],:游戏é😀".chars().collect();
        let mut rng = Rng(0xfeed_face_2468_ace0);
        for _ in 0..300 {
            let mut location = String::new();
            while location.is_empty() {
                push_random(&mut rng, &mut location, &alphabet, 24);
            }
            let item = format!(
                "{{\n  \"AppName\": \"Fuzz\",\n  \"InstallLocation\": {},\n  \"Nested\": {{\"a\": [1, 2, {}]}}\n}}",
                json_escape(&location),
                json_escape(&location)
            );
            assert_eq!(Libraries::parse_epic(&item), Some(location));
        }
    }

    #[test]
    fn detector_discovers_lazily_and_caches_library_verdicts() {
        let mut detector = Detector::new();
        let discovers = Cell::new(0);
        let exists_calls = Cell::new(0);
        let libs = make_libs(&[("d:\\steamlibrary\\steamapps\\common", "Steam")]);
        let exists = |_: &str| {
            exists_calls.set(exists_calls.get() + 1);
            false
        };
        let now = Instant::now();
        let path = "D:\\SteamLibrary\\steamapps\\common\\Game\\game.exe";
        assert_eq!(
            detector.check_with(
                path,
                true,
                now,
                || {
                    discovers.set(discovers.get() + 1);
                    libs.clone()
                },
                &exists
            ),
            Some(Why::Library("Steam"))
        );
        // The first check probes only UnityPlayer.dll before matching the library root.
        assert_eq!((discovers.get(), exists_calls.get()), (1, 1));
        assert_eq!(
            detector.check_with(
                path,
                true,
                now,
                || -> Libraries { panic!("cached verdict must not rediscover") },
                &exists
            ),
            Some(Why::Library("Steam"))
        );
        assert_eq!((discovers.get(), exists_calls.get()), (1, 1));
    }

    #[test]
    fn detector_cached_hits_skip_file_probes_and_rediscovery() {
        let mut detector = Detector::new();
        let discovers = Cell::new(0);
        let exists_calls = Cell::new(0);
        let exists = |_: &str| {
            exists_calls.set(exists_calls.get() + 1);
            false
        };
        let now = Instant::now();
        let path = "D:\\Games\\Foo\\Foo.exe";
        assert_eq!(
            detector.check_with(
                path,
                false,
                now,
                || {
                    discovers.set(discovers.get() + 1);
                    Libraries::default()
                },
                &exists
            ),
            None
        );
        assert_eq!((discovers.get(), exists_calls.get()), (1, 1));
        let later = now + Duration::from_secs(3600);
        assert_eq!(
            detector.check_with(
                path,
                false,
                later,
                || -> Libraries { panic!("cached verdict must not rediscover") },
                &exists
            ),
            None
        );
        assert_eq!((discovers.get(), exists_calls.get()), (1, 1));
        assert_eq!(
            detector.check_with(
                path,
                true,
                later,
                || {
                    discovers.set(discovers.get() + 1);
                    Libraries::default()
                },
                &exists
            ),
            None
        );
        assert_eq!((discovers.get(), exists_calls.get()), (2, 2));
    }

    #[test]
    fn detector_keeps_games_sticky_after_leaving_fullscreen() {
        let mut detector = Detector::new();
        let libs = make_libs(&[("d:\\steamlibrary\\steamapps\\common", "Steam")]);
        let now = Instant::now();
        let path = "D:\\SteamLibrary\\steamapps\\common\\Game\\game.exe";
        assert_eq!(
            detector.check_with(path, true, now, || libs.clone(), &no_files),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            detector.check_with(
                path,
                false,
                now,
                || -> Libraries { panic!("sticky path must not rediscover") },
                &no_files
            ),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            detector.check_with(
                "D:/STEAMLIBRARY/steamapps/common/Game/game.exe",
                false,
                now,
                || -> Libraries { panic!("sticky path must not rediscover") },
                &no_files
            ),
            Some(Why::Library("Steam"))
        );
        assert_eq!(
            detector.check_with(
                path,
                true,
                now,
                || -> Libraries { panic!("cached path must not rediscover") },
                &no_files
            ),
            Some(Why::Library("Steam"))
        );
        let unity = "D:\\Games\\UnityGame\\UnityGame.exe";
        assert_eq!(
            detector.check_with(unity, false, now, || libs.clone(), &|_| true),
            Some(Why::Engine("Unity"))
        );
        let probes = Cell::new(0);
        let counting = |_: &str| {
            probes.set(probes.get() + 1);
            false
        };
        assert_eq!(
            detector.check_with(
                unity,
                false,
                now,
                || -> Libraries { panic!("sticky path must not rediscover") },
                &counting
            ),
            Some(Why::Engine("Unity"))
        );
        assert_eq!(probes.get(), 0);
    }

    #[test]
    fn detector_sticky_paths_survive_cache_eviction() {
        let mut detector = Detector::new();
        let now = Instant::now();
        let game = "D:\\SteamLibrary\\steamapps\\common\\Game\\game.exe";
        let libs = make_libs(&[("d:\\steamlibrary\\steamapps\\common", "Steam")]);
        assert_eq!(
            detector.check_with(game, true, now, || libs.clone(), &no_files),
            Some(Why::Library("Steam"))
        );
        for i in 0..CACHE_CAPACITY {
            let path = format!("D:\\Other\\app{i}.exe");
            assert_eq!(
                detector.check_with(&path, false, now, Libraries::default, &no_files),
                None
            );
        }
        assert_eq!(detector.cache.len(), CACHE_CAPACITY);
        let probes = Cell::new(0);
        let counting = |_: &str| {
            probes.set(probes.get() + 1);
            false
        };
        assert_eq!(
            detector.check_with(
                game,
                false,
                now,
                || -> Libraries { panic!("sticky hit should not rediscover") },
                &counting
            ),
            Some(Why::Library("Steam"))
        );
        assert_eq!(probes.get(), 0);
    }

    #[test]
    fn detector_cache_is_bounded_and_drops_oldest() {
        let mut detector = Detector::new();
        let now = Instant::now();
        let exists_calls = Cell::new(0);
        let exists = |_: &str| {
            exists_calls.set(exists_calls.get() + 1);
            false
        };
        let mut discoveries = 0;
        for i in 0..CACHE_CAPACITY {
            let path = format!("D:\\Games\\app{i}.exe");
            detector.check_with(
                &path,
                false,
                now,
                || {
                    discoveries += 1;
                    Libraries::default()
                },
                &exists,
            );
        }
        assert_eq!(detector.cache.len(), CACHE_CAPACITY);
        assert_eq!(exists_calls.get(), CACHE_CAPACITY);
        assert_eq!(discoveries, 1);
        for i in 0..CACHE_CAPACITY {
            let path = format!("D:\\Games\\app{i}.exe");
            assert_eq!(
                detector.check_with(
                    &path,
                    false,
                    now,
                    || -> Libraries { panic!("cached verdict must not rediscover") },
                    &exists
                ),
                None
            );
        }
        assert_eq!(exists_calls.get(), CACHE_CAPACITY);
        let overflow = "D:\\Games\\overflow.exe";
        detector.check_with(
            overflow,
            false,
            now,
            || -> Libraries { panic!("not stale") },
            &exists,
        );
        assert_eq!(detector.cache.len(), CACHE_CAPACITY);
        assert_eq!(exists_calls.get(), CACHE_CAPACITY + 1);
        // app1 survived the overflow and stays cached.
        detector.check_with(
            "D:\\Games\\app1.exe",
            false,
            now,
            || -> Libraries { panic!("not stale") },
            &exists,
        );
        assert_eq!(exists_calls.get(), CACHE_CAPACITY + 1);
        // app0 was the oldest entry and is judged again (which evicts app1).
        detector.check_with(
            "D:\\Games\\app0.exe",
            false,
            now,
            || -> Libraries { panic!("not stale") },
            &exists,
        );
        assert_eq!(exists_calls.get(), CACHE_CAPACITY + 2);
        // app2 is still cached after app0's insertion.
        detector.check_with(
            "D:\\Games\\app2.exe",
            false,
            now,
            || -> Libraries { panic!("not stale") },
            &exists,
        );
        assert_eq!(exists_calls.get(), CACHE_CAPACITY + 2);
    }

    #[test]
    fn detector_rediscovers_only_when_stale_and_uncached() {
        let mut detector = Detector::new();
        let now = Instant::now();
        let discovers = Cell::new(0);
        let path_a = "D:\\Games\\a.exe";
        let path_b = "D:\\Games\\b.exe";
        let path_c = "D:\\Games\\c.exe";
        let discover = || {
            discovers.set(discovers.get() + 1);
            Libraries::default()
        };
        detector.check_with(path_a, false, now, discover, &no_files);
        assert_eq!(discovers.get(), 1);
        let discover = || {
            discovers.set(discovers.get() + 1);
            Libraries::default()
        };
        detector.check_with(
            path_b,
            false,
            now + Duration::from_secs(599),
            discover,
            &no_files,
        );
        assert_eq!(discovers.get(), 1);
        let discover = || {
            discovers.set(discovers.get() + 1);
            Libraries::default()
        };
        detector.check_with(
            path_c,
            false,
            now + Duration::from_secs(600),
            discover,
            &no_files,
        );
        assert_eq!(discovers.get(), 2);
        detector.check_with(
            path_c,
            false,
            now + Duration::from_secs(1200),
            || -> Libraries { panic!("cached verdict must not rediscover") },
            &no_files,
        );
        assert_eq!(discovers.get(), 2);
    }

    #[test]
    fn detector_cached_hits_are_fast() {
        let mut detector = Detector::new();
        let now = Instant::now();
        let paths: Vec<String> = (0..CACHE_CAPACITY)
            .map(|i| format!("D:\\Games\\app{i}.exe"))
            .collect();
        for path in &paths {
            detector.check_with(path, false, now, Libraries::default, &no_files);
        }
        let rounds = 2_000u32;
        let start = Instant::now();
        for _ in 0..rounds {
            for path in &paths {
                let verdict = detector.check_with(
                    path,
                    false,
                    now,
                    || -> Libraries { panic!("cached") },
                    &no_files,
                );
                assert_eq!(verdict, None);
            }
        }
        let per_hit = start.elapsed() / (rounds * CACHE_CAPACITY as u32);
        assert!(
            per_hit < Duration::from_micros(5),
            "cached lookup averaged {per_hit:?}"
        );
    }

    #[test]
    fn covers_monitor_rejects_null_and_bogus_handles() {
        assert!(!covers_monitor(0));
        assert!(!covers_monitor(0xDEAD_BEEF_u32 as isize));
    }

    #[test]
    #[ignore = "reads live machine state"]
    fn live_smoke() {
        let libs = Libraries::discover();
        println!("discover() roots: {:#?}", libs.roots);
        // SAFETY: plain query returning the current foreground window handle or null.
        let foreground = unsafe { GetForegroundWindow() };
        let covers = covers_monitor(foreground as isize);
        println!("GetForegroundWindow() = {foreground:?}, covers_monitor = {covers}");
        let mut detector = Detector::new();
        let probe = detector.check("C:\\Windows\\System32\\notepad.exe", 0);
        println!("Detector::check(notepad, 0) = {probe:?}");
        assert!(!covers_monitor(foreground as isize) || covers);
    }
}
