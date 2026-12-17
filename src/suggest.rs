//! Suggests busy background programs the user could allow SAQR to slow down. Never acts alone.
use saqr::{
    advisor::{Advisor, Sample, excluded},
    files,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FILE: &str = "saqr-suggestions.txt";
const SAVE: Duration = Duration::from_secs(300);

pub struct Suggest {
    dir: PathBuf,
    advisor: Advisor,
    started: Instant,
    saved: Instant,
    unreadable: bool,
}
fn day() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    (secs / 86400) as u32
}
fn token(path: &str) -> u128 {
    path.to_lowercase()
        .bytes()
        .fold(0x6c62272e07bb014262b821756295c58d, |h: u128, b| {
            (h ^ u128::from(b)).wrapping_mul(0x0000000001000000000000000000013b)
        })
}
/// The file's current text and the text with `line` added, or `None` when it is already there.
fn with_line(path: &Path, line: &str) -> io::Result<Option<(String, String)>> {
    let old = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if old
        .lines()
        .any(|l| l.trim_start_matches('\u{feff}').eq_ignore_ascii_case(line))
    {
        return Ok(None);
    }
    let mut new = old.clone();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(line);
    new.push('\n');
    Ok(Some((old, new)))
}
/// Adds `line` to every file or to none of them.
fn add_everywhere(files: &[PathBuf], line: &str) -> io::Result<()> {
    let mut plans = Vec::new();
    for f in files {
        if let Some(texts) = with_line(f, line)? {
            plans.push((f, texts));
        }
    }
    for (i, (f, (_, new))) in plans.iter().enumerate() {
        if let Err(e) = files::replace(f, new.as_bytes(), true) {
            for (done, (old, _)) in &plans[..i] {
                let _ = files::replace(done, old.as_bytes(), true);
            }
            return Err(e);
        }
    }
    Ok(())
}
impl Suggest {
    pub fn new(dir: &Path) -> Self {
        let text = fs::read_to_string(dir.join(FILE));
        let missing = matches!(&text, Err(e) if e.kind() == io::ErrorKind::NotFound);
        let advisor = text.ok().and_then(|t| Advisor::parse(&t));
        Self {
            dir: dir.into(),
            unreadable: advisor.is_none() && !missing,
            advisor: advisor.unwrap_or_default(),
            started: Instant::now(),
            saved: Instant::now(),
        }
    }
    pub fn observe(&mut self, contended: bool, samples: &[Sample]) {
        let ms = self.started.elapsed().as_millis() as u64;
        self.advisor.observe(ms, day(), contended, samples);
        if contended && self.saved.elapsed() >= SAVE {
            self.save();
        }
    }
    pub fn save(&mut self) {
        self.saved = Instant::now();
        if !self.unreadable {
            let _ = files::replace(
                &self.dir.join(FILE),
                self.advisor.encode().as_bytes(),
                false,
            );
        }
    }
    /// Allow a program that is still being suggested. Returns its path and a note for the log.
    pub fn allow(&mut self, id: u128, game: impl Fn(&str) -> bool) -> (Option<String>, String) {
        let Some(item) = self.find(id) else {
            return (None, "Suggestion expired".into());
        };
        if game(&item.path) {
            self.advisor.dismiss(&item.path, day());
            self.save();
            return (None, format!("{} is a game, never slowed", item.name));
        }
        let lists = ["desktop.txt", "workers.txt"].map(|f| self.dir.join(f));
        if excluded(&item.path) || add_everywhere(&lists, &item.path).is_err() {
            return (None, format!("Could not save {}", item.name));
        }
        self.advisor.forget(&item.path);
        self.save();
        let note = format!("{} can be slowed when your PC is busy", item.name);
        (Some(item.path), note)
    }
    pub fn dismiss(&mut self, id: u128) -> String {
        let Some(item) = self.find(id) else {
            return "Suggestion expired".into();
        };
        self.advisor.dismiss(&item.path, day());
        self.save();
        format!("{} skipped for 30 days", item.name)
    }
    fn find(&self, id: u128) -> Option<saqr::advisor::Suggestion> {
        self.advisor
            .suggestions(day())
            .into_iter()
            .find(|s| token(&s.path) == id)
    }
    pub fn publish(&self, out: &mut String) {
        for s in self.advisor.suggestions(day()) {
            let name = s.name.replace(['\t', '\r', '\n'], " ");
            out.push_str(&format!(
                "R\t{}\t{name}\t{}\t{:.1}\t{}\n",
                token(&s.path),
                s.seconds,
                s.cores,
                s.days
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_current_suggestion_can_be_allowed_and_lists_keep_their_lines() {
        let dir = std::env::temp_dir().join(format!("saqr-suggest-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("workers.txt"), "\u{feff}C:\\a\\node.exe").unwrap();
        let path = r"C:\Tools\rustc.exe";
        let mut s = Suggest::new(&dir);
        let today = day();
        for i in 0..700u64 {
            let sample = Sample {
                path,
                cores: 3.,
                in_use: false,
                approved: false,
            };
            s.advisor.observe(i * 1000, today, true, &[sample]);
        }
        assert!(s.allow(5, |_| false).0.is_none());
        let mut out = String::new();
        s.publish(&mut out);
        let id: u128 = out.split('\t').nth(1).unwrap().parse().unwrap();
        assert!(out.contains("\trustc\t"));
        assert_eq!(s.allow(id, |_| false).0.as_deref(), Some(path));
        assert!(s.allow(id, |_| false).0.is_none());
        let saved = fs::read_to_string(dir.join("workers.txt")).unwrap();
        assert_eq!(saved, format!("\u{feff}C:\\a\\node.exe\n{path}\n"));
        assert_eq!(
            fs::read_to_string(dir.join("desktop.txt")).unwrap(),
            format!("{path}\n")
        );
        fs::write(dir.join(FILE), "someone else's file").unwrap();
        Suggest::new(&dir).save();
        assert_eq!(
            fs::read_to_string(dir.join(FILE)).unwrap(),
            "someone else's file"
        );
        fs::remove_dir_all(dir).unwrap();
    }
    fn busy(dir: &Path, path: &'static str) -> (Suggest, u128) {
        fs::create_dir(dir).unwrap();
        let mut s = Suggest::new(dir);
        for i in 0..700u64 {
            let sample = Sample {
                path,
                cores: 3.,
                in_use: false,
                approved: false,
            };
            s.advisor.observe(i * 1000, day(), true, &[sample]);
        }
        let mut out = String::new();
        s.publish(&mut out);
        let id = out.split('\t').nth(1).unwrap().parse().unwrap();
        (s, id)
    }
    #[test]
    fn a_game_is_never_approved_and_stops_being_suggested() {
        let dir = std::env::temp_dir().join(format!("saqr-suggest-game-{}", std::process::id()));
        let (mut s, id) = busy(&dir, r"C:\Games\Wuwa\Client-Win64-Shipping.exe");
        let (path, note) = s.allow(id, |_| true);
        assert!(path.is_none() && note.contains("never slowed"), "{note}");
        assert!(!dir.join("workers.txt").exists() && !dir.join("desktop.txt").exists());
        let mut out = String::new();
        s.publish(&mut out);
        assert!(out.is_empty(), "{out}");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_failed_save_leaves_both_lists_as_they_were() {
        let dir = std::env::temp_dir().join(format!("saqr-suggest-fail-{}", std::process::id()));
        let (mut s, id) = busy(&dir, r"C:\Tools\rustc.exe");
        fs::write(dir.join("desktop.txt"), "C:\\a\\code.exe\n").unwrap();
        let workers = dir.join("workers.txt");
        fs::write(&workers, "").unwrap();
        let mut locked = fs::metadata(&workers).unwrap().permissions();
        locked.set_readonly(true);
        fs::set_permissions(&workers, locked.clone()).unwrap();
        assert!(s.allow(id, |_| false).0.is_none());
        assert_eq!(
            fs::read_to_string(dir.join("desktop.txt")).unwrap(),
            "C:\\a\\code.exe\n"
        );
        #[allow(clippy::permissions_set_readonly_false)]
        locked.set_readonly(false);
        fs::set_permissions(&workers, locked).unwrap();
        assert_eq!(
            s.allow(id, |_| false).0.as_deref(),
            Some(r"C:\Tools\rustc.exe")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
