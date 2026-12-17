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
fn add_line(path: &Path, line: &str) -> io::Result<()> {
    let mut text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if text
        .lines()
        .any(|l| l.trim_start_matches('\u{feff}').eq_ignore_ascii_case(line))
    {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    files::replace(path, text.as_bytes(), true)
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
    pub fn allow(&mut self, id: u128) -> (Option<String>, String) {
        let Some(item) = self.find(id) else {
            return (None, "Suggestion expired".into());
        };
        if excluded(&item.path)
            || ["workers.txt", "desktop.txt"]
                .iter()
                .any(|f| add_line(&self.dir.join(f), &item.path).is_err())
        {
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
        assert!(s.allow(5).0.is_none());
        let mut out = String::new();
        s.publish(&mut out);
        let id: u128 = out.split('\t').nth(1).unwrap().parse().unwrap();
        assert!(out.contains("\trustc\t"));
        assert_eq!(s.allow(id).0.as_deref(), Some(path));
        assert!(s.allow(id).0.is_none());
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
}
