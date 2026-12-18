#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Front {
    #[default]
    None,
    Game,
    Development,
    Build,
    Creative,
    Vm,
    Browser,
    Terminal,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Situation {
    #[default]
    Unknown,
    Gaming,
    Developing,
    Creating,
    Desktop,
    Reading,
    Away,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Reading {
    pub now_ms: u64,
    pub front: Front,
    pub front_id: u32,
    pub cpu: Option<f64>,
    pub front_cores: Option<f64>,
    pub input_idle_ms: Option<u64>,
    pub lowered: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    pub enter_cpu: f64,
    pub leave_cpu: f64,
    pub enter_cores: f64,
    pub leave_cores: f64,
    pub enter_streak: u8,
    pub leave_streak: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    pub situation: Situation,
    pub tuning: Option<Tuning>,
    pub reason: &'static str,
}

const GAP_MS: u64 = 5_000;
const AWAY_IDLE_MS: u64 = 300_000;
const READING_IDLE_MS: u64 = 20_000;
const READING_MS: u64 = 10_000;
const READING_CORES: f64 = 0.15;
const RESULT_FROM_MS: u64 = 2_000;
const RESULT_TO_MS: u64 = 8_000;
const RESULT_MIN_SAMPLES: u64 = 3;
const DECAY_MS: u64 = 30 * 60 * 1_000;
const MAX_LEVEL: u8 = 4;
const NOT_HELPED_LIMIT: u8 = 3;
const REST_MS: u64 = 120_000;
const MAX_REST_DOUBLINGS: u8 = 3;
const CPU_CEILING: f64 = 95.0;
const LEAVE_CPU_GAP: f64 = 15.0;
const LEVEL_CPU_STEP: f64 = 5.0;
const MIN_HELP_GAIN: f64 = 0.10;
const MIN_JUDGED_CORES: f64 = 0.25;
const HELP_GAIN_FRACTION: f64 = 0.10;
const HIST_LEN: usize = 3;
const SLOTS: usize = 4;

const BASES: [Tuning; SLOTS] = [
    Tuning {
        enter_cpu: 60.0,
        leave_cpu: 45.0,
        enter_cores: 0.25,
        leave_cores: 0.10,
        enter_streak: 2,
        leave_streak: 4,
    },
    Tuning {
        enter_cpu: 75.0,
        leave_cpu: 60.0,
        enter_cores: 0.50,
        leave_cores: 0.20,
        enter_streak: 3,
        leave_streak: 2,
    },
    Tuning {
        enter_cpu: 75.0,
        leave_cpu: 60.0,
        enter_cores: 0.50,
        leave_cores: 0.20,
        enter_streak: 3,
        leave_streak: 2,
    },
    Tuning {
        enter_cpu: 85.0,
        leave_cpu: 70.0,
        enter_cores: 0.50,
        leave_cores: 0.20,
        enter_streak: 3,
        leave_streak: 2,
    },
];

struct Reasons {
    normal: &'static str,
    backed_off: &'static str,
    missing: &'static str,
    missing_backed_off: &'static str,
    resting: &'static str,
}

const TUNED_REASONS: [Reasons; SLOTS] = [
    Reasons {
        normal: "You're gaming. I'll act early to protect your frames.",
        backed_off: "You're gaming. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        missing: "You're gaming, but a reading is missing, so I'm holding off for now.",
        missing_backed_off: "You're gaming, but a reading is missing. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        resting: "You're gaming. Slowing background work didn't help, so it runs at full speed for now.",
    },
    Reasons {
        normal: "You're developing. I'll step in when background work gets in your way.",
        backed_off: "You're developing. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        missing: "You're developing, but a reading is missing, so I'm holding off for now.",
        missing_backed_off: "You're developing, but a reading is missing. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        resting: "You're developing. Slowing background work didn't help, so it runs at full speed for now.",
    },
    Reasons {
        normal: "You're creating. I'll step in when background work gets in your way.",
        backed_off: "You're creating. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        missing: "You're creating, but a reading is missing, so I'm holding off for now.",
        missing_backed_off: "You're creating, but a reading is missing. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        resting: "You're creating. Slowing background work didn't help, so it runs at full speed for now.",
    },
    Reasons {
        normal: "You're using your desktop. I'll only step in if things get really busy.",
        backed_off: "You're on your desktop. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        missing: "You're on your desktop, but a reading is missing, so I'm holding off for now.",
        missing_backed_off: "You're on your desktop, but a reading is missing. Slowing background work hasn't helped here lately, so I'm waiting longer.",
        resting: "You're on your desktop. Slowing background work didn't help, so it runs at full speed for now.",
    },
];

#[derive(Debug, Clone, Copy, Default)]
struct Sample {
    t_ms: u64,
    cores: f64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Backoff {
    level: u8,
    fails: u8,
    mark_ms: u64,
    hist: [Sample; HIST_LEN],
    hist_len: u8,
    rest_until_ms: u64,
    rests: u8,
    probing: bool,
    owner: u32,
}

impl Backoff {
    fn resting(&self, now: u64) -> bool {
        now < self.rest_until_ms
    }

    fn rest(&mut self, now: u64) {
        self.rest_until_ms = now.saturating_add(REST_MS << self.rests.min(MAX_REST_DOUBLINGS));
        self.rests = self.rests.saturating_add(1);
        self.probing = true;
    }

    fn settle(&mut self) {
        self.rest_until_ms = 0;
        self.rests = 0;
        self.probing = false;
    }

    fn decay(&mut self, now: u64) {
        if now < self.mark_ms {
            self.mark_ms = now;
            return;
        }
        while self.level > 0 && now - self.mark_ms >= DECAY_MS {
            self.level -= 1;
            self.mark_ms += DECAY_MS;
        }
        if self.level == 0 && now - self.mark_ms >= DECAY_MS {
            self.mark_ms = now;
        }
        if self.level == 0 && !self.resting(now) {
            self.rests = 0;
            self.probing = false;
        }
    }

    fn clear_transient(&mut self) {
        self.fails = 0;
        self.hist = [Sample::default(); HIST_LEN];
        self.hist_len = 0;
    }

    fn push(&mut self, sample: Sample) {
        let len = usize::from(self.hist_len);
        if len < HIST_LEN {
            self.hist[len] = sample;
            self.hist_len += 1;
        } else {
            self.hist[0] = self.hist[1];
            self.hist[1] = self.hist[2];
            self.hist[2] = sample;
        }
    }

    fn baseline(&self, now: u64) -> Option<f64> {
        let mut mean = 0.0;
        let mut count = 0u32;
        for sample in &self.hist[..usize::from(self.hist_len)] {
            if now.saturating_sub(sample.t_ms) <= GAP_MS {
                count += 1;
                mean += (sample.cores - mean) / f64::from(count);
            }
        }
        (count > 0).then_some(mean)
    }
}

#[derive(Debug, Clone, Copy)]
struct Stretch {
    situation: Situation,
    since_ms: u64,
}

#[derive(Debug, Clone, Copy)]
struct Watch {
    slot: usize,
    start_ms: u64,
    baseline: Option<f64>,
    result_mean: f64,
    result_count: u64,
}

impl Watch {
    fn add_sample(&mut self, cores: f64) {
        if self.result_count == u64::MAX {
            return;
        }
        self.result_count += 1;
        self.result_mean += (cores - self.result_mean) / self.result_count as f64;
    }
}

#[derive(Debug, Default)]
pub struct Brain {
    last_now_ms: Option<u64>,
    stretch: Option<Stretch>,
    backoff: [Backoff; SLOTS],
    watch: Option<Watch>,
    prev_lowered: usize,
}

impl Brain {
    pub fn decide(&mut self, r: &Reading) -> Decision {
        let cpu = valid_cpu(r.cpu);
        let cores = valid_cores(r.front_cores);
        let now = r.now_ms;

        if let Some(last) = self.last_now_ms
            && (now < last || now - last > GAP_MS)
        {
            self.clear_transient();
        }
        self.last_now_ms = Some(now);

        let situation = self.classify(r.front, r.input_idle_ms, cores, now);
        if situation == Situation::Gaming {
            let game = &mut self.backoff[0];
            if game.owner != r.front_id {
                game.owner = r.front_id;
                game.settle();
            }
        }

        for slot in &mut self.backoff {
            slot.decay(now);
        }

        self.watch_intervention(now, r.lowered, cores, situation);

        if let (Some(slot), Some(cores)) = (tuned_index(situation), cores) {
            self.backoff[slot].push(Sample { t_ms: now, cores });
        }

        let slot = tuned_index(situation);
        let resting = slot.is_some_and(|slot| self.backoff[slot].resting(now));
        let tuning = match (slot, cpu) {
            (Some(slot), Some(_)) if !resting => Some(tuned_tuning(slot, self.backoff[slot].level)),
            _ => None,
        };
        let backed_off = slot.is_some_and(|slot| self.backoff[slot].level > 0);
        let missing = slot.is_some() && cpu.is_none();
        Decision {
            situation,
            tuning,
            reason: match slot {
                Some(slot) if resting => TUNED_REASONS[slot].resting,
                _ => reason_for(situation, backed_off, missing),
            },
        }
    }

    pub fn level(&self, s: Situation) -> u8 {
        tuned_index(s).map_or(0, |slot| self.backoff[slot].level)
    }

    pub fn resting(&self, s: Situation, now_ms: u64) -> bool {
        tuned_index(s).is_some_and(|slot| self.backoff[slot].resting(now_ms))
    }

    fn classify(
        &mut self,
        front: Front,
        input_idle_ms: Option<u64>,
        cores: Option<f64>,
        now: u64,
    ) -> Situation {
        let base = match front {
            Front::None => {
                self.stretch = None;
                return Situation::Unknown;
            }
            Front::Game => {
                self.stretch = None;
                return Situation::Gaming;
            }
            Front::Development | Front::Build | Front::Terminal | Front::Vm => {
                Situation::Developing
            }
            Front::Creative => Situation::Creating,
            Front::Browser | Front::Other => Situation::Desktop,
        };

        if let Some(idle) = input_idle_ms
            && idle >= AWAY_IDLE_MS
            && !cores.is_some_and(|cores| cores >= 1.0)
        {
            self.stretch = None;
            return Situation::Away;
        }

        let reading_candidate = match (input_idle_ms, cores) {
            (Some(idle), Some(cores)) => idle >= READING_IDLE_MS && cores < READING_CORES,
            _ => false,
        };
        if !reading_candidate {
            self.stretch = None;
            return base;
        }

        let since_ms = match self.stretch {
            Some(stretch) if stretch.situation == base => stretch.since_ms,
            _ => {
                self.stretch = Some(Stretch {
                    situation: base,
                    since_ms: now,
                });
                now
            }
        };
        if now.saturating_sub(since_ms) >= READING_MS {
            Situation::Reading
        } else {
            base
        }
    }

    fn watch_intervention(
        &mut self,
        now: u64,
        lowered: usize,
        cores: Option<f64>,
        situation: Situation,
    ) {
        let slot = tuned_index(situation);
        if let Some(mut watch) = self.watch.take() {
            if lowered > 0 && Some(watch.slot) == slot {
                let elapsed = now.saturating_sub(watch.start_ms);
                if let Some(cores) = cores
                    && (RESULT_FROM_MS..=RESULT_TO_MS).contains(&elapsed)
                {
                    watch.add_sample(cores);
                }
                if elapsed >= RESULT_TO_MS {
                    self.judge(watch, now);
                } else {
                    self.watch = Some(watch);
                }
            }
        } else if self.prev_lowered == 0
            && lowered > 0
            && let Some(slot) = slot
        {
            self.watch = Some(Watch {
                slot,
                start_ms: now,
                baseline: self.backoff[slot].baseline(now),
                result_mean: 0.0,
                result_count: 0,
            });
        }
        self.prev_lowered = lowered;
    }

    fn judge(&mut self, watch: Watch, now: u64) {
        let Some(baseline) = watch.baseline else {
            return;
        };
        if watch.result_count < RESULT_MIN_SAMPLES || baseline < MIN_JUDGED_CORES {
            return;
        }
        let slot = &mut self.backoff[watch.slot];
        slot.mark_ms = now;
        let threshold = baseline + MIN_HELP_GAIN.max(HELP_GAIN_FRACTION * baseline);
        if watch.result_mean >= threshold {
            slot.fails = 0;
            slot.level = slot.level.saturating_sub(1);
            slot.settle();
        } else {
            slot.fails += 1;
            let limit = slot.fails >= NOT_HELPED_LIMIT;
            if limit {
                slot.fails = 0;
                slot.level = (slot.level + 1).min(MAX_LEVEL);
            }
            if limit || slot.probing {
                slot.rest(now);
            }
        }
    }

    fn clear_transient(&mut self) {
        for slot in &mut self.backoff {
            slot.clear_transient();
        }
        self.watch = None;
        self.stretch = None;
    }
}

fn valid_cpu(cpu: Option<f64>) -> Option<f64> {
    cpu.filter(|cpu| cpu.is_finite() && (0.0..=100.0).contains(cpu))
}

fn valid_cores(cores: Option<f64>) -> Option<f64> {
    cores.filter(|cores| cores.is_finite() && *cores >= 0.0)
}

fn tuned_index(situation: Situation) -> Option<usize> {
    match situation {
        Situation::Gaming => Some(0),
        Situation::Developing => Some(1),
        Situation::Creating => Some(2),
        Situation::Desktop => Some(3),
        _ => None,
    }
}

fn tuned_tuning(slot: usize, level: u8) -> Tuning {
    let base = BASES[slot];
    let enter_cpu = (base.enter_cpu + LEVEL_CPU_STEP * f64::from(level)).min(CPU_CEILING);
    Tuning {
        enter_cpu,
        leave_cpu: enter_cpu - LEAVE_CPU_GAP,
        enter_cores: base.enter_cores,
        leave_cores: base.leave_cores,
        enter_streak: base.enter_streak + level,
        leave_streak: base.leave_streak,
    }
}

fn reason_for(situation: Situation, backed_off: bool, missing: bool) -> &'static str {
    match tuned_index(situation) {
        Some(slot) => {
            let reasons = &TUNED_REASONS[slot];
            match (missing, backed_off) {
                (true, true) => reasons.missing_backed_off,
                (true, false) => reasons.missing,
                (false, true) => reasons.backed_off,
                (false, false) => reasons.normal,
            }
        }
        None => match situation {
            Situation::Unknown => {
                "I can't tell what you're doing right now, so I'm keeping my hands off."
            }
            Situation::Away => {
                "You've been away for a while. Background work can run at full speed."
            }
            _ => "It looks like you're reading. Background work can run at full speed.",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const MISSING: &str = "a reading is missing";
    const BACKOFF: &str = "hasn't helped here lately";
    const EM_DASH: char = '\u{2014}';

    fn game_base() -> Tuning {
        Tuning {
            enter_cpu: 60.0,
            leave_cpu: 45.0,
            enter_cores: 0.25,
            leave_cores: 0.10,
            enter_streak: 2,
            leave_streak: 4,
        }
    }

    fn dev_base() -> Tuning {
        Tuning {
            enter_cpu: 75.0,
            leave_cpu: 60.0,
            enter_cores: 0.50,
            leave_cores: 0.20,
            enter_streak: 3,
            leave_streak: 2,
        }
    }

    fn desktop_base() -> Tuning {
        Tuning {
            enter_cpu: 85.0,
            leave_cpu: 70.0,
            enter_cores: 0.50,
            leave_cores: 0.20,
            enter_streak: 3,
            leave_streak: 2,
        }
    }

    fn at(
        now: u64,
        front: Front,
        cpu: Option<f64>,
        cores: Option<f64>,
        idle: Option<u64>,
        lowered: usize,
    ) -> Reading {
        Reading {
            now_ms: now,
            front,
            front_id: 0,
            cpu,
            front_cores: cores,
            input_idle_ms: idle,
            lowered,
        }
    }

    fn feed_at(
        brain: &mut Brain,
        now: u64,
        front: Front,
        cores: Option<f64>,
        lowered: usize,
    ) -> Decision {
        brain.decide(&at(now, front, Some(50.0), cores, Some(1_000), lowered))
    }

    fn feed(
        brain: &mut Brain,
        now: &mut u64,
        front: Front,
        cores: f64,
        lowered: usize,
    ) -> Decision {
        let decision = feed_at(brain, *now, front, Some(cores), lowered);
        *now += 1_000;
        decision
    }

    fn situation_of(front: Front) -> Situation {
        match front {
            Front::Game => Situation::Gaming,
            Front::Creative => Situation::Creating,
            Front::Browser | Front::Other => Situation::Desktop,
            _ => Situation::Developing,
        }
    }

    // Three baseline readings, then an intervention starting at `start` with result readings at
    // start + 1s .. start + 8s. Returns the judgement time start + 8 s.
    fn run_intervention(
        brain: &mut Brain,
        now: &mut u64,
        front: Front,
        baseline: f64,
        result: f64,
    ) -> u64 {
        for _ in 0..3 {
            feed(brain, now, front, baseline, 0);
        }
        let start = *now;
        feed(brain, now, front, baseline, 1);
        for _ in 0..8 {
            feed(brain, now, front, result, 1);
        }
        start + RESULT_TO_MS
    }

    fn raise_to_level(brain: &mut Brain, now: &mut u64, front: Front, level: u8) -> u64 {
        let mut last_judgement = 0;
        for _ in 0..3 * u32::from(level) {
            last_judgement = run_intervention(brain, now, front, 0.5, 0.0);
        }
        last_judgement
    }

    fn wake(brain: &mut Brain, front: Front) {
        let slot = tuned_index(situation_of(front)).unwrap();
        brain.backoff[slot].rest_until_ms = 0;
    }

    fn raise_to_one(brain: &mut Brain, now: &mut u64, front: Front) {
        raise_to_level(brain, now, front, 1);
        assert_eq!(brain.level(situation_of(front)), 1);
    }

    // At level 1, two clear not-helped rounds separate the outcome of a custom intervention:
    // helped -> 0, not judged -> 1, not helped -> 2. The rounds also start rests, which only
    // withhold tuning and do not change the level.
    fn outcome(brain: &mut Brain, now: &mut u64, front: Front) -> u8 {
        for _ in 0..2 {
            run_intervention(brain, now, front, 0.5, 0.0);
        }
        brain.level(situation_of(front))
    }

    #[test]
    fn passing_and_failing_examples() {
        let mut brain = Brain::default();
        let decision = brain.decide(&at(
            1_000,
            Front::Development,
            Some(80.0),
            Some(0.4),
            Some(1_000),
            0,
        ));
        assert_eq!(decision.situation, Situation::Developing);
        let tuning = decision.tuning.expect("tuning");
        assert_eq!(tuning, dev_base());
        assert_eq!(tuning.enter_cpu, 75.0);

        let mut brain = Brain::default();
        let decision = brain.decide(&at(
            1_000,
            Front::Game,
            Some(50.0),
            Some(0.4),
            Some(3_600_000),
            0,
        ));
        assert_eq!(decision.situation, Situation::Gaming);
        assert_eq!(decision.tuning, Some(game_base()));
        assert!(decision.reason.contains("gaming"));
    }

    #[test]
    fn front_to_situation_and_base_tuning_table() {
        let cases = [
            (Front::None, Situation::Unknown, None),
            (Front::Game, Situation::Gaming, Some(game_base())),
            (Front::Development, Situation::Developing, Some(dev_base())),
            (Front::Build, Situation::Developing, Some(dev_base())),
            (Front::Terminal, Situation::Developing, Some(dev_base())),
            (Front::Vm, Situation::Developing, Some(dev_base())),
            (Front::Creative, Situation::Creating, Some(dev_base())),
            (Front::Browser, Situation::Desktop, Some(desktop_base())),
            (Front::Other, Situation::Desktop, Some(desktop_base())),
        ];
        for (front, situation, tuning) in cases {
            let mut brain = Brain::default();
            let decision = brain.decide(&at(1_000, front, Some(50.0), Some(0.5), Some(1_000), 0));
            assert_eq!(decision.situation, situation, "front {front:?}");
            assert_eq!(decision.tuning, tuning, "front {front:?}");
            assert!(!decision.reason.is_empty());
            assert!(!decision.reason.contains(EM_DASH));
        }
    }

    #[test]
    fn away_boundaries_and_immediate_recovery() {
        let away_cases = [
            (Front::Browser, 300_000, Some(0.5)),
            (Front::Browser, 1_000_000, Some(0.5)),
            (Front::Other, 300_000, Some(0.999)),
            (Front::Development, 300_000, Some(0.5)),
            (Front::Build, 299_999 + 1, Some(0.2)),
            (Front::Creative, 400_000, Some(0.2)),
            (Front::Terminal, 300_000, Some(1.0e-9)),
            (Front::Vm, 300_000, None),
            (Front::Browser, 300_000, Some(f64::NAN)),
            (Front::Browser, 300_000, Some(-3.0)),
            (Front::Other, 300_000, Some(0.0)),
        ];
        for (front, idle, cores) in away_cases {
            let mut brain = Brain::default();
            let decision = brain.decide(&at(1_000, front, Some(50.0), cores, Some(idle), 0));
            assert_eq!(
                decision.situation,
                Situation::Away,
                "front {front:?} idle {idle}"
            );
            assert_eq!(decision.tuning, None);
            assert!(decision.reason.contains("away"));
            assert!(decision.reason.contains("full speed"));
        }

        let not_away = [
            (Front::Browser, 299_999, Some(0.5)),
            (Front::Browser, 300_000, Some(1.0)),
            (Front::Browser, 300_000, Some(1.5)),
            (Front::Development, 300_000, Some(1.0)),
            (Front::Creative, 300_000, Some(2.0)),
            (Front::Game, 300_000, Some(0.5)),
            (Front::Game, 3_600_000, Some(0.5)),
            (Front::Game, u64::MAX, None),
            (Front::Game, 300_000, Some(0.01)),
        ];
        for (front, idle, cores) in not_away {
            let mut brain = Brain::default();
            let decision = brain.decide(&at(1_000, front, Some(50.0), cores, Some(idle), 0));
            assert_eq!(
                decision.situation,
                situation_of(front),
                "front {front:?} idle {idle}"
            );
            assert!(decision.tuning.is_some(), "front {front:?} idle {idle}");
        }

        let mut brain = Brain::default();
        let d = brain.decide(&at(1_000, Front::Browser, Some(50.0), Some(0.5), None, 0));
        assert_eq!(d.situation, Situation::Desktop);
        assert!(d.tuning.is_some());

        // Leaving Away happens on the very reading with smaller idle.
        let mut brain = Brain::default();
        let d = brain.decide(&at(
            1_000,
            Front::Browser,
            Some(50.0),
            Some(0.5),
            Some(300_000),
            0,
        ));
        assert_eq!(d.situation, Situation::Away);
        let d = brain.decide(&at(
            2_000,
            Front::Browser,
            Some(50.0),
            Some(0.5),
            Some(299_999),
            0,
        ));
        assert_eq!(d.situation, Situation::Desktop);
        assert_eq!(d.tuning, Some(desktop_base()));
    }

    #[test]
    fn reading_duration_boundaries() {
        let idle = Some(25_000);
        let mut brain = Brain::default();
        for (now, expected) in [
            (0u64, Situation::Desktop),
            (5_000, Situation::Desktop),
            (9_999, Situation::Desktop),
            (10_000, Situation::Reading),
        ] {
            let d = brain.decide(&at(now, Front::Browser, Some(50.0), Some(0.149), idle, 0));
            assert_eq!(d.situation, expected, "now {now}");
        }
        let d = brain.decide(&at(
            11_000,
            Front::Browser,
            Some(50.0),
            Some(0.149),
            idle,
            0,
        ));
        assert_eq!(d.situation, Situation::Reading);
        assert_eq!(d.tuning, None);
        assert!(d.reason.contains("reading"));

        // Gap of exactly 5 s keeps the stretch alive.
        let mut brain = Brain::default();
        assert_eq!(
            brain
                .decide(&at(0, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Desktop
        );
        assert_eq!(
            brain
                .decide(&at(5_000, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Desktop
        );
        assert_eq!(
            brain
                .decide(&at(10_000, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Reading
        );
    }

    #[test]
    fn reading_condition_boundaries() {
        let idle = Some(25_000);
        // front_cores exactly 0.15 never qualifies.
        let mut brain = Brain::default();
        for now in [0u64, 5_000, 10_000, 15_000] {
            let d = brain.decide(&at(now, Front::Browser, Some(50.0), Some(0.15), idle, 0));
            assert_eq!(d.situation, Situation::Desktop, "now {now}");
        }
        // Just below 0.15 qualifies from that reading.
        let mut brain = Brain::default();
        let start = 16_000;
        for (now, expected) in [
            (start, Situation::Desktop),
            (start + 4_999, Situation::Desktop),
            (start + 9_999, Situation::Desktop),
            (start + 10_000, Situation::Reading),
        ] {
            let d = brain.decide(&at(
                now,
                Front::Browser,
                Some(50.0),
                Some(0.149_999),
                idle,
                0,
            ));
            assert_eq!(d.situation, expected, "now {now}");
        }

        // input_idle_ms exactly 20 000 qualifies; 19 999 does not.
        let mut brain = Brain::default();
        let d = brain.decide(&at(
            0,
            Front::Browser,
            Some(50.0),
            Some(0.1),
            Some(19_999),
            0,
        ));
        assert_eq!(d.situation, Situation::Desktop);
        let mut brain = Brain::default();
        for (now, idle, expected) in [
            (0u64, 20_000u64, Situation::Desktop),
            (5_000, 20_000, Situation::Desktop),
            (9_999, 20_000, Situation::Desktop),
            (10_000, 20_000, Situation::Reading),
        ] {
            let d = brain.decide(&at(
                now,
                Front::Browser,
                Some(50.0),
                Some(0.1),
                Some(idle),
                0,
            ));
            assert_eq!(d.situation, expected, "now {now}");
        }
    }

    #[test]
    fn reading_ends_on_same_reading() {
        let idle = Some(25_000);
        let mut brain = Brain::default();
        for now in [0u64, 5_000, 10_000] {
            let d = brain.decide(&at(now, Front::Browser, Some(50.0), Some(0.05), idle, 0));
            if now == 10_000 {
                assert_eq!(d.situation, Situation::Reading);
            }
        }
        // Fresh input ends Reading on that reading.
        let d = brain.decide(&at(
            11_000,
            Front::Browser,
            Some(50.0),
            Some(0.05),
            Some(19_999),
            0,
        ));
        assert_eq!(d.situation, Situation::Desktop);
        assert_eq!(d.tuning, Some(desktop_base()));

        // back to Reading, then cores >= 0.15 ends it.
        let mut brain = Brain::default();
        for now in [0u64, 5_000, 10_000] {
            let _ = brain.decide(&at(now, Front::Browser, Some(50.0), Some(0.05), idle, 0));
        }
        let d = brain.decide(&at(11_000, Front::Browser, Some(50.0), Some(0.15), idle, 0));
        assert_eq!(d.situation, Situation::Desktop);
        assert!(d.tuning.is_some());
    }

    #[test]
    fn reading_missing_values_and_interruptions_reset_stretch() {
        let idle = Some(25_000);
        // Match belongs to the last three only; missing idle resets the clock.
        let mut brain = Brain::default();
        assert_eq!(
            brain
                .decide(&at(0, Front::Build, Some(50.0), Some(0.10), idle, 0))
                .situation,
            Situation::Developing
        );
        assert_eq!(
            brain
                .decide(&at(4_000, Front::Build, Some(50.0), Some(0.10), None, 0))
                .situation,
            Situation::Developing
        );
        assert_eq!(
            brain
                .decide(&at(5_000, Front::Build, Some(50.0), Some(0.10), idle, 0))
                .situation,
            Situation::Developing
        );
        assert_eq!(
            brain
                .decide(&at(9_999, Front::Build, Some(50.0), Some(0.10), idle, 0))
                .situation,
            Situation::Developing
        );
        assert_eq!(
            brain
                .decide(&at(10_000, Front::Build, Some(50.0), Some(0.10), idle, 0))
                .situation,
            Situation::Developing
        );
        assert_eq!(
            brain
                .decide(&at(15_000, Front::Build, Some(50.0), Some(0.10), idle, 0))
                .situation,
            Situation::Reading
        );

        // Missing cores resets the clock.
        let mut brain = Brain::default();
        for (now, cores, expected) in [
            (0u64, Some(0.05), Situation::Desktop),
            (5_000, None, Situation::Desktop),
            (6_000, Some(0.05), Situation::Desktop),
            (11_000, Some(0.05), Situation::Desktop),
            (16_000, Some(0.05), Situation::Reading),
        ] {
            let d = brain.decide(&at(now, Front::Browser, Some(50.0), cores, idle, 0));
            assert_eq!(d.situation, expected, "now {now}");
        }

        // A break in the qualifying readings restarts the clock.
        let mut brain = Brain::default();
        for (now, cores, expected) in [
            (0u64, 0.05, Situation::Creating),
            (5_000, 0.05, Situation::Creating),
            (6_000, 0.20, Situation::Creating),
            (7_000, 0.05, Situation::Creating),
            (12_000, 0.05, Situation::Creating),
            (16_999, 0.05, Situation::Creating),
            (17_000, 0.05, Situation::Reading),
        ] {
            let d = brain.decide(&at(now, Front::Creative, Some(50.0), Some(cores), idle, 0));
            assert_eq!(d.situation, expected, "now {now}");
        }
    }

    #[test]
    fn reading_applies_to_last_three_and_never_to_game() {
        for front in [Front::Development, Front::Creative, Front::Other] {
            let mut brain = Brain::default();
            let idle = Some(20_000);
            for (now, expected) in [
                (0u64, situation_of(front)),
                (5_000, situation_of(front)),
                (10_000, Situation::Reading),
            ] {
                let d = brain.decide(&at(now, front, Some(50.0), Some(0.0), idle, 0));
                assert_eq!(d.situation, expected, "front {front:?} now {now}");
                if expected == Situation::Reading {
                    assert_eq!(d.tuning, None);
                }
            }
        }

        let mut brain = Brain::default();
        for now in [0u64, 5_000, 10_000, 20_000, 40_000] {
            let d = brain.decide(&at(
                now,
                Front::Game,
                Some(50.0),
                Some(0.01),
                Some(25_000),
                0,
            ));
            assert_eq!(d.situation, Situation::Gaming, "now {now}");
            assert_eq!(d.tuning, Some(game_base()), "now {now}");
        }
    }

    #[test]
    fn reading_respects_away_priority_and_front_group_changes() {
        // Away wins over low idle-cores reading conditions.
        let mut brain = Brain::default();
        let d = brain.decide(&at(
            0,
            Front::Browser,
            Some(50.0),
            Some(0.01),
            Some(300_000),
            0,
        ));
        assert_eq!(d.situation, Situation::Away);

        // A change of front group restarts the reading stretch.
        let mut brain = Brain::default();
        let idle = Some(25_000);
        for (now, front, expected) in [
            (0u64, Front::Browser, Situation::Desktop),
            (5_000, Front::Browser, Situation::Desktop),
            (6_000, Front::Creative, Situation::Creating),
            (11_000, Front::Creative, Situation::Creating),
            (15_999, Front::Creative, Situation::Creating),
            (16_000, Front::Creative, Situation::Reading),
        ] {
            let d = brain.decide(&at(now, front, Some(50.0), Some(0.1), idle, 0));
            assert_eq!(d.situation, expected, "now {now}");
        }

        // Browser to Other stays in Desktop and keeps the stretch.
        let mut brain = Brain::default();
        for (now, front, expected) in [
            (0u64, Front::Browser, Situation::Desktop),
            (5_000, Front::Other, Situation::Desktop),
            (10_000, Front::Browser, Situation::Reading),
        ] {
            let d = brain.decide(&at(now, front, Some(50.0), Some(0.1), idle, 0));
            assert_eq!(d.situation, expected, "now {now}");
        }
    }

    #[test]
    fn intervention_helped_at_threshold_keeps_level() {
        // 10 percent of 2.0 is 0.2, so the threshold is exactly 2.2.
        let mut brain = Brain::default();
        let mut now = 0u64;
        for round in 0..4 {
            run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.2);
            assert_eq!(brain.level(Situation::Gaming), 0, "round {round}");
        }
        let d = feed_at(&mut brain, now, Front::Game, Some(2.0), 0);
        assert_eq!(d.tuning, Some(game_base()));
        assert!(!d.reason.contains(BACKOFF));
    }

    #[test]
    fn intervention_not_helped_three_times_raises_level() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        for round in 0..2 {
            run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
            assert_eq!(brain.level(Situation::Gaming), 0, "round {round}");
            let d = feed_at(&mut brain, now, Front::Game, Some(2.0), 0);
            assert_eq!(d.tuning, Some(game_base()));
        }
        let _ = feed_at(&mut brain, now, Front::Game, Some(2.0), 0);
        now += 1_000;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 1);
        wake(&mut brain, Front::Game);
        let d = feed_at(&mut brain, now, Front::Game, Some(2.0), 0);
        assert_eq!(
            d.tuning,
            Some(Tuning {
                enter_cpu: 65.0,
                leave_cpu: 50.0,
                enter_cores: 0.25,
                leave_cores: 0.10,
                enter_streak: 3,
                leave_streak: 4,
            })
        );
        assert!(d.reason.contains("gaming"));
        assert!(d.reason.contains(BACKOFF));
    }

    #[test]
    fn help_gain_floor_of_tenth_core() {
        // Baseline 0.5: 10 percent is 0.05, so the floor of 0.10 sets the threshold to 0.6.
        let mut brain = Brain::default();
        let mut now = 0u64;
        for _ in 0..4 {
            run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.6);
            assert_eq!(brain.level(Situation::Gaming), 0);
        }
        let mut brain = Brain::default();
        let mut now = 0u64;
        for _ in 0..3 {
            run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.599_9);
        }
        assert_eq!(brain.level(Situation::Gaming), 1);
    }

    #[test]
    fn helped_once_resets_counter_and_lowers_level() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 0);
        // Helped clears the two not-helped judgements.
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.2);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        // One help at level 1 returns to level 0; the counter restarts.
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.2);
        assert_eq!(brain.level(Situation::Gaming), 0);
        let d = feed_at(&mut brain, now, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, Some(game_base()));
        assert!(!d.reason.contains(BACKOFF));
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 1);
    }

    #[test]
    fn level_effect_table_by_situation_and_level() {
        let fronts = [
            (
                Front::Game,
                Situation::Gaming,
                60.0f64,
                0.25,
                0.10,
                2u8,
                4u8,
                false,
            ),
            (
                Front::Development,
                Situation::Developing,
                75.0,
                0.50,
                0.20,
                3,
                2,
                false,
            ),
            (
                Front::Creative,
                Situation::Creating,
                75.0,
                0.50,
                0.20,
                3,
                2,
                false,
            ),
            (
                Front::Browser,
                Situation::Desktop,
                85.0,
                0.50,
                0.20,
                3,
                2,
                true,
            ),
        ];
        for (
            front,
            situation,
            base_cpu,
            enter_cores,
            leave_cores,
            base_streak,
            leave_streak,
            capped,
        ) in fronts
        {
            for target in 0..=4u8 {
                let mut brain = Brain::default();
                let mut now = 0u64;
                if target > 0 {
                    raise_to_level(&mut brain, &mut now, front, target);
                    assert_eq!(
                        brain.level(situation),
                        target,
                        "front {front:?} level {target}"
                    );
                    wake(&mut brain, front);
                }
                let d = feed_at(&mut brain, now, front, Some(0.5), 0);
                assert_eq!(d.situation, situation);
                let enter_cpu = if capped {
                    (base_cpu + 5.0 * f64::from(target)).min(95.0)
                } else {
                    base_cpu + 5.0 * f64::from(target)
                };
                let expected = Tuning {
                    enter_cpu,
                    leave_cpu: enter_cpu - 15.0,
                    enter_cores,
                    leave_cores,
                    enter_streak: base_streak + target,
                    leave_streak,
                };
                assert_eq!(d.tuning, Some(expected), "front {front:?} level {target}");
                assert_eq!(
                    d.reason.contains(BACKOFF),
                    target > 0,
                    "front {front:?} level {target}"
                );
            }
        }
    }

    #[test]
    fn level_is_capped_at_four() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 4);
        assert_eq!(brain.level(Situation::Gaming), 4);
        for _ in 0..6 {
            run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        }
        assert_eq!(brain.level(Situation::Gaming), 4);
        wake(&mut brain, Front::Game);
        let d = feed_at(&mut brain, now, Front::Game, Some(0.5), 0);
        assert_eq!(
            d.tuning,
            Some(Tuning {
                enter_cpu: 80.0,
                leave_cpu: 65.0,
                enter_cores: 0.25,
                leave_cores: 0.10,
                enter_streak: 6,
                leave_streak: 4,
            })
        );
    }

    #[test]
    fn levels_are_separate_per_situation() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 2);
        assert_eq!(brain.level(Situation::Gaming), 2);
        for s in [
            Situation::Unknown,
            Situation::Developing,
            Situation::Creating,
            Situation::Desktop,
            Situation::Reading,
            Situation::Away,
        ] {
            assert_eq!(brain.level(s), 0, "{s:?}");
        }
        let d = feed_at(&mut brain, now, Front::Development, Some(0.5), 0);
        assert_eq!(d.tuning, Some(dev_base()));
        now += 1_000;
        raise_to_level(&mut brain, &mut now, Front::Browser, 1);
        assert_eq!(brain.level(Situation::Desktop), 1);
        assert_eq!(brain.level(Situation::Gaming), 2);
        let d = feed_at(&mut brain, now, Front::Creative, Some(0.5), 0);
        assert_eq!(d.tuning, Some(dev_base()));
        assert_eq!(brain.level(Situation::Creating), 0);
    }

    #[test]
    fn baseline_requires_at_least_one_value() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        // Start each intervention after a gap that clears history.
        for round in 0..4 {
            let start = now;
            feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
            for k in 1..=8 {
                feed_at(&mut brain, start + 1_000 * k, Front::Game, Some(2.2), 1);
            }
            assert_eq!(brain.level(Situation::Gaming), 0, "round {round}");
            now = start + 20_000;
        }
    }

    #[test]
    fn baseline_age_boundaries() {
        // A sample exactly 5 s old at the start counts: baseline 5.0, threshold 5.5.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        feed_at(&mut brain, t, Front::Game, Some(5.0), 0);
        let start = t + 5_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(5.5), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);

        // A sample 5.001 s old at the start does not count: no baseline, no judgement.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        feed_at(&mut brain, t, Front::Game, Some(5.0), 0);
        feed_at(&mut brain, t + 1_000, Front::Game, None, 0);
        let start = t + 5_001;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(5.5), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn baseline_uses_up_to_three_most_recent_valid_same_situation_readings() {
        // Only the last three count: values 10.0, 2.0, 2.0, 2.0 -> baseline 2.0.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        feed_at(&mut brain, t, Front::Game, Some(10.0), 0);
        feed_at(&mut brain, t + 1_000, Front::Game, Some(2.0), 0);
        feed_at(&mut brain, t + 2_000, Front::Game, Some(2.0), 0);
        feed_at(&mut brain, t + 3_000, Front::Game, Some(2.0), 0);
        let start = t + 4_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(2.2), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);

        // Invalid cores and the start reading itself never enter the baseline.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        feed_at(&mut brain, t, Front::Game, None, 0);
        feed_at(&mut brain, t + 1_000, Front::Game, Some(-1.0), 0);
        feed_at(&mut brain, t + 2_000, Front::Game, Some(2.0), 0);
        feed_at(&mut brain, t + 3_000, Front::Game, Some(2.0), 0);
        let start = t + 4_000;
        feed_at(&mut brain, start, Front::Game, Some(50.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(2.2), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);

        // Baseline only uses readings from the same situation.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        feed_at(&mut brain, t, Front::Browser, Some(10.0), 0);
        feed_at(&mut brain, t + 1_000, Front::Game, Some(2.0), 0);
        feed_at(&mut brain, t + 2_000, Front::Game, Some(2.0), 0);
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(2.2), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);
    }

    #[test]
    fn result_window_boundaries() {
        // Delta 1999 ms is ignored: 2.2, 2.2, 2.2, 2.2 -> helped.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 1_999, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 4_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 6_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 8_000, Front::Game, Some(2.2), 1);
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);

        // Delta 2000 ms is included: 0.0, 2.2, 2.2, 2.2, 2.2 -> not helped.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 4_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 6_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 8_000, Front::Game, Some(2.2), 1);
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 2);

        // Delta 8000 ms is included and triggers the judgement: (2.2 + 2.2 + 0.0) / 3.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 4_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 6_000, Front::Game, Some(f64::NAN), 1);
        feed_at(&mut brain, start + 8_000, Front::Game, Some(0.0), 1);
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 2);

        // First reading at or after 8 s triggers the judgement; it is outside the window
        // when it arrives late (12 s), so its value is not part of the mean.
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for offset in [2_000u64, 3_000, 4_000, 6_000, 7_000] {
            feed_at(&mut brain, start + offset, Front::Game, Some(2.2), 1);
        }
        // 5 s gap (allowed) to 12 s after start.
        feed_at(&mut brain, start + 12_000, Front::Game, Some(0.0), 1);
        now = start + 13_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);
    }

    #[test]
    fn result_needs_three_valid_values() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 4_000, Front::Game, Some(-1.0), 1);
        feed_at(
            &mut brain,
            start + 6_000,
            Front::Game,
            Some(f64::INFINITY),
            1,
        );
        feed_at(&mut brain, start + 8_000, Front::Game, Some(2.2), 1);
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn lowered_zero_abandons_without_judgement() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 3_000, Front::Game, Some(0.0), 0);
        now = start + 4_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn lowered_increase_does_not_restart_watch() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for offset in [2_000u64, 4_000, 6_000, 8_000] {
            feed_at(&mut brain, start + offset, Front::Game, Some(2.2), 2);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 0);
    }

    #[test]
    fn situation_change_abandons_without_judgement() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 3_000, Front::Browser, Some(2.2), 1);
        now = start + 4_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
        assert_eq!(brain.level(Situation::Desktop), 0);
    }

    #[test]
    fn gap_before_judgement_abandons_without_judgement() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 3_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        feed_at(&mut brain, start + 2_000, Front::Game, Some(2.2), 1);
        feed_at(&mut brain, start + 4_000, Front::Game, Some(2.2), 1);
        // 5.5 s gap before the judgement reading.
        feed_at(&mut brain, start + 9_500, Front::Game, Some(2.2), 1);
        now = start + 10_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn first_reading_with_lowered_starts_an_intervention() {
        let mut brain = Brain::default();
        let _ = feed_at(&mut brain, 0, Front::Game, Some(0.4), 2);
        for k in 1..=8 {
            let _ = feed_at(&mut brain, 1_000 * k, Front::Game, Some(0.0), 2);
        }
        assert_eq!(brain.level(Situation::Gaming), 0);
        let _ = feed_at(&mut brain, 9_000, Front::Game, Some(0.4), 0);
        let mut now = 10_000;
        for _ in 0..2 {
            run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        }
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 1);
    }

    #[test]
    fn decay_happens_exactly_at_thirty_minutes() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        assert_eq!(judged, now - 1_000);
        let before = feed_at(&mut brain, judged + DECAY_MS - 1, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        assert_eq!(
            before.tuning,
            Some(Tuning {
                enter_cpu: 65.0,
                leave_cpu: 50.0,
                enter_cores: 0.25,
                leave_cores: 0.10,
                enter_streak: 3,
                leave_streak: 4,
            })
        );
        assert!(before.reason.contains(BACKOFF));
        let at = feed_at(&mut brain, judged + DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 0);
        assert_eq!(at.tuning, Some(game_base()));
        assert!(!at.reason.contains(BACKOFF));
    }

    #[test]
    fn decay_steps_one_level_per_full_thirty_minutes() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Browser, 4);
        for (intervals, expected) in [(1u64, 3u8), (2, 2), (3, 1), (4, 0), (5, 0)] {
            let d = feed_at(
                &mut brain,
                judged + DECAY_MS * intervals,
                Front::Browser,
                Some(0.5),
                0,
            );
            assert_eq!(
                brain.level(Situation::Desktop),
                expected,
                "intervals {intervals}"
            );
            if intervals == 1 {
                assert_eq!(
                    d.tuning,
                    Some(Tuning {
                        enter_cpu: 95.0,
                        leave_cpu: 80.0,
                        enter_cores: 0.50,
                        leave_cores: 0.20,
                        enter_streak: 6,
                        leave_streak: 2,
                    })
                );
            }
            if intervals == 4 {
                assert_eq!(d.tuning, Some(desktop_base()));
                assert!(!d.reason.contains(BACKOFF));
            }
        }

        // A single large jump applies every full interval at once.
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 4);
        let d = feed_at(&mut brain, judged + 3 * DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        assert_eq!(
            d.tuning,
            Some(Tuning {
                enter_cpu: 65.0,
                leave_cpu: 50.0,
                enter_cores: 0.25,
                leave_cores: 0.10,
                enter_streak: 3,
                leave_streak: 4,
            })
        );
        let _ = feed_at(&mut brain, judged + 4 * DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 0);
    }

    #[test]
    fn judgement_resets_decay_timer() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let first = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        now = first + 20 * 60 * 1_000;
        // Not helped: level stays 1 and the judgement restarts the 30 minute timer.
        let second = run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        // Old timer would have fired at first + 30 min; new timer has not fired yet.
        let _ = feed_at(&mut brain, first + DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        let _ = feed_at(&mut brain, second + DECAY_MS - 1, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        let _ = feed_at(&mut brain, second + DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 0);
    }

    #[test]
    fn unjudged_intervention_does_not_reset_decay_timer() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        // Gap clears history, so the intervention has no baseline and is not judged.
        let start = judged + 10 * 60 * 1_000;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=8 {
            feed_at(&mut brain, start + 1_000 * k, Front::Game, Some(2.2), 1);
        }
        assert_eq!(brain.level(Situation::Gaming), 1);
        let _ = feed_at(&mut brain, judged + DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 0);
    }

    #[test]
    fn decay_advances_all_situations_on_any_decide() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let gaming = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let desktop = raise_to_level(&mut brain, &mut now, Front::Browser, 1);
        assert!(desktop > gaming);
        assert_eq!(brain.level(Situation::Gaming), 1);
        assert_eq!(brain.level(Situation::Desktop), 1);
        let d = feed_at(&mut brain, desktop + DECAY_MS, Front::Game, Some(0.5), 0);
        assert_eq!(d.situation, Situation::Gaming);
        assert_eq!(brain.level(Situation::Gaming), 0);
        assert_eq!(brain.level(Situation::Desktop), 0);
    }

    #[test]
    fn cpu_missing_or_invalid_keeps_situation_without_tuning() {
        let bad = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -0.001,
            -50.0,
            100.001,
            f64::MAX,
            f64::MIN,
        ];
        let fronts = [
            (Front::Game, Situation::Gaming),
            (Front::Development, Situation::Developing),
            (Front::Build, Situation::Developing),
            (Front::Terminal, Situation::Developing),
            (Front::Vm, Situation::Developing),
            (Front::Creative, Situation::Creating),
            (Front::Browser, Situation::Desktop),
            (Front::Other, Situation::Desktop),
        ];
        for (front, expected) in fronts {
            let mut brain = Brain::default();
            let d = brain.decide(&at(1_000, front, None, Some(0.5), Some(1_000), 0));
            assert_eq!(d.situation, expected, "front {front:?}");
            assert_eq!(d.tuning, None, "front {front:?}");
            assert!(d.reason.contains(MISSING), "front {front:?}: {}", d.reason);
            for cpu in bad {
                let mut brain = Brain::default();
                let d = brain.decide(&at(1_000, front, Some(cpu), Some(0.5), Some(1_000), 0));
                assert_eq!(d.situation, expected, "front {front:?} cpu {cpu}");
                assert_eq!(d.tuning, None, "front {front:?} cpu {cpu}");
                assert!(d.reason.contains(MISSING), "front {front:?} cpu {cpu}");
                assert!(!d.reason.contains(EM_DASH));
            }
            for cpu in [-0.0, 0.0, 50.0, 100.0] {
                let mut brain = Brain::default();
                let d = brain.decide(&at(1_000, front, Some(cpu), Some(0.5), Some(1_000), 0));
                assert_eq!(d.situation, expected, "front {front:?} cpu {cpu}");
                assert!(d.tuning.is_some(), "front {front:?} cpu {cpu}");
            }
        }

        let mut brain = Brain::default();
        let d = brain.decide(&at(1_000, Front::None, None, Some(0.5), Some(1_000), 0));
        assert_eq!(d.situation, Situation::Unknown);
        assert_eq!(d.tuning, None);
        let mut brain = Brain::default();
        let d = brain.decide(&at(
            1_000,
            Front::Browser,
            None,
            Some(0.5),
            Some(300_000),
            0,
        ));
        assert_eq!(d.situation, Situation::Away);
        assert_eq!(d.tuning, None);
    }

    #[test]
    fn front_cores_invalid_counts_as_missing() {
        let bad = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -0.000_001,
            -1.0e9,
            f64::MIN,
        ];
        for cores in bad {
            let mut brain = Brain::default();
            for step in 0..=6u64 {
                let d = brain.decide(&at(
                    step * 2_000,
                    Front::Browser,
                    Some(50.0),
                    Some(cores),
                    Some(25_000),
                    0,
                ));
                assert_eq!(d.situation, Situation::Desktop, "cores {cores} step {step}");
                assert!(d.tuning.is_some());
            }
            let mut brain = Brain::default();
            let d = brain.decide(&at(
                1_000,
                Front::Browser,
                Some(50.0),
                Some(cores),
                Some(300_000),
                0,
            ));
            assert_eq!(d.situation, Situation::Away, "cores {cores}");
        }

        // Zero and large finite values are valid cores.
        let mut brain = Brain::default();
        for now in [0u64, 5_000, 10_000] {
            let d = brain.decide(&at(
                now,
                Front::Creative,
                Some(50.0),
                Some(0.0),
                Some(25_000),
                0,
            ));
            if now == 10_000 {
                assert_eq!(d.situation, Situation::Reading);
            }
        }
        let mut brain = Brain::default();
        let d = brain.decide(&at(
            1_000,
            Front::Browser,
            Some(50.0),
            Some(1.0e12),
            Some(300_000),
            0,
        ));
        assert_eq!(d.situation, Situation::Desktop);
        assert!(d.tuning.is_some());
    }

    #[test]
    fn backwards_time_clears_reading_stretch_and_keeps_level() {
        let mut brain = Brain::default();
        let idle = Some(25_000);
        let _ = brain.decide(&at(100_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        let _ = brain.decide(&at(104_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        let _ = brain.decide(&at(108_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        assert_eq!(
            brain
                .decide(&at(112_000, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Reading
        );
        // Backwards jump clears the stretch, so this reading is Desktop again.
        let d = brain.decide(&at(111_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        assert_eq!(d.situation, Situation::Desktop);
        assert!(d.tuning.is_some());
        let _ = brain.decide(&at(116_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        assert_eq!(
            brain
                .decide(&at(121_000, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Reading
        );

        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        wake(&mut brain, Front::Game);
        let d = feed_at(&mut brain, now - 2_000, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 1);
        assert_eq!(
            d.tuning,
            Some(Tuning {
                enter_cpu: 65.0,
                leave_cpu: 50.0,
                enter_cores: 0.25,
                leave_cores: 0.10,
                enter_streak: 3,
                leave_streak: 4,
            })
        );
    }

    #[test]
    fn gap_clears_stretch_and_keeps_level_but_exactly_five_seconds_does_not() {
        let mut brain = Brain::default();
        let idle = Some(25_000);
        let _ = brain.decide(&at(0, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        let _ = brain.decide(&at(5_000, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        // 5.001 s gap clears the 10 s stretch that would otherwise complete here.
        let d = brain.decide(&at(10_001, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        assert_eq!(d.situation, Situation::Desktop);
        let _ = brain.decide(&at(15_001, Front::Browser, Some(50.0), Some(0.1), idle, 0));
        assert_eq!(
            brain
                .decide(&at(20_001, Front::Browser, Some(50.0), Some(0.1), idle, 0))
                .situation,
            Situation::Reading
        );

        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        wake(&mut brain, Front::Game);
        let last = judged + 1_000;
        let d = feed_at(&mut brain, last + 5_000, Front::Game, Some(0.5), 0);
        assert_eq!(d.situation, Situation::Gaming);
        assert_eq!(brain.level(Situation::Gaming), 1);
        assert_eq!(d.tuning.unwrap().enter_cpu, 65.0);
        assert!(d.reason.contains(BACKOFF));
    }

    #[test]
    fn backwards_time_clears_baseline_history() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 1_500;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(2.2), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn gap_clears_baseline_history() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_one(&mut brain, &mut now, Front::Game);
        let t = now;
        for i in 0..3 {
            feed_at(&mut brain, t + 1_000 * i, Front::Game, Some(2.0), 0);
        }
        let start = t + 7_001;
        feed_at(&mut brain, start, Front::Game, Some(0.0), 1);
        for k in 1..=4 {
            feed_at(&mut brain, start + 2_000 * k, Front::Game, Some(2.2), 1);
        }
        now = start + 9_000;
        assert_eq!(outcome(&mut brain, &mut now, Front::Game), 1);
    }

    #[test]
    fn backwards_time_clears_not_helped_streak() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 0);
        let last = now - 1_000;
        let back = last - 500;
        let _ = feed_at(&mut brain, back, Front::Game, Some(0.5), 0);
        now = back + 1_000;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 1);
    }

    #[test]
    fn gap_clears_not_helped_streak_but_exactly_five_seconds_does_not() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        let last = now - 1_000;
        now = last + 6_001;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 0);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 1);

        let mut brain = Brain::default();
        let mut now = 0u64;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        let last = now - 1_000;
        now = last + 5_000;
        run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.199_9);
        assert_eq!(brain.level(Situation::Gaming), 1);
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

        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[test]
    fn randomized_invariants_one_million_decisions() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut brain = Brain::default();
        let fronts = [
            Front::None,
            Front::Game,
            Front::Development,
            Front::Build,
            Front::Creative,
            Front::Vm,
            Front::Browser,
            Front::Terminal,
            Front::Other,
        ];
        let situations = [
            Situation::Unknown,
            Situation::Gaming,
            Situation::Developing,
            Situation::Creating,
            Situation::Desktop,
            Situation::Reading,
            Situation::Away,
        ];
        let mut now = 0u64;
        let mut tuned_seen = 0u32;
        let mut none_seen = 0u32;
        let start = Instant::now();
        for _ in 0..1_000_000 {
            now = match rng.next() % 64 {
                0 => now.saturating_sub(rng.next() % 60_000),
                1 => now.saturating_add(6_000 + rng.next() % 1_000_000),
                _ => now.saturating_add(rng.next() % 2_500),
            };
            let front = fronts[(rng.next() % 9) as usize];
            let cpu = match rng.next() % 16 {
                0 => None,
                1 => Some(f64::NAN),
                2 => Some(f64::INFINITY),
                3 => Some(f64::NEG_INFINITY),
                4 => Some(-rng.unit() * 50.0),
                5 => Some(100.0 + rng.unit() * 1_000.0),
                6 => Some(-0.0),
                7 => Some(100.0),
                8 => Some(0.0),
                _ => Some(rng.unit() * 100.0),
            };
            let cores = match rng.next() % 16 {
                0 => None,
                1 => Some(f64::NAN),
                2 => Some(f64::INFINITY),
                3 => Some(f64::NEG_INFINITY),
                4 => Some(-rng.unit()),
                _ => Some(match rng.next() % 8 {
                    0 => rng.unit() * 0.15,
                    1 => 0.15,
                    2 => 0.149_999,
                    3 => rng.unit() * 1.2,
                    4 => 2.0 + rng.unit() * 4.0,
                    _ => rng.unit() * 0.6,
                }),
            };
            let idle = match rng.next() % 16 {
                0 => None,
                1 => Some(299_999),
                2 => Some(300_000),
                3 => Some(19_999),
                4 => Some(20_000),
                5 => Some(0),
                _ => Some(rng.next() % 400_000),
            };
            let lowered = match rng.next() % 4 {
                0 => 0,
                1 => 1,
                _ => (rng.next() % 6) as usize,
            };
            let reading = Reading {
                now_ms: now,
                front,
                front_id: 0,
                cpu,
                front_cores: cores,
                input_idle_ms: idle,
                lowered,
            };
            let decision = brain.decide(&reading);
            let resting = brain.resting(situation_of(front), reading.now_ms);
            let cpu_valid = cpu.is_some_and(|c| c.is_finite() && (0.0..=100.0).contains(&c));
            let tuned = matches!(
                decision.situation,
                Situation::Gaming
                    | Situation::Developing
                    | Situation::Creating
                    | Situation::Desktop
            );
            assert_eq!(
                decision.tuning.is_some(),
                tuned && cpu_valid && !(resting && decision.situation == situation_of(front)),
                "reading {reading:?} decision {decision:?}"
            );
            if let Some(t) = decision.tuning {
                tuned_seen += 1;
                assert!(t.leave_cpu < t.enter_cpu, "{t:?}");
                assert!(t.enter_cpu <= 95.0, "{t:?}");
                assert!(t.enter_cpu >= 60.0, "{t:?}");
                assert_eq!(t.leave_cpu, t.enter_cpu - 15.0, "{t:?}");
                assert!(t.enter_cores > 0.0 && t.enter_cores <= 0.5, "{t:?}");
                assert!(
                    t.leave_cores > 0.0 && t.leave_cores < t.enter_cores,
                    "{t:?}"
                );
                assert!(t.enter_streak <= 7, "{t:?}");
                assert!(t.leave_streak <= 4, "{t:?}");
            } else {
                none_seen += 1;
            }
            if front == Front::Game {
                assert_eq!(decision.situation, Situation::Gaming);
                if cpu_valid && !resting {
                    assert!(
                        decision.tuning.is_some(),
                        "gaming without tuning: {reading:?}"
                    );
                }
            }
            if front == Front::None {
                assert_eq!(decision.situation, Situation::Unknown);
                assert_eq!(decision.tuning, None);
            }
            if matches!(
                decision.situation,
                Situation::Unknown | Situation::Reading | Situation::Away
            ) {
                assert_eq!(decision.tuning, None);
            }
            assert!(!decision.reason.is_empty());
            assert!(!decision.reason.contains(EM_DASH));
            for situation in situations {
                assert!(brain.level(situation) <= 4);
            }
            if tuned {
                assert_eq!(
                    decision.reason.contains(BACKOFF),
                    brain.level(decision.situation) > 0,
                    "reading {reading:?} decision {decision:?}"
                );
            } else {
                assert!(!decision.reason.contains(BACKOFF));
            }
        }
        let elapsed = start.elapsed();
        println!(
            "1,000,000 decisions in {elapsed:?} ({tuned_seen} with tuning, {none_seen} without)"
        );
    }

    #[test]
    fn not_helping_rests_then_probes_again() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let d = feed_at(&mut brain, judged + 1_000, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, None);
        assert!(d.reason.contains("full speed"));
        let d = feed_at(&mut brain, judged + REST_MS - 1, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, None);
        let d = feed_at(&mut brain, judged + REST_MS, Front::Game, Some(0.5), 0);
        assert!(d.tuning.is_some());
        assert!(d.reason.contains(BACKOFF));
    }

    #[test]
    fn a_failed_probe_rests_twice_as_long_up_to_sixteen_minutes() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let mut expected = REST_MS;
        for _ in 0..6 {
            now += REST_MS << MAX_REST_DOUBLINGS;
            let judged = run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
            expected = (expected * 2).min(REST_MS << MAX_REST_DOUBLINGS);
            assert_eq!(brain.backoff[0].rest_until_ms, judged + expected);
        }
        assert_eq!(REST_MS << MAX_REST_DOUBLINGS, 960_000);
    }

    #[test]
    fn a_probe_that_helps_ends_the_rest_cycle() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 1);
        now += REST_MS;
        let judged = run_intervention(&mut brain, &mut now, Front::Game, 2.0, 2.2);
        let d = feed_at(&mut brain, judged + 1_000, Front::Game, Some(2.0), 0);
        assert_eq!(d.tuning, Some(game_base()));
        let one = run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        let d = feed_at(&mut brain, one + 1_000, Front::Game, Some(0.5), 0);
        assert!(d.tuning.is_some(), "one miss after a help is not a rest");
    }

    #[test]
    fn rest_is_per_situation() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let d = feed_at(&mut brain, now, Front::Development, Some(0.5), 0);
        assert_eq!(d.situation, Situation::Developing);
        assert!(d.tuning.is_some());
        let d = feed_at(&mut brain, now + 1_000, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, None);
    }

    #[test]
    fn rest_survives_a_gap_and_backwards_time() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        let judged = raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let d = feed_at(&mut brain, judged + 60_000, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, None);
        let d = feed_at(&mut brain, judged + 30_000, Front::Game, Some(0.5), 0);
        assert_eq!(d.tuning, None);
    }

    #[test]
    fn a_new_game_starts_without_the_last_games_rest() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 1);
        let mut other = at(now, Front::Game, Some(50.0), Some(0.5), Some(1_000), 0);
        other.front_id = 7;
        assert!(brain.decide(&other).tuning.is_some());
        assert_eq!(brain.level(Situation::Gaming), 1);
    }

    #[test]
    fn an_idle_front_app_is_not_judged() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        for _ in 0..6 {
            run_intervention(&mut brain, &mut now, Front::Game, 0.249, 0.0);
        }
        assert_eq!(brain.level(Situation::Gaming), 0);
        let d = feed_at(&mut brain, now, Front::Game, Some(0.249), 0);
        assert!(d.tuning.is_some());
    }

    #[test]
    fn rest_memory_is_forgiven_when_the_level_decays() {
        let mut brain = Brain::default();
        let mut now = 0u64;
        raise_to_level(&mut brain, &mut now, Front::Game, 1);
        now += DECAY_MS + REST_MS;
        let d = feed_at(&mut brain, now, Front::Game, Some(0.5), 0);
        assert_eq!(brain.level(Situation::Gaming), 0);
        assert!(d.tuning.is_some());
        let one = run_intervention(&mut brain, &mut now, Front::Game, 0.5, 0.0);
        let d = feed_at(&mut brain, one + 1_000, Front::Game, Some(0.5), 0);
        assert!(
            d.tuning.is_some(),
            "one miss after forgiveness is not a rest"
        );
    }
}
