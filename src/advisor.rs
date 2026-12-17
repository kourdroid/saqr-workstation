use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Clone, Copy)]
struct FastHasher(u64);

impl Default for FastHasher {
    fn default() -> Self {
        FastHasher(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            h = (h.rotate_left(5) ^ u64::from_le_bytes(*chunk)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            h = (h.rotate_left(5) ^ u64::from_le_bytes(word)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

#[derive(Debug, Clone, Copy)]
pub struct Sample<'a> {
    pub path: &'a str,
    pub cores: f64,
    pub in_use: bool,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub path: String,
    pub name: String,
    pub seconds: u32,
    pub cores: f64,
    pub days: u8,
}

#[derive(Debug, Clone, PartialEq)]
struct Bucket {
    day: u32,
    ms: u64,
    core_ms: f64,
}

#[derive(Debug, Clone)]
struct Entry {
    path: String,
    last_seen_day: u32,
    buckets: Vec<Bucket>,
    cached_day: u32,
    cached_ms: u64,
    cache_valid: bool,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.last_seen_day == other.last_seen_day
            && self.buckets == other.buckets
    }
}

fn window_ms(entry: &mut Entry, day: u32) -> u64 {
    if !entry.cache_valid || entry.cached_day != day {
        entry.cached_ms = entry
            .buckets
            .iter()
            .filter(|b| in_window(day, b.day))
            .map(|b| b.ms)
            .fold(0, u64::saturating_add);
        entry.cached_day = day;
        entry.cache_valid = true;
    }
    entry.cached_ms
}

#[derive(Debug, Clone)]
struct ScratchItem {
    key: String,
    generation: u64,
    cores: f64,
    in_use: bool,
    last_idx: usize,
}

#[derive(Debug, Clone, Default)]
struct Scratch {
    generation: u64,
    lower: String,
    index: FastMap<String, usize>,
    items: Vec<ScratchItem>,
    touched: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Advisor {
    entries: FastMap<String, Entry>,
    dismissals: FastMap<String, u32>,
    prev_ms: Option<u64>,
    scratch: Scratch,
}

impl PartialEq for Advisor {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries && self.dismissals == other.dismissals
    }
}

const HEADER: &str = "saqr-advisor 1";
const MAX_PATH_CHARS: usize = 1024;
const MAX_TRACKED: usize = 64;
const MAX_DISMISSALS: usize = 64;
const MAX_SUGGESTIONS: usize = 3;
const WINDOW_DAYS: u32 = 7;
const DISMISS_DAYS: u32 = 30;
const MIN_CORES: f64 = 0.50;
const CORES_CAP: f64 = 1024.0;
const MAX_ELAPSED_MS: u64 = 3000;
const MIN_CREDITED_MS: u64 = 120_000;
const SOLO_DAY_MS: u64 = 600_000;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_BUCKETS: usize = MAX_TRACKED * WINDOW_DAYS as usize;

const EXCLUDED_NAMES: &[&str] = &[
    "saqr",
    "saqr-studio",
    "saqr-lab",
    "windowsterminal",
    "wezterm-gui",
    "conhost",
    "cmd",
    "powershell",
    "pwsh",
    "bash",
    "sh",
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "msedgewebview2",
    "discord",
    "teams",
    "ms-teams",
    "zoom",
    "slack",
    "skype",
    "whatsapp",
    "telegram",
    "spotify",
    "obs64",
    "obs32",
    "audiodg",
    "wispr flow",
    "code",
    "cursor",
    "devenv",
    "t3 code (beta)",
    "t3 code",
    "codex",
    "claude",
    "chatgpt",
    "opencode",
    "studio64",
    "idea64",
    "vmmem",
    "vmmemwsl",
    "vmwp",
    "vmcompute",
    "docker desktop",
    "com.docker.backend",
    "com.docker.service",
    "wslservice",
    "qemu-system-x86_64",
    "emulator",
    "msmpeng",
    "mpdefendercoreservice",
    "nissrv",
    "nvcontainer",
    "nvidia overlay",
    "nvdisplay.container",
    "rtss",
    "msiafterburner",
];

fn valid_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH_CHARS * 4 {
        return false;
    }
    let mut chars = 0usize;
    for c in path.chars() {
        if c.is_control() {
            return false;
        }
        chars += 1;
        if chars > MAX_PATH_CHARS {
            return false;
        }
    }
    true
}

fn lower_path(path: &str) -> String {
    path.to_lowercase()
}

fn in_window(day: u32, bucket_day: u32) -> bool {
    bucket_day <= day && day - bucket_day < WINDOW_DAYS
}

fn app_name(path: &str) -> &str {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    if name.len() >= 4
        && name.is_char_boundary(name.len() - 4)
        && name[name.len() - 4..].eq_ignore_ascii_case(".exe")
    {
        &name[..name.len() - 4]
    } else {
        name
    }
}

pub fn excluded(path: &str) -> bool {
    let normalized = path.replace('/', "\\").to_lowercase();
    let bytes = normalized.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_lowercase() || bytes[1] != b':' || bytes[2] != b'\\' {
        return true;
    }
    let rest = &normalized[3..];
    if rest.starts_with("windows\\") {
        return true;
    }
    if normalized.contains("\\windowsapps\\") || normalized.contains("\\windows defender\\") {
        return true;
    }
    let name = normalized.rsplit('\\').next().unwrap_or("");
    let base = name.strip_suffix(".exe").unwrap_or(name);
    if EXCLUDED_NAMES.contains(&base) {
        return true;
    }
    if base.starts_with("voicemeeter") {
        return true;
    }
    if base.starts_with("lenovovantage") || base.starts_with("lenovo vantage") {
        return true;
    }
    base.contains("antivirus") || base.contains("defender") || base.contains("malware")
}

fn add_credit(entry: &mut Entry, day: u32, ms: u64, core_ms: f64) {
    entry.buckets.retain(|b| in_window(day, b.day));
    if let Some(b) = entry.buckets.iter_mut().find(|b| b.day == day) {
        b.ms = b.ms.saturating_add(ms);
        let sum = b.core_ms + core_ms;
        b.core_ms = if sum.is_finite() { sum } else { f64::MAX };
    } else {
        let core_ms = if core_ms.is_finite() {
            core_ms
        } else {
            f64::MAX
        };
        entry.buckets.push(Bucket { day, ms, core_ms });
    }
}

impl Advisor {
    pub fn observe(&mut self, now_ms: u64, day: u32, contended: bool, samples: &[Sample]) {
        let elapsed = match self.prev_ms {
            Some(prev) if now_ms > prev => {
                let delta = now_ms - prev;
                if delta <= MAX_ELAPSED_MS { delta } else { 0 }
            }
            _ => 0,
        };
        self.prev_ms = Some(now_ms);
        if !contended || samples.is_empty() {
            return;
        }

        let Advisor {
            entries, scratch, ..
        } = self;
        let Scratch {
            generation,
            lower,
            index,
            items,
            touched,
        } = scratch;
        let stamp = generation.wrapping_add(1);
        if stamp == 0 {
            items.clear();
            index.clear();
            *generation = 1;
        } else {
            *generation = stamp;
        }
        let stamp = *generation;
        touched.clear();
        if items.len() > 4096 {
            items.clear();
            index.clear();
        }

        for (i, s) in samples.iter().enumerate() {
            lower.clear();
            if s.path.is_ascii() {
                let bytes = s.path.as_bytes();
                if bytes.is_empty() || bytes.len() > MAX_PATH_CHARS {
                    continue;
                }
                lower.reserve(bytes.len());
                let mut ok = true;
                for &b in bytes {
                    if b < 0x20 || b == 0x7f {
                        ok = false;
                        break;
                    }
                    lower.push(b.to_ascii_lowercase() as char);
                }
                if !ok {
                    continue;
                }
            } else {
                if !valid_path(s.path) {
                    continue;
                }
                lower.push_str(&s.path.to_lowercase());
            }
            let cores = if s.cores.is_finite() && s.cores >= 0.0 {
                s.cores.min(CORES_CAP)
            } else {
                0.0
            };
            let idx = match index.get(lower.as_str()) {
                Some(&idx) => idx,
                None => {
                    let idx = items.len();
                    let key = lower.clone();
                    index.insert(key.clone(), idx);
                    items.push(ScratchItem {
                        key,
                        generation: 0,
                        cores: 0.0,
                        in_use: false,
                        last_idx: 0,
                    });
                    idx
                }
            };
            let item = &mut items[idx];
            if item.generation != stamp {
                item.generation = stamp;
                item.cores = 0.0;
                item.in_use = false;
                touched.push(idx);
            }
            item.cores += cores;
            item.in_use |= s.in_use || s.approved;
            item.last_idx = i;
        }

        let mut victim: Option<(String, u64, u32)> = None;
        for &idx in touched.iter() {
            let agg = &items[idx];
            if agg.in_use {
                continue;
            }
            let key = agg.key.as_str();
            let earned = if elapsed > 0 && agg.cores >= MIN_CORES {
                elapsed
            } else {
                0
            };
            let core_earned = if earned > 0 {
                agg.cores * earned as f64
            } else {
                0.0
            };
            let sample_path = samples[agg.last_idx].path;

            if let Some(entry) = entries.get_mut(key) {
                entry.path.clear();
                entry.path.push_str(sample_path);
                entry.last_seen_day = day;
                entry.cache_valid = false;
                if earned > 0 {
                    add_credit(entry, day, earned, core_earned);
                } else {
                    entry.buckets.retain(|b| in_window(day, b.day));
                }
                if let Some((victim_key, victim_ms, victim_day)) = &victim {
                    if victim_key == key {
                        victim = None;
                    } else {
                        let ms = window_ms(entry, day);
                        if (ms, day, key) < (*victim_ms, *victim_day, victim_key.as_str()) {
                            victim = Some((key.to_owned(), ms, day));
                        }
                    }
                }
            } else {
                if entries.len() >= MAX_TRACKED {
                    if earned == 0 {
                        continue;
                    }
                    if victim.is_none() {
                        for entry in entries.values_mut() {
                            window_ms(entry, day);
                        }
                        victim = entries
                            .iter()
                            .min_by(|(ka, ea), (kb, eb)| {
                                (ea.cached_ms, ea.last_seen_day, ka).cmp(&(
                                    eb.cached_ms,
                                    eb.last_seen_day,
                                    kb,
                                ))
                            })
                            .map(|(k, e)| (k.clone(), e.cached_ms, e.last_seen_day));
                    }
                    let Some((victim_key, victim_ms, victim_day)) = &victim else {
                        continue;
                    };
                    if (*victim_ms, *victim_day, victim_key.as_str()) >= (earned, day, key) {
                        continue;
                    }
                    let victim_key = victim_key.clone();
                    entries.remove(&victim_key);
                    victim = None;
                }
                let mut entry = Entry {
                    path: sample_path.to_owned(),
                    last_seen_day: day,
                    buckets: Vec::new(),
                    cached_day: day,
                    cached_ms: 0,
                    cache_valid: true,
                };
                if earned > 0 {
                    entry.buckets.push(Bucket {
                        day,
                        ms: earned,
                        core_ms: core_earned,
                    });
                    entry.cached_ms = earned;
                }
                if let Some((victim_key, victim_ms, victim_day)) = &victim
                    && (entry.cached_ms, day, key) < (*victim_ms, *victim_day, victim_key.as_str())
                {
                    victim = Some((key.to_owned(), entry.cached_ms, day));
                }
                entries.insert(agg.key.clone(), entry);
            }
        }
    }

    pub fn suggestions(&self, day: u32) -> Vec<Suggestion> {
        let mut ranked: Vec<(f64, Suggestion)> = Vec::new();
        for (key, entry) in &self.entries {
            if excluded(&entry.path) {
                continue;
            }
            if let Some(&dismissed_day) = self.dismissals.get(key.as_str())
                && (day < dismissed_day || day - dismissed_day < DISMISS_DAYS)
            {
                continue;
            }
            let mut total_ms: u64 = 0;
            let mut total_core_ms = 0.0f64;
            let mut days: u32 = 0;
            for b in &entry.buckets {
                if in_window(day, b.day) {
                    total_ms = total_ms.saturating_add(b.ms);
                    let sum = total_core_ms + b.core_ms;
                    total_core_ms = if sum.is_finite() { sum } else { f64::MAX };
                    days = days.saturating_add(1);
                }
            }
            if total_ms < MIN_CREDITED_MS {
                continue;
            }
            if days < 2 && total_ms < SOLO_DAY_MS {
                continue;
            }
            let mean = total_core_ms / total_ms as f64;
            if mean < MIN_CORES {
                continue;
            }
            let seconds = (total_ms / 1000).min(u32::MAX as u64) as u32;
            ranked.push((
                total_core_ms,
                Suggestion {
                    path: entry.path.clone(),
                    name: app_name(&entry.path).to_owned(),
                    seconds,
                    cores: mean,
                    days: days.min(u8::MAX as u32) as u8,
                },
            ));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
        ranked.truncate(MAX_SUGGESTIONS);
        ranked.into_iter().map(|(_, s)| s).collect()
    }

    pub fn dismiss(&mut self, path: &str, day: u32) {
        if !valid_path(path) {
            return;
        }
        let key = lower_path(path);
        if self.dismissals.contains_key(key.as_str()) {
            self.dismissals.insert(key, day);
            return;
        }
        if self.dismissals.len() >= MAX_DISMISSALS {
            let oldest = self
                .dismissals
                .iter()
                .min_by(|(ka, da), (kb, db)| da.cmp(db).then_with(|| ka.cmp(kb)))
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                self.dismissals.remove(&oldest);
            }
        }
        self.dismissals.insert(key, day);
    }

    pub fn forget(&mut self, path: &str) {
        if !valid_path(path) {
            return;
        }
        let key = lower_path(path);
        self.entries.remove(&key);
        self.dismissals.remove(&key);
    }

    pub fn encode(&self) -> String {
        let mut entry_keys: Vec<&String> = self.entries.keys().collect();
        entry_keys.sort_unstable();
        let mut out = String::from(HEADER);
        for (i, key) in entry_keys.iter().enumerate() {
            let entry = &self.entries[*key];
            if entry.buckets.is_empty() {
                let _ = write!(out, "\nE\t{}\t{}", entry.last_seen_day, entry.path);
                continue;
            }
            for (j, b) in entry.buckets.iter().enumerate() {
                if j == 0 {
                    let _ = write!(
                        out,
                        "\nB\t{}\t{}\t{}\t{:016x}\t{}",
                        entry.last_seen_day,
                        b.day,
                        b.ms,
                        b.core_ms.to_bits(),
                        entry.path
                    );
                } else {
                    let _ = write!(
                        out,
                        "\nB\t{}\t{}\t{}\t{:016x}",
                        i,
                        b.day,
                        b.ms,
                        b.core_ms.to_bits()
                    );
                }
            }
        }
        let mut dismissal_keys: Vec<&String> = self.dismissals.keys().collect();
        dismissal_keys.sort_unstable();
        for key in dismissal_keys {
            let _ = write!(out, "\nD\t{}\t{}", self.dismissals[key], key);
        }
        out
    }

    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_INPUT_BYTES {
            return None;
        }
        let body = text.strip_suffix('\n').unwrap_or(text);
        let mut lines = body.split('\n');
        if lines.next()? != HEADER {
            return None;
        }

        let mut entries: Vec<Entry> = Vec::new();
        let mut bucket_lines = 0usize;
        let mut dismissals: FastMap<String, u32> = FastMap::default();

        for line in lines {
            if line.is_empty() {
                return None;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            match *fields.first()? {
                "E" => {
                    if fields.len() != 3 {
                        return None;
                    }
                    let last_seen_day = parse_u32(fields[1])?;
                    let path = fields[2];
                    if !valid_path(path) || entries.len() >= MAX_TRACKED {
                        return None;
                    }
                    entries.push(Entry {
                        path: path.to_owned(),
                        last_seen_day,
                        buckets: Vec::new(),
                        cached_day: 0,
                        cached_ms: 0,
                        cache_valid: false,
                    });
                }
                "B" if fields.len() == 6 => {
                    let last_seen_day = parse_u32(fields[1])?;
                    let day = parse_u32(fields[2])?;
                    let ms = parse_u64(fields[3])?;
                    let core_ms = parse_core_bits(fields[4])?;
                    let path = fields[5];
                    if ms == 0
                        || !valid_path(path)
                        || entries.len() >= MAX_TRACKED
                        || bucket_lines >= MAX_BUCKETS
                        || day > last_seen_day
                        || last_seen_day - day >= WINDOW_DAYS
                    {
                        return None;
                    }
                    entries.push(Entry {
                        path: path.to_owned(),
                        last_seen_day,
                        buckets: vec![Bucket { day, ms, core_ms }],
                        cached_day: 0,
                        cached_ms: 0,
                        cache_valid: false,
                    });
                    bucket_lines += 1;
                }
                "B" if fields.len() == 5 => {
                    let index = parse_usize(fields[1])?;
                    let day = parse_u32(fields[2])?;
                    let ms = parse_u64(fields[3])?;
                    let core_ms = parse_core_bits(fields[4])?;
                    if ms == 0 || bucket_lines >= MAX_BUCKETS {
                        return None;
                    }
                    let entry = entries.get_mut(index)?;
                    if day > entry.last_seen_day
                        || entry.last_seen_day - day >= WINDOW_DAYS
                        || entry.buckets.iter().any(|b| b.day == day)
                    {
                        return None;
                    }
                    entry.buckets.push(Bucket { day, ms, core_ms });
                    bucket_lines += 1;
                }
                "D" => {
                    if fields.len() != 3 {
                        return None;
                    }
                    let day = parse_u32(fields[1])?;
                    let path = fields[2];
                    if !valid_path(path) {
                        return None;
                    }
                    let key = lower_path(path);
                    if dismissals.contains_key(key.as_str()) {
                        return None;
                    }
                    if dismissals.len() >= MAX_DISMISSALS {
                        return None;
                    }
                    dismissals.insert(key, day);
                }
                _ => return None,
            }
        }

        let mut map: FastMap<String, Entry> = FastMap::default();
        for mut entry in entries {
            entry.buckets.sort_unstable_by_key(|b| b.day);
            let key = lower_path(&entry.path);
            if map.insert(key, entry).is_some() {
                return None;
            }
        }

        Some(Advisor {
            entries: map,
            dismissals,
            prev_ms: None,
            scratch: Scratch::default(),
        })
    }
}

fn parse_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_u32(s: &str) -> Option<u32> {
    if !parse_digits(s) {
        return None;
    }
    s.parse().ok()
}

fn parse_u64(s: &str) -> Option<u64> {
    if !parse_digits(s) {
        return None;
    }
    s.parse().ok()
}

fn parse_usize(s: &str) -> Option<usize> {
    if !parse_digits(s) {
        return None;
    }
    s.parse().ok()
}

fn parse_core_bits(s: &str) -> Option<f64> {
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bits = u64::from_str_radix(s, 16).ok()?;
    if bits >> 63 != 0 {
        return None;
    }
    let value = f64::from_bits(bits);
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn sample(path: &str, cores: f64) -> Sample<'_> {
        Sample {
            path,
            cores,
            in_use: false,
            approved: false,
        }
    }

    fn feed(adv: &mut Advisor, path: &str, cores: f64, day: u32, seconds: u32, now: &mut u64) {
        adv.observe(*now, day, true, &[sample(path, cores)]);
        for _ in 0..seconds {
            *now += 1000;
            adv.observe(*now, day, true, &[sample(path, cores)]);
        }
    }

    fn feed_ms(adv: &mut Advisor, path: &str, cores: f64, day: u32, ms: u64, now: &mut u64) {
        adv.observe(*now, day, true, &[sample(path, cores)]);
        *now += ms;
        adv.observe(*now, day, true, &[sample(path, cores)]);
    }

    fn total_ms(adv: &Advisor, path: &str) -> u64 {
        adv.entries.get(&path.to_lowercase()).map_or(0, |e| {
            e.buckets.iter().map(|b| b.ms).fold(0, u64::saturating_add)
        })
    }

    fn rich_advisor() -> Advisor {
        let mut adv = Advisor::default();
        let mut now = 1_000;
        feed(
            &mut adv,
            "C:\\Users\\A\\.cargo\\bin\\rustc.exe",
            1.0,
            100,
            60,
            &mut now,
        );
        feed(
            &mut adv,
            "C:\\Users\\A\\.cargo\\bin\\rustc.exe",
            3.0,
            101,
            60,
            &mut now,
        );
        feed(&mut adv, "C:\\Tools\\java.exe", 2.0, 100, 30, &mut now);
        feed(&mut adv, "C:\\Tools\\ffmpeg.exe", 0.6, 101, 40, &mut now);
        adv.dismiss("C:\\Tools\\java.exe", 101);
        adv
    }

    #[test]
    fn passing_example_suggests_rustc() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let path = "C:\\Users\\A\\.cargo\\bin\\rustc.exe";
        feed(&mut adv, path, 3.0, 100, 70, &mut now);
        feed(&mut adv, path, 3.0, 101, 70, &mut now);
        assert_eq!(
            adv.suggestions(101),
            vec![Suggestion {
                path: path.to_owned(),
                name: "rustc".to_owned(),
                seconds: 140,
                cores: 3.0,
                days: 2,
            }]
        );
    }

    #[test]
    fn failing_example_never_suggests_discord() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let path = "C:\\Users\\A\\AppData\\Local\\Discord\\app-1\\Discord.exe";
        feed(&mut adv, path, 3.0, 100, 3600, &mut now);
        assert!(adv.suggestions(100).is_empty());
        assert!(excluded(path));
    }

    #[test]
    fn aggregation_sums_same_lowercase_path_and_uses_last_sample_case() {
        let mut adv = Advisor::default();
        adv.observe(
            0,
            10,
            true,
            &[
                sample("C:\\A\\Tool.exe", 0.25),
                sample("c:\\a\\tool.EXE", 0.25),
            ],
        );
        adv.observe(
            1000,
            10,
            true,
            &[
                Sample {
                    path: "C:\\A\\Tool.exe",
                    cores: 0.0,
                    in_use: false,
                    approved: false,
                },
                sample("C:\\A\\Tool.exe", 0.25),
                sample("c:\\a\\tool.EXE", 0.25),
            ],
        );
        assert_eq!(adv.entries.len(), 1);
        let entry = &adv.entries["c:\\a\\tool.exe"];
        assert_eq!(entry.path, "c:\\a\\tool.EXE");
        assert_eq!(entry.buckets.len(), 1);
        assert_eq!(entry.buckets[0].ms, 1000);
        assert_eq!(entry.buckets[0].core_ms, 500.0);

        let mut low = Advisor::default();
        low.observe(0, 10, true, &[sample("C:\\A\\Low.exe", 0.49)]);
        low.observe(1000, 10, true, &[sample("C:\\A\\Low.exe", 0.49)]);
        assert_eq!(total_ms(&low, "C:\\A\\Low.exe"), 0);

        let mut split = Advisor::default();
        split.observe(
            0,
            10,
            true,
            &[
                sample("C:\\A\\Split.exe", 0.2),
                sample("c:\\a\\split.exe", 0.29),
            ],
        );
        split.observe(
            1000,
            10,
            true,
            &[
                sample("C:\\A\\Split.exe", 0.2),
                sample("c:\\a\\split.exe", 0.29),
            ],
        );
        assert_eq!(total_ms(&split, "C:\\A\\Split.exe"), 0);
    }

    #[test]
    fn in_use_or_approved_skips_whole_path_for_that_second() {
        let path = "C:\\A\\Tool.exe";
        for flag in [true, false] {
            let mut adv = Advisor::default();
            let mut now = 0;
            feed(&mut adv, path, 1.0, 10, 5, &mut now);
            let before = total_ms(&adv, path);
            let mut s1 = sample(path, 5.0);
            let mut s2 = sample("c:\\a\\tool.exe", 5.0);
            if flag {
                s1.in_use = true;
            } else {
                s2.approved = true;
            }
            now += 1000;
            adv.observe(now, 10, true, &[s1, s2]);
            assert_eq!(total_ms(&adv, path), before);
        }

        let mut adv = Advisor::default();
        adv.observe(0, 10, true, &[sample("C:\\A\\Old.exe", 1.0)]);
        adv.observe(
            1000,
            10,
            true,
            &[Sample {
                path: "C:\\A\\New.exe",
                cores: 3.0,
                in_use: true,
                approved: false,
            }],
        );
        let entry = &adv.entries["c:\\a\\old.exe"];
        assert_eq!(entry.path, "C:\\A\\Old.exe");
        assert!(entry.buckets.is_empty());
        assert!(!adv.entries.contains_key("c:\\a\\new.exe"));
    }

    #[test]
    fn elapsed_boundaries_and_first_call() {
        for (delta, expected) in [(0u64, 0u64), (1, 1), (3000, 3000), (3001, 0), (60_000, 0)] {
            let mut adv = Advisor::default();
            let path = "C:\\Tools\\rustc.exe";
            adv.observe(1000, 50, true, &[sample(path, 1.0)]);
            assert_eq!(total_ms(&adv, path), 0, "first call must credit nothing");
            adv.observe(1000 + delta, 50, true, &[sample(path, 1.0)]);
            assert_eq!(total_ms(&adv, path), expected, "delta {delta}");
        }

        let mut adv = Advisor::default();
        let path = "C:\\Tools\\rustc.exe";
        adv.observe(5000, 50, true, &[sample(path, 1.0)]);
        adv.observe(4000, 50, true, &[sample(path, 1.0)]);
        assert_eq!(total_ms(&adv, path), 0);
        adv.observe(5000, 50, true, &[sample(path, 1.0)]);
        assert_eq!(total_ms(&adv, path), 1000);
    }

    #[test]
    fn uncontended_returns_fast_and_advances_previous_time() {
        let path = "C:\\Tools\\rustc.exe";
        let mut adv = Advisor::default();
        adv.observe(
            1000,
            50,
            false,
            &[
                Sample {
                    path,
                    cores: 100.0,
                    in_use: false,
                    approved: false,
                },
                Sample {
                    path: "bad\x01path",
                    cores: 3.0,
                    in_use: false,
                    approved: false,
                },
            ],
        );
        assert!(adv.entries.is_empty());
        adv.observe(2000, 50, true, &[sample(path, 3.0)]);
        assert_eq!(total_ms(&adv, path), 1000);
        adv.observe(3000, 50, false, &[sample(path, 3.0)]);
        assert_eq!(total_ms(&adv, path), 1000);
        adv.observe(3500, 50, true, &[sample(path, 3.0)]);
        assert_eq!(total_ms(&adv, path), 1500);
    }

    #[test]
    fn suggestion_threshold_boundaries() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 119, &mut now);
        assert!(adv.suggestions(100).is_empty());
        now += 1000;
        adv.observe(now, 101, true, &[sample(path, 1.0)]);
        assert_eq!(total_ms(&adv, path), 120_000);
        assert_eq!(adv.entries["c:\\tools\\java.exe"].buckets.len(), 2);
        assert_eq!(adv.suggestions(101).len(), 1);
        assert_eq!(adv.suggestions(101)[0].seconds, 120);
        assert_eq!(adv.suggestions(101)[0].days, 2);

        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 599, &mut now);
        assert!(adv.suggestions(100).is_empty());
        now += 1000;
        adv.observe(now, 100, true, &[sample(path, 1.0)]);
        assert_eq!(total_ms(&adv, path), 600_000);
        assert_eq!(adv.suggestions(100).len(), 1);
        assert_eq!(adv.suggestions(100)[0].seconds, 600);
        assert_eq!(adv.suggestions(100)[0].days, 1);

        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 120, &mut now);
        assert!(adv.suggestions(100).is_empty());
        feed(&mut adv, path, 1.0, 101, 120, &mut now);
        assert_eq!(adv.suggestions(101).len(), 1);
    }

    #[test]
    fn mean_cores_is_reported_and_required() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 0.5, 100, 60, &mut now);
        feed(&mut adv, path, 1.5, 101, 60, &mut now);
        let suggestions = adv.suggestions(101);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].cores, 1.0);
        assert_eq!(suggestions[0].seconds, 120);

        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 0.49, 100, 60, &mut now);
        feed(&mut adv, path, 0.49, 101, 60, &mut now);
        assert!(adv.suggestions(101).is_empty());
    }

    #[test]
    fn window_is_seven_days_including_today() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 60, &mut now);
        feed(&mut adv, path, 1.0, 101, 60, &mut now);
        let at_106 = adv.suggestions(106);
        assert_eq!(at_106.len(), 1);
        assert_eq!(at_106[0].days, 2);
        assert!(adv.suggestions(107).is_empty());
        assert!(adv.suggestions(108).is_empty());

        let mut solo = Advisor::default();
        let mut now = 0;
        feed(&mut solo, path, 1.0, 100, 600, &mut now);
        assert_eq!(solo.suggestions(100).len(), 1);
        let solo_106 = solo.suggestions(106);
        assert_eq!(solo_106.len(), 1);
        assert_eq!(solo_106[0].days, 1);
        assert_eq!(solo_106[0].seconds, 600);
        assert!(solo.suggestions(107).is_empty());

        // Observing on a newer day drops buckets that left the window.
        adv.observe(now + 1000, 107, true, &[sample(path, 0.1)]);
        let entry = &adv.entries["c:\\tools\\java.exe"];
        assert_eq!(entry.buckets.len(), 1);
        assert_eq!(entry.buckets[0].day, 101);
        adv.observe(now + 2000, 108, true, &[sample(path, 0.1)]);
        let entry = &adv.entries["c:\\tools\\java.exe"];
        assert!(entry.buckets.is_empty());
    }

    #[test]
    fn window_boundary_day_106_included_day_107_dropped() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 60, &mut now);
        feed(&mut adv, path, 1.0, 106, 60, &mut now);
        assert_eq!(adv.suggestions(106).len(), 1);
        assert_eq!(adv.suggestions(106)[0].days, 2);
        assert!(adv.suggestions(107).is_empty());
    }

    #[test]
    fn ordering_core_ms_desc_then_path_and_limit_three() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let alpha = "C:\\Apps\\alpha.exe";
        let beta = "C:\\Apps\\beta.exe";
        let gamma = "C:\\Apps\\gamma.exe";
        let zeta = "C:\\Apps\\zeta.exe";
        feed(&mut adv, alpha, 1.0, 100, 60, &mut now);
        feed(&mut adv, alpha, 1.0, 101, 60, &mut now);
        feed(&mut adv, zeta, 1.0, 100, 60, &mut now);
        feed(&mut adv, zeta, 1.0, 101, 60, &mut now);
        feed(&mut adv, beta, 2.0, 100, 60, &mut now);
        feed(&mut adv, beta, 2.0, 101, 60, &mut now);
        feed(&mut adv, gamma, 1.0, 100, 65, &mut now);
        feed(&mut adv, gamma, 1.0, 101, 65, &mut now);
        let suggested = adv.suggestions(101);
        assert_eq!(suggested.len(), 3);
        assert_eq!(suggested[0].path, beta);
        assert_eq!(suggested[1].path, gamma);
        assert_eq!(suggested[2].path, alpha);
        assert!(suggested.iter().all(|s| s.path != zeta));
    }

    #[test]
    fn name_and_path_come_from_newest_sample() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let path = "C:/Dev/Tools/rustc.EXE";
        feed(&mut adv, path, 1.0, 100, 60, &mut now);
        feed(&mut adv, path, 1.0, 101, 60, &mut now);
        let s = adv.suggestions(101);
        assert_eq!(s[0].name, "rustc");
        assert_eq!(s[0].path, path);

        now += 1000;
        adv.observe(now, 102, true, &[sample("C:/Dev/Tools/RUSTC.exe", 0.1)]);
        let s = adv.suggestions(102);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "RUSTC");
        assert_eq!(s[0].path, "C:/Dev/Tools/RUSTC.exe");

        assert_eq!(app_name("C:\\A\\b.exe.exe"), "b.exe");
        assert_eq!(app_name("C:\\A\\.EXE"), "");
        assert_eq!(app_name("C:\\A\\noext"), "noext");
        assert_eq!(app_name("C:\\A\\My.Tool.EXE"), "My.Tool");
        assert_eq!(app_name("C:\\A\\tool.EXE"), "tool");
        assert_eq!(app_name("C:\\A\\é.exe"), "é");
    }

    #[test]
    fn cores_cap_and_non_finite_or_negative_cores() {
        let path = "C:\\Tools\\cap.exe";
        let mut adv = Advisor::default();
        adv.observe(0, 10, true, &[sample(path, 5000.0), sample(path, 5000.0)]);
        adv.observe(
            1000,
            10,
            true,
            &[sample(path, 5000.0), sample(path, 5000.0)],
        );
        let b = &adv.entries["c:\\tools\\cap.exe"].buckets[0];
        assert_eq!(b.ms, 1000);
        assert_eq!(b.core_ms, 2048.0 * 1000.0);

        let bad = "C:\\Tools\\bad.exe";
        let mut adv = Advisor::default();
        let bad_samples = [
            sample(bad, f64::NAN),
            sample(bad, f64::INFINITY),
            sample(bad, f64::NEG_INFINITY),
            sample(bad, -1.0),
            sample(bad, -0.0),
        ];
        adv.observe(0, 10, true, &bad_samples);
        adv.observe(1000, 10, true, &bad_samples);
        assert_eq!(total_ms(&adv, bad), 0);
        adv.observe(2000, 10, true, &[sample(bad, 0.5)]);
        assert_eq!(total_ms(&adv, bad), 1000);
    }

    #[test]
    fn invalid_or_long_paths_are_ignored() {
        let exact = format!("C:\\{}.exe", "a".repeat(1024 - 3 - 4));
        let too_long = format!("C:\\{}.exe", "a".repeat(1024 - 3 - 4 + 1));
        assert_eq!(exact.chars().count(), 1024);
        assert_eq!(too_long.chars().count(), 1025);
        let mut adv = Advisor::default();
        adv.observe(0, 10, true, &[sample("", 3.0)]);
        adv.observe(
            0,
            10,
            true,
            &[
                sample("C:\\bad\x01.exe", 3.0),
                sample("C:\\bad\ttab.exe", 3.0),
            ],
        );
        adv.observe(0, 10, true, &[sample(&too_long, 3.0)]);
        assert!(adv.entries.is_empty());
        adv.observe(0, 10, true, &[sample(&exact, 3.0)]);
        adv.observe(1000, 10, true, &[sample(&exact, 3.0)]);
        assert_eq!(adv.entries.len(), 1);
        assert_eq!(total_ms(&adv, &exact), 1000);
    }

    #[test]
    fn eviction_picks_least_credited_time() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let mut paths = Vec::new();
        for i in 0..64 {
            let p = format!("C:\\Apps\\p{:02}.exe", i);
            feed_ms(&mut adv, &p, 1.0, 20, 10 * (i as u64 + 1), &mut now);
            paths.push(p);
        }
        assert_eq!(adv.entries.len(), 64);
        let new_path = "C:\\Apps\\new.exe";
        feed_ms(&mut adv, new_path, 1.0, 20, 1000, &mut now);
        assert_eq!(adv.entries.len(), 64);
        assert!(!adv.entries.contains_key(&paths[0].to_lowercase()));
        assert!(adv.entries.contains_key(&new_path.to_lowercase()));
        assert!(adv.entries.contains_key(&paths[1].to_lowercase()));
    }

    #[test]
    fn eviction_ties_older_last_seen_then_path() {
        let mut adv = Advisor::default();
        let mut now = 0;
        let old = "C:\\zz\\old.exe";
        let newer = "C:\\zz\\newer.exe";
        feed_ms(&mut adv, old, 1.0, 54, 100, &mut now);
        feed_ms(&mut adv, newer, 1.0, 55, 100, &mut now);
        for i in 0..62 {
            let p = format!("C:\\aa\\f{:02}.exe", i);
            feed_ms(&mut adv, &p, 1.0, 60, 100, &mut now);
        }
        assert_eq!(adv.entries.len(), 64);
        let incoming = "C:\\zz\\incoming.exe";
        feed_ms(&mut adv, incoming, 1.0, 60, 1000, &mut now);
        assert_eq!(adv.entries.len(), 64);
        assert!(!adv.entries.contains_key(&old.to_lowercase()));
        assert!(adv.entries.contains_key(&newer.to_lowercase()));
        assert!(adv.entries.contains_key(&incoming.to_lowercase()));
        for i in 0..62 {
            assert!(adv.entries.contains_key(&format!("c:\\aa\\f{:02}.exe", i)));
        }

        let mut tied = Advisor::default();
        let mut now = 0;
        for i in 0..64 {
            let p = format!("C:\\Apps\\p{:02}.exe", i);
            feed_ms(&mut tied, &p, 1.0, 60, 100, &mut now);
        }
        feed_ms(&mut tied, "C:\\Apps\\incoming.exe", 1.0, 60, 1000, &mut now);
        assert!(!tied.entries.contains_key("c:\\apps\\p00.exe"));
        assert!(tied.entries.contains_key("c:\\apps\\p01.exe"));
        assert!(tied.entries.contains_key("c:\\apps\\incoming.exe"));
    }

    #[test]
    fn lower_credited_new_path_does_not_evict() {
        let mut adv = Advisor::default();
        let mut now = 0;
        for i in 0..64 {
            let p = format!("C:\\Apps\\p{:02}.exe", i);
            feed_ms(&mut adv, &p, 1.0, 20, 1000, &mut now);
        }
        let snapshot = adv.clone();
        let incoming = "C:\\Apps\\incoming.exe";
        feed_ms(&mut adv, incoming, 1.0, 20, 500, &mut now);
        assert_eq!(adv, snapshot);
        assert!(!adv.entries.contains_key(&incoming.to_lowercase()));

        // The same credit, but a lexicographically smaller path loses the tie.
        let same = "C:\\Apps\\aaa.exe";
        feed_ms(&mut adv, same, 1.0, 20, 1000, &mut now);
        assert_eq!(adv, snapshot);
        assert!(!adv.entries.contains_key(&same.to_lowercase()));

        // A lexicographically larger path with the same credit wins the tie.
        let larger = "C:\\Apps\\zzz.exe";
        feed_ms(&mut adv, larger, 1.0, 20, 1000, &mut now);
        assert!(!adv.entries.contains_key("c:\\apps\\p00.exe"));
        assert!(adv.entries.contains_key(&larger.to_lowercase()));
    }

    #[test]
    fn zero_credit_new_path_never_evicts() {
        let mut adv = Advisor::default();
        let mut now = 0;
        for i in 0..64 {
            let p = format!("C:\\Apps\\p{:02}.exe", i);
            feed_ms(&mut adv, &p, 1.0, 20, 1000, &mut now);
        }
        let snapshot = adv.clone();
        let incoming = "C:\\Apps\\bridge.exe";
        adv.observe(now, 20, true, &[sample(incoming, 3.0)]);
        assert_eq!(adv, snapshot);
        now += 1000;
        adv.observe(now, 20, true, &[sample(incoming, 0.49)]);
        assert_eq!(adv, snapshot);
        now += 4000;
        adv.observe(now, 20, true, &[sample(incoming, 3.0)]);
        assert_eq!(adv, snapshot);
        assert!(!adv.entries.contains_key(&incoming.to_lowercase()));
    }

    #[test]
    fn dismiss_hides_for_thirty_days_and_expires() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 125, 60, &mut now);
        feed(&mut adv, path, 1.0, 126, 60, &mut now);
        assert_eq!(adv.suggestions(126).len(), 1);
        adv.dismiss("c:\\tools\\JAVA.EXE", 101);
        assert!(adv.suggestions(101).is_empty());
        assert!(adv.suggestions(115).is_empty());
        assert!(adv.suggestions(130).is_empty());
        assert_eq!(adv.suggestions(131).len(), 1);
        assert!(adv.suggestions(100).is_empty());
        adv.dismiss(path, 120);
        assert!(adv.suggestions(131).is_empty());
        assert!(adv.suggestions(149).is_empty());
        feed(&mut adv, path, 1.0, 149, 60, &mut now);
        feed(&mut adv, path, 1.0, 150, 60, &mut now);
        assert!(adv.suggestions(149).is_empty());
        assert_eq!(adv.suggestions(150).len(), 1);
    }

    #[test]
    fn at_most_64_dismissals_drops_oldest() {
        let mut adv = Advisor::default();
        for i in 0..64u32 {
            adv.dismiss(&format!("C:\\Apps\\d{:02}.exe", i), 100 + i);
        }
        assert_eq!(adv.dismissals.len(), 64);
        adv.dismiss("C:\\Apps\\d64.exe", 164);
        assert_eq!(adv.dismissals.len(), 64);
        assert!(!adv.dismissals.contains_key("c:\\apps\\d00.exe"));
        assert!(adv.dismissals.contains_key("c:\\apps\\d01.exe"));
        assert!(adv.dismissals.contains_key("c:\\apps\\d64.exe"));

        let mut tied = Advisor::default();
        for i in 0..64u32 {
            tied.dismiss(&format!("C:\\Apps\\t{:02}.exe", i), 50);
        }
        tied.dismiss("C:\\Apps\\t64.exe", 50);
        assert_eq!(tied.dismissals.len(), 64);
        assert!(!tied.dismissals.contains_key("c:\\apps\\t00.exe"));
        assert!(tied.dismissals.contains_key("c:\\apps\\t64.exe"));

        adv.dismiss("c:\\apps\\d01.exe", 200);
        assert_eq!(adv.dismissals.len(), 64);
        assert_eq!(adv.dismissals["c:\\apps\\d01.exe"], 200);

        let before = adv.clone();
        adv.dismiss("", 1);
        adv.dismiss("C:\\bad\x01.exe", 1);
        adv.dismiss(&format!("C:\\{}.exe", "a".repeat(1100)), 1);
        assert_eq!(adv, before);
    }

    #[test]
    fn forget_drops_entries_and_dismissals() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, 100, 60, &mut now);
        feed(&mut adv, path, 1.0, 101, 60, &mut now);
        adv.dismiss(path, 101);
        adv.forget("c:\\tools\\JAVA.exe");
        assert!(adv.entries.is_empty());
        assert!(adv.dismissals.is_empty());
        assert!(adv.suggestions(101).is_empty());
        assert!(!adv.encode().contains("java"));
        adv.forget("C:\\does\\not\\exist.exe");
        adv.forget("");
    }

    #[test]
    fn excluded_path_forms_and_names() {
        let always = [
            "rustc.exe",
            "C:rustc.exe",
            "\\\\server\\share\\app.exe",
            "\\\\?\\C:\\Tools\\rustc.exe",
            "C:\\",
            "relative/path/rustc.exe",
            "C:\\Windows\\System32\\svchost.exe",
            "c:/WINDOWS/explorer.exe",
            "D:\\Windows\\foo.exe",
            "C:\\Program Files\\WindowsApps\\Vendor.App.exe",
            "D:/Program Files/WindowsApps/foo.exe",
            "C:\\Program Files\\Windows Defender\\MsMpEng.exe",
            "D:\\Apps\\VoiceMeeterBanana.exe",
            "D:\\Apps\\voicemeeterpro_x64.EXE",
            "D:\\Apps\\VoiceMeeter.exe",
            "D:\\Apps\\LenovoVantageService.exe",
            "D:\\Apps\\Lenovo Vantage.exe",
            "D:\\Apps\\LENOVOVANTAGETray.exe",
            "D:\\Apps\\AcmeAntivirus.exe",
            "D:\\Apps\\SuperDefenderGuard.exe",
            "D:\\Apps\\MalwareBytes.exe",
            "C:\\Windows\\explorer.exe",
        ];
        for p in always {
            assert!(excluded(p), "expected excluded: {p}");
        }
        for base in EXCLUDED_NAMES {
            assert!(excluded(&format!("D:\\Apps\\{base}.exe")), "{base}");
            assert!(
                excluded(&format!("D:\\Apps\\{}.EXE", base.to_uppercase())),
                "{base}"
            );
            assert!(excluded(&format!("D:\\Apps\\{base}")), "{base}");
        }
        let allowed = [
            "C:\\Users\\A\\.cargo\\bin\\rustc.exe",
            "C:/Users/A/.cargo/bin/cargo.exe",
            "D:\\Apps\\MyTool.exe",
            "D:\\Tools\\java.exe",
            "D:\\Tools\\gradle.exe",
            "D:\\Tools\\ffmpeg.exe",
            "D:\\Tools\\git.exe",
            "D:\\Tools\\rg.exe",
            "D:\\Tools\\go.exe",
            "D:\\Tools\\dotnet.exe",
            "D:\\Tools\\tsc.exe",
            "C:\\WindowsOld\\foo.exe",
            "C:\\Windows.exe",
            "C:\\Data\\Windows\\foo.exe",
            "D:\\Apps\\badge.exe",
            "D:\\Apps\\defend.exe",
            "D:\\Apps\\NVIDIA Share.exe",
            "D:\\Apps\\windowsterminal-helper.exe",
            "D:\\Apps\\mychrome.exe",
            "D:\\Apps\\saqr-helper.exe",
            "D:\\Apps\\codehelper.exe",
        ];
        for p in allowed {
            assert!(!excluded(p), "expected allowed: {p}");
        }
    }

    #[test]
    fn encode_parse_empty_and_header_rules() {
        assert_eq!(Advisor::default().encode(), "saqr-advisor 1");
        assert_eq!(Advisor::parse("saqr-advisor 1"), Some(Advisor::default()));
        assert_eq!(Advisor::parse("saqr-advisor 1\n"), Some(Advisor::default()));
        for bad in [
            "",
            "saqr-advisor 2",
            "saqr-advisor 1 ",
            " saqr-advisor 1",
            "saqr-advisor 1\r\n",
            "SAQR-ADVISOR 1",
            "saqr-advisor 1\textra",
            "saqr-advisor 1\n\n",
            "\nsaqr-advisor 1",
        ] {
            assert_eq!(Advisor::parse(bad), None, "expected None for {bad:?}");
        }
    }

    #[test]
    fn encode_parse_roundtrip_and_determinism() {
        let adv = rich_advisor();
        let text = adv.encode();
        assert_eq!(text, adv.encode());
        let parsed = Advisor::parse(&text).expect("roundtrip parses");
        assert_eq!(parsed, adv);
        assert_eq!(parsed.encode(), text);
        assert_eq!(parsed.suggestions(101), adv.suggestions(101));
        assert_eq!(Advisor::parse(&format!("{text}\n")), Some(adv.clone()));
        assert_eq!(Advisor::parse(&format!("{text}\n\n")), None);
    }

    #[test]
    fn parse_rejects_malformed_and_duplicate_lines() {
        let full = "B\t10\t10\t100\t4008000000000000\tC:\\a.exe";
        let h = "saqr-advisor 1";
        let bad = [
            format!("{h}\nX\t10\tC:\\a.exe"),
            format!("{h}\nE\t10"),
            format!("{h}\nE\t10\tC:\\a.exe\textra"),
            format!("{h}\nE\t-1\tC:\\a.exe"),
            format!("{h}\nE\t+1\tC:\\a.exe"),
            format!("{h}\nE\t4294967296\tC:\\a.exe"),
            format!("{h}\nE\t10\t"),
            format!("{h}\nE\t10\tC:\\bad\x01.exe"),
            format!("{h}\nE\t10\tC:\\bad\r.exe"),
            format!("{h}\nE\t10\tC:\\a.exe\nE\t10\tc:\\A.EXE"),
            format!("{h}\n{full}\textra"),
            format!("{h}\nB\t10\t10\t100"),
            format!("{h}\nB\t10\t10\t100\t4008000000000000"),
            format!("{h}\nB\t-1\t10\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t+1\t10\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t4294967296\t10\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t-1\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t11\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t3\t100\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t0\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t18446744073709551616\t4008000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t400800000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t400800000000000g\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t8000000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\tbff0000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t7ff8000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t7ff0000000000000\tC:\\a.exe"),
            format!("{h}\nB\t10\t10\t100\t4008000000000000\t"),
            format!("{h}\nB\t10\t10\t100\t4008000000000000\tC:\\bad\x01.exe"),
            format!("{h}\n{full}\nB\t10\t10\t100\t4008000000000000\tc:\\A.EXE"),
            format!("{h}\nB\t0\t10\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\tx\t9\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\t1\t9\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t11\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t3\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t10\t100\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t9\t0\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t9\t18446744073709551616\t4008000000000000"),
            format!("{h}\n{full}\nB\t0\t9\t100\t400800000000000"),
            format!("{h}\n{full}\nB\t0\t9\t100\t8000000000000000"),
            format!("{h}\n{full}\nB\t0\t9\t100\t7ff8000000000000"),
            format!("{h}\n{full}\nB\t0\t9\t100\t7ff0000000000000"),
            format!("{h}\nD\t1"),
            format!("{h}\nD\t1\tC:\\a.exe\textra"),
            format!("{h}\nD\t-1\tC:\\a.exe"),
            format!("{h}\nD\t1\tC:\\bad\x01.exe"),
            format!("{h}\nD\t1\tC:\\a.exe\nD\t2\tc:\\A.EXE"),
        ];
        for text in bad {
            assert_eq!(Advisor::parse(&text), None, "expected None for {text:?}");
        }
    }

    #[test]
    fn parse_bounds_entries_dismissals_paths_and_input() {
        let mut sixty_four = String::from("saqr-advisor 1");
        for i in 0..64 {
            sixty_four.push_str(&format!("\nE\t10\tC:\\a{}.exe", i));
        }
        assert!(Advisor::parse(&sixty_four).is_some());
        sixty_four.push_str("\nE\t10\tC:\\overflow.exe");
        assert_eq!(Advisor::parse(&sixty_four), None);

        let mut dismissals = String::from("saqr-advisor 1");
        for i in 0..64 {
            dismissals.push_str(&format!("\nD\t1\tC:\\d{}.exe", i));
        }
        assert!(Advisor::parse(&dismissals).is_some());
        dismissals.push_str("\nD\t1\tC:\\overflow.exe");
        assert_eq!(Advisor::parse(&dismissals), None);

        let exact_path = format!("C:\\{}.exe", "a".repeat(1024 - 7));
        assert_eq!(exact_path.chars().count(), 1024);
        let exact_line = format!("saqr-advisor 1\nE\t1\t{exact_path}");
        assert!(Advisor::parse(&exact_line).is_some());
        let long_path = format!("C:\\{}.exe", "a".repeat(1024 - 6));
        let long_line = format!("saqr-advisor 1\nE\t1\t{long_path}");
        assert_eq!(Advisor::parse(&long_line), None);

        let mut huge = String::from("saqr-advisor 1\n");
        for i in 0..64 {
            let path = format!("C:\\{}{:03}.exe", "a".repeat(1014), i);
            assert_eq!(path.chars().count(), 1024);
            huge.push_str(&format!("E\t1\t{path}\n"));
        }
        assert!(huge.len() > MAX_INPUT_BYTES);
        assert_eq!(Advisor::parse(&huge), None);

        let mut too_many_buckets = String::from("saqr-advisor 1");
        for i in 0..64 {
            let path = format!("C:\\a{}.exe", i);
            too_many_buckets.push_str(&format!("\nB\t10\t4\t1000\t3ff0000000000000\t{path}"));
            for day in 5..=10 {
                too_many_buckets.push_str(&format!("\nB\t{i}\t{day}\t1000\t3ff0000000000000"));
            }
        }
        let full = too_many_buckets.clone();
        assert!(Advisor::parse(&full).is_some());
        too_many_buckets.push_str("\nB\t0\t4\t1000\t3ff0000000000000");
        assert_eq!(Advisor::parse(&too_many_buckets), None);
        // Padding a parseable state with trailing spaces breaks the header.
        assert_eq!(
            Advisor::parse(&format!("saqr-advisor 1{}", " ".repeat(MAX_INPUT_BYTES))),
            None
        );
    }

    #[test]
    fn parse_sorts_buckets_and_accepts_valid_hex() {
        let a = "saqr-advisor 1\nB\t10\t9\t1000\t4008000000000000\tC:\\a.exe\nB\t0\t10\t2000\t4000000000000000";
        let b = "saqr-advisor 1\nB\t10\t10\t2000\t4000000000000000\tC:\\a.exe\nB\t0\t9\t1000\t4008000000000000";
        let pa = Advisor::parse(a).expect("a");
        let pb = Advisor::parse(b).expect("b");
        assert_eq!(pa, pb);
        assert_eq!(pa.encode(), pb.encode());
        let entry = &pa.entries["c:\\a.exe"];
        assert_eq!(entry.buckets.len(), 2);
        assert_eq!(entry.buckets[0].day, 9);
        assert_eq!(entry.buckets[0].core_ms, 3.0);
        assert_eq!(entry.buckets[1].day, 10);
        assert_eq!(entry.buckets[1].core_ms, 2.0);
    }

    #[test]
    fn encoded_line_count_stays_within_bounds_in_worst_case() {
        let mut text = String::from("saqr-advisor 1");
        for i in 0..64 {
            text.push_str(&format!(
                "\nB\t10\t4\t1000\t3ff0000000000000\tC:\\a{}.exe",
                i
            ));
            for day in 5..=10 {
                text.push_str(&format!("\nB\t{i}\t{day}\t1000\t3ff0000000000000"));
            }
        }
        for i in 0..64 {
            text.push_str(&format!("\nD\t1\tC:\\d{}.exe", i));
        }
        let adv = Advisor::parse(&text).expect("worst-case state parses");
        let encoded = adv.encode();
        assert!(encoded.lines().count() <= 1 + 64 * 7 + 64);
        assert!(!encoded.contains("\nE\t"));
        let round = Advisor::parse(&encoded).expect("roundtrip");
        assert_eq!(round, adv);
    }

    #[test]
    fn overflow_and_extreme_values_do_not_panic() {
        let path = "C:\\Tools\\java.exe";
        let mut adv = Advisor::default();
        let mut now = 0;
        feed(&mut adv, path, 1.0, u32::MAX - 1, 60, &mut now);
        feed(&mut adv, path, 1.0, u32::MAX, 60, &mut now);
        assert_eq!(adv.suggestions(u32::MAX).len(), 1);
        adv.dismiss(path, u32::MAX);
        assert!(adv.suggestions(u32::MAX).is_empty());
        assert!(adv.suggestions(u32::MAX - 29).is_empty());
        assert_eq!(Advisor::parse(&adv.encode()), Some(adv.clone()));

        let mut extreme = Advisor::default();
        extreme.observe(u64::MAX, u32::MAX, true, &[sample(path, 3.0)]);
        extreme.observe(u64::MAX, u32::MAX, true, &[sample(path, 3.0)]);
        extreme.observe(0, u32::MAX, true, &[sample(path, 3.0)]);
        extreme.observe(1000, u32::MAX, true, &[sample(path, 3.0)]);
        assert_eq!(total_ms(&extreme, path), 1000);
        let _ = extreme.suggestions(0);
        let _ = extreme.suggestions(u32::MAX);
        assert_eq!(Advisor::parse(&extreme.encode()), Some(extreme));
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    #[test]
    fn fuzz_parse_mutations_and_random_text() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let base = rich_advisor().encode();
        let alphabet: &[u8] =
            b"saqr-advisor 1EBD\t\n\r\x00\x01\x7f0123456789abcdefABCDEF-\\:.C xyz/";
        for _ in 0..4000 {
            let mut text: Vec<u8> = base.as_bytes().to_vec();
            let mutations = 1 + rng.below(4);
            for _ in 0..mutations {
                match rng.below(4) {
                    0 if !text.is_empty() => {
                        let i = rng.below(text.len());
                        text[i] = alphabet[rng.below(alphabet.len())];
                    }
                    1 => {
                        let i = rng.below(text.len() + 1);
                        text.insert(i, alphabet[rng.below(alphabet.len())]);
                    }
                    2 if !text.is_empty() => {
                        let i = rng.below(text.len());
                        text.remove(i);
                    }
                    _ => {
                        let len = rng.below(200);
                        text.clear();
                        text.extend_from_slice(b"saqr-advisor 1\n");
                        for _ in 0..len {
                            text.push(alphabet[rng.below(alphabet.len())]);
                        }
                    }
                }
            }
            if let Ok(s) = std::str::from_utf8(&text)
                && let Some(adv) = Advisor::parse(s)
            {
                let enc = adv.encode();
                assert!(enc.len() <= MAX_INPUT_BYTES);
                assert_eq!(Advisor::parse(&enc), Some(adv));
            }
        }
        for _ in 0..2000 {
            let len = rng.below(300);
            let mut bytes = Vec::with_capacity(len + 16);
            bytes.extend_from_slice(b"saqr-advisor 1\n");
            for _ in 0..len {
                bytes.push(alphabet[rng.below(alphabet.len())]);
            }
            if let Ok(s) = std::str::from_utf8(&bytes)
                && let Some(adv) = Advisor::parse(s)
            {
                let enc = adv.encode();
                assert!(enc.len() <= MAX_INPUT_BYTES);
                assert_eq!(Advisor::parse(&enc), Some(adv));
            }
        }
    }

    #[test]
    fn fuzz_observe_invariants() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let paths: Vec<String> = (0..90)
            .map(|i| format!("C:\\Apps\\p{:02}.exe", i))
            .collect();
        let cores_choices = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -3.0,
            0.0,
            0.1,
            0.49,
            0.5,
            0.75,
            1.0,
            3.0,
            1024.0,
            5000.0,
        ];
        let mut adv = Advisor::default();
        let mut now = 0u64;
        let mut day = 100u32;
        let mut saw_suggestion = false;
        for step in 0..5000 {
            if rng.below(60) == 0 {
                now = now.saturating_sub(1 + rng.below(500) as u64);
            } else {
                let advance = match rng.below(20) {
                    0 => 0,
                    1 => 3001 + rng.below(2000) as u64,
                    _ => 1 + rng.below(2500) as u64,
                };
                now = now.saturating_add(advance);
            }
            match rng.below(200) {
                0 => day = day.saturating_sub(rng.below(3) as u32),
                1 => day = day.saturating_add(1 + rng.below(2) as u32),
                _ => {}
            }
            let contended = rng.below(12) != 0;
            let count = rng.below(24);
            let mut owned: Vec<String> = Vec::with_capacity(count);
            for _ in 0..count {
                let kind = rng.below(20);
                let path = if kind == 0 {
                    String::new()
                } else if kind == 1 {
                    format!("C:\\Apps\\bad\x01p{}.exe", rng.below(5))
                } else if kind == 2 {
                    format!("C:\\Apps\\{}.exe", "a".repeat(1030))
                } else if kind == 3 {
                    format!("C:\\Apps\\P{:02}.EXE", rng.below(90))
                } else if rng.below(2) == 0 {
                    paths[rng.below(4)].clone()
                } else {
                    paths[rng.below(paths.len())].clone()
                };
                owned.push(path);
            }
            let samples: Vec<Sample> = owned
                .iter()
                .map(|path| Sample {
                    path: path.as_str(),
                    cores: cores_choices[rng.below(cores_choices.len())],
                    in_use: rng.below(12) == 0,
                    approved: rng.below(20) == 0,
                })
                .collect();
            adv.observe(now, day, contended, &samples);
            if rng.below(15) == 0 {
                let p = &paths[rng.below(paths.len())];
                adv.dismiss(p, day);
            }
            if rng.below(40) == 0 {
                let p = &paths[rng.below(paths.len())];
                adv.forget(p);
            }
            assert!(adv.entries.len() <= MAX_TRACKED);
            assert!(adv.dismissals.len() <= MAX_DISMISSALS);
            assert!(adv.dismissals.keys().all(|k| k == &k.to_lowercase()));
            for (key, entry) in &adv.entries {
                assert_eq!(key, &entry.path.to_lowercase());
                assert!(valid_path(&entry.path));
                assert!(entry.buckets.len() <= WINDOW_DAYS as usize);
                assert!(entry.buckets.windows(2).all(|w| w[0].day < w[1].day));
                for b in &entry.buckets {
                    assert!(b.ms > 0);
                    assert!(b.core_ms.is_finite() && b.core_ms >= 0.0);
                    assert!(in_window(entry.last_seen_day, b.day));
                }
            }
            if step % 50 == 0 {
                let suggested = adv.suggestions(day);
                saw_suggestion |= !suggested.is_empty();
                assert!(suggested.len() <= MAX_SUGGESTIONS);
                assert!(suggested.iter().all(|s| !excluded(&s.path)));
                assert!(suggested.iter().all(|s| s.seconds >= 120 && s.days >= 1));
                let core_of = |path: &str| -> f64 {
                    adv.entries[&path.to_lowercase()]
                        .buckets
                        .iter()
                        .filter(|b| in_window(day, b.day))
                        .map(|b| b.core_ms)
                        .sum()
                };
                for w in suggested.windows(2) {
                    let ca = core_of(&w[0].path);
                    let cb = core_of(&w[1].path);
                    assert!(ca > cb || (ca == cb && w[0].path < w[1].path));
                }
                let text = adv.encode();
                assert_eq!(Advisor::parse(&text), Some(adv.clone()));
                let parsed = Advisor::parse(&text).unwrap();
                assert_eq!(parsed.suggestions(day), suggested);
                assert_eq!(parsed.encode(), text);
            }
        }
        let text = adv.encode();
        assert_eq!(Advisor::parse(&text), Some(adv.clone()));
        assert!(saw_suggestion);
    }

    #[test]
    fn fuzz_suggestions_are_never_excluded_or_duplicated() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF0);
        let mut adv = Advisor::default();
        let mut now = 0;
        let candidates = [
            "C:\\Tools\\rustc.exe",
            "C:\\Tools\\java.exe",
            "C:\\Tools\\discord.exe",
        ];
        for step in 0..400 {
            now += 1000;
            let day = 100 + step / 100;
            let cores = 0.5 + (rng.below(5) as f64) * 0.5;
            adv.observe(
                now,
                day,
                true,
                &[sample(candidates[(step % 3) as usize], cores)],
            );
            let suggested = adv.suggestions(day);
            assert!(suggested.len() <= 3);
            assert!(suggested.iter().all(|s| !excluded(&s.path)));
            for (i, a) in suggested.iter().enumerate() {
                for b in &suggested[i + 1..] {
                    assert_ne!(a.path, b.path);
                }
            }
        }
        assert!(adv.suggestions(103).iter().any(|s| s.name == "rustc"));
        assert!(adv.suggestions(103).iter().all(|s| s.name != "discord"));
    }

    #[test]
    fn timing_observe_400_samples_100k() {
        let paths: Vec<String> = (0..400)
            .map(|i| format!("C:\\Bench\\App{:03}.exe", i))
            .collect();
        let cores: Vec<f64> = (0..400).map(|i| (i % 8) as f64 * 0.25).collect();
        let samples: Vec<Sample> = paths
            .iter()
            .zip(&cores)
            .map(|(p, &c)| Sample {
                path: p.as_str(),
                cores: c,
                in_use: false,
                approved: false,
            })
            .collect();

        let mut adv = Advisor::default();
        let mut now = 0u64;
        adv.observe(now, 100, true, &samples);
        let start = Instant::now();
        for i in 0..100_000u64 {
            now = now.wrapping_add(1000);
            adv.observe(now, 100 + (i / 86_400) as u32, true, &samples);
        }
        let contended_time = start.elapsed();
        println!("observe contended: 400 samples x 100000 = {contended_time:?}");
        assert!(adv.suggestions(100).len() <= 3);

        let mut quiet = Advisor::default();
        let mut now = 0u64;
        let start = Instant::now();
        for i in 0..100_000u64 {
            now = now.wrapping_add(1000);
            quiet.observe(now, 100 + (i / 86_400) as u32, false, &samples);
        }
        let quiet_time = start.elapsed();
        println!("observe uncontended: 400 samples x 100000 = {quiet_time:?}");
        assert!(quiet_time < Duration::from_secs(1));
        assert!(quiet.suggestions(100).is_empty());
    }
}
