use saqr::{
    health::Memory,
    review::{self, Trigger},
};
use std::{
    thread::JoinHandle,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

fn token(item: &review::Idle) -> u128 {
    (u128::from(item.born) << 32) | u128::from(item.pid)
}
pub struct Check {
    offer: Option<(Instant, review::Idle)>,
    outcome: Option<String>,
    last_trim: Option<Instant>,
    critical: bool,
    last_critical: Option<Instant>,
    history: review::History,
    forecast: saqr::forecast::Forecast,
    trigger: Trigger,
    total: usize,
    task: Option<(Instant, JoinHandle<std::io::Result<review::Report>>)>,
    latest: String,
    pub event: Option<String>,
}
impl Check {
    pub fn new() -> Self {
        let mut info = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe {
            GlobalMemoryStatusEx(&mut info);
        }
        Self {
            offer: None,
            outcome: None,
            last_trim: None,
            critical: false,
            last_critical: None,
            forecast: Default::default(),
            history: Default::default(),
            trigger: Trigger::default(),
            total: (info.ullTotalPhys >> 20) as usize,
            task: None,
            latest: String::new(),
            event: None,
        }
    }
    pub fn running(&self) -> bool {
        self.task.is_some()
    }
    pub fn update(
        &mut self,
        memory: Option<Memory>,
        automatic: bool,
        manual: bool,
        policy: &crate::policy::Policy,
        request: Option<u128>,
        defer: bool,
    ) {
        self.event = None;
        let now = Instant::now();
        if !automatic
            || self
                .offer
                .as_ref()
                .is_some_and(|(at, _)| at.elapsed().as_secs() >= 60)
        {
            self.offer = None;
        }
        if let Some(request) = request {
            let note = match self.offer.take() {
                Some((_, item)) if request == token(&item) && automatic && !manual => {
                    self.last_trim = Some(now);
                    policy.trim(&item)
                }
                _ => "I skipped the trim because the check expired or changed. Run a fresh check."
                    .into(),
            };
            self.event = Some(note.clone());
            self.outcome = Some(note);
        }
        if self
            .task
            .as_ref()
            .is_some_and(|(_, task)| task.is_finished())
        {
            let (_, task) = self.task.take().unwrap();
            let end = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if let Ok(Ok(mut report)) = task.join() {
                self.history.remember(&mut report);
                if automatic
                    && self
                        .last_trim
                        .is_none_or(|at| at.elapsed().as_secs() >= 600)
                {
                    self.offer = report
                        .idle
                        .into_iter()
                        .find(|item| policy.accepts_idle(item))
                        .map(|item| (now, item));
                }
                let free = report.available.map(|n| n.to_string()).unwrap_or_default();
                self.latest = format!("V\t{end}\t{free}\t{}\n", report.notes.join("|"));
                self.event = Some(report.notes[0].clone());
            } else {
                self.failed(end);
            }
        }
        self.forecast
            .observe(now, if automatic { memory } else { None });
        let forecast = self.forecast.risk.is_some() && self.trigger.ready(now);
        // A sharp decline can justify rechecking sooner. Never loop on a sustained low reading.
        let severe = memory.is_some_and(|m| m.available_mib < 2048 || m.percent() >= 95.);
        if let Some(m) = memory
            && m.available_mib >= 3072
            && m.percent() < 92.
        {
            self.critical = false;
        }
        let urgent = automatic
            && severe
            && !self.critical
            && self.trigger.urgent(now)
            && self
                .last_critical
                .is_none_or(|at| at.elapsed().as_secs() >= 600);
        let tight = memory.is_some_and(|m| m.under_pressure() || m.available_mib <= self.total / 5);
        let due = self.trigger.observe(now, automatic && tight);
        if !self.running() && (manual || urgent || (!defer && (due || forecast))) {
            self.offer = None;
            if severe {
                self.critical = true;
                self.last_critical = Some(now);
            }
            self.trigger.started(now);
            match std::thread::Builder::new()
                .name("memory-check".into())
                .spawn(review::run)
            {
                Ok(task) => {
                    self.task = Some((now, task));
                    self.event = Some(
                        if manual {
                            "You started a 30-second memory check."
                        } else if urgent {
                            "Memory dropped close to the limit. I started another check early."
                        } else if forecast {
                            "Memory use rose quickly. I started checking which apps grew."
                        } else {
                            "Memory stayed tight for 15 seconds. I started a 30-second check."
                        }
                        .into(),
                    );
                }
                Err(_) => self.failed(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                ),
            }
        }
    }
    fn failed(&mut self, end: u64) {
        let message = "I couldn’t finish the memory check. Keep the laptop awake and try again.";
        self.latest = format!("V\t{end}\t\t{message}\n");
        self.event = Some(message.into());
    }
    pub fn publish(&self, status: &mut String) {
        if let Some(message) = self.forecast.risk {
            status.push_str(&format!("Y\t{message}\n"));
        }
        if let Some((_, item)) = &self.offer {
            status.push_str(&format!(
                "L\t{}\t{} (PID {})\t{}\n",
                token(item),
                review::display(&item.name),
                item.pid,
                item.bytes >> 20
            ));
        }
        if let Some(note) = &self.outcome {
            status.push_str(&format!("U\t{note}\n"));
        }
        status.push_str(&self.latest);
        if let Some((t, _)) = &self.task {
            status.push_str(&format!("Q\t{}\n", t.elapsed().as_secs()));
        }
    }
}
