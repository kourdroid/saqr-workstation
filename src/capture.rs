//! Timed diagnostics are manual. Game frame sessions start only on a configured path.
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command},
    time::{Duration, Instant},
};
#[derive(Default)]
pub struct Capture {
    deadline: Option<Instant>,
    child: Option<Child>,
    failed: bool,
    disabled: bool,
    preference: std::path::PathBuf,
    game: Option<u32>,
    retry: Option<Instant>,
}
impl Capture {
    pub fn new(dir: &std::path::Path) -> Self {
        let preference = dir.join("game-recording.txt");
        Self {
            disabled: std::fs::read_to_string(&preference).is_ok_and(|s| s.trim() == "off"),
            preference,
            ..Self::default()
        }
    }
    pub fn frames_enabled(&self) -> bool {
        !self.disabled
    }
    pub fn recorder_id(&self) -> u32 {
        self.child
            .as_ref()
            .filter(|_| self.recording())
            .map_or(0, Child::id)
    }
    pub fn recording(&self) -> bool {
        self.game.is_some()
    }
    pub fn set_frames(&mut self, enabled: bool) {
        if std::fs::write(&self.preference, if enabled { "on" } else { "off" }).is_err() {
            self.failed = true;
            if enabled {
                return;
            }
        }
        self.disabled = !enabled;
        if !enabled {
            self.stop_game();
        }
        self.retry = None;
    }
    fn stop_game(&mut self) {
        if self.game.is_some()
            && let Some(child) = self.child.as_mut()
        {
            child.stdin.take();
        }
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn running(&self) -> bool {
        self.child.is_some()
    }
    pub fn label(&self) -> &'static str {
        if self.running() {
            "SAQR Lab recording..."
        } else if self.deadline.is_some() {
            "Cancel pending game sample"
        } else if self.failed {
            "Lab failed | Record on next game focus"
        } else {
            "Record 60s on next game focus"
        }
    }
    pub fn toggle(&mut self) {
        if !self.running() {
            self.deadline = if self.deadline.is_some() {
                None
            } else {
                Some(Instant::now() + Duration::from_secs(300))
            };
            self.failed = false;
        }
    }
    pub fn heat(&mut self) {
        if !self.running() && !self.armed() {
            self.launch(&["sensors", "30"]);
        }
    }
    pub fn memory(&mut self) {
        if !self.running() && self.deadline.is_none() {
            self.launch(&["memory", "30"]);
        }
    }
    pub fn armed(&self) -> bool {
        self.deadline.is_some()
    }
    pub fn refresh(&mut self, pid: u32, matched: bool, enabled: bool) {
        if !enabled || (matched && self.game.is_some_and(|id| id != pid)) {
            self.stop_game();
        }
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return,
                Ok(Some(status)) => self.failed = !status.success(),
                Err(_) => self.failed = true,
            }
            if self.game.take().is_some() && self.failed {
                self.retry = Some(Instant::now() + Duration::from_secs(60));
            }
            self.child = None;
        }
        let Some(until) = self.deadline else {
            if matched
                && pid != 0
                && enabled
                && !self.disabled
                && self.retry.is_none_or(|t| Instant::now() >= t)
            {
                self.launch(&["game", &pid.to_string()]);
                if self.running() {
                    self.game = Some(pid);
                } else {
                    self.retry = Some(Instant::now() + Duration::from_secs(60));
                }
            }
            return;
        };
        if Instant::now() >= until {
            self.deadline = None;
            return;
        }
        if !matched || pid == 0 {
            return;
        }
        self.deadline = None;
        self.launch(&["capture", &pid.to_string(), "60"]);
    }
    fn launch(&mut self, args: &[&str]) {
        self.failed = false;
        let result = std::env::current_exe().and_then(|exe| {
            Command::new(exe.with_file_name("saqr-lab.exe"))
                .creation_flags(0x08000000)
                .stdin(std::process::Stdio::piped())
                .args(args)
                .spawn()
        });
        match result {
            Ok(child) => self.child = Some(child),
            Err(_) => self.failed = true,
        }
    }
}
#[test]
fn arming_cancel_and_timeout() {
    let mut c = Capture::default();
    c.toggle();
    c.refresh(123, false, true);
    c.refresh(0, true, true);
    assert!(c.deadline.is_some());
    c.toggle();
    assert!(c.deadline.is_none());
    c.deadline = Some(Instant::now());
    c.refresh(12, true, true);
    assert!(!c.running() && c.deadline.is_none() && !c.failed);
}

#[test]
fn remembers_recording_preference_and_honors_work_mode() {
    let dir = std::env::temp_dir().join(format!("saqr-setting-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut c = Capture::new(&dir);
    assert!(c.frames_enabled());
    c.refresh(47, true, false);
    assert!(!c.running() && !c.failed());
    c.set_frames(false);
    let mut c = Capture::new(&dir);
    c.refresh(47, true, true);
    assert!(!c.frames_enabled() && !c.failed() && !c.running());
    c.set_frames(true);
    assert!(Capture::new(&dir).frames_enabled());
    std::fs::remove_file(c.preference).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
