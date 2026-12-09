use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    pub work_minutes: i32,
    pub break_minutes: i32,
    pub max_postpone_minutes: i32,
    pub temporary_resume_minutes: i32,
    pub countdown_seconds: i32,
    pub idle_threshold_seconds: i32,
    pub theme_schedule: ThemeSchedule,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ThemeSchedule {
    pub enabled: bool,
    pub light_at: u16,
    pub dark_at: u16,
}

impl Default for ThemeSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            light_at: 7 * 60,
            dark_at: 19 * 60,
        }
    }
}

impl ThemeSchedule {
    fn normalized(self) -> Self {
        let light_at = self.light_at.min(1439);
        let dark_at = self.dark_at.min(1439);
        Self {
            enabled: self.enabled && light_at != dark_at,
            light_at,
            dark_at,
        }
    }
    pub fn is_dark(self, minute: u16) -> Option<bool> {
        self.enabled.then(|| {
            if self.dark_at < self.light_at {
                (self.dark_at..self.light_at).contains(&minute)
            } else {
                minute >= self.dark_at || minute < self.light_at
            }
        })
    }
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            work_minutes: 60,
            break_minutes: 10,
            max_postpone_minutes: 30,
            temporary_resume_minutes: 3,
            countdown_seconds: 5,
            idle_threshold_seconds: 60,
            theme_schedule: ThemeSchedule::default(),
        }
    }
}

impl Settings {
    fn normalized(self) -> Self {
        Self {
            work_minutes: self.work_minutes.clamp(1, 240),
            break_minutes: self.break_minutes.clamp(1, 120),
            max_postpone_minutes: self.max_postpone_minutes.clamp(1, 60),
            temporary_resume_minutes: self.temporary_resume_minutes.clamp(1, 30),
            countdown_seconds: self.countdown_seconds.clamp(3, 30),
            idle_threshold_seconds: self.idle_threshold_seconds.clamp(10, 600),
            theme_schedule: self.theme_schedule.normalized(),
        }
    }

    pub fn load(directory: &Path) -> Self {
        fs::read(directory.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .unwrap_or_default()
            .normalized()
    }

    pub fn save(self, directory: &Path) -> io::Result<Self> {
        let settings = self.normalized();
        write_json(directory.join("settings.json"), &settings)?;
        Ok(settings)
    }
}

pub fn write_json(path: PathBuf, data: &impl Serialize) -> io::Result<()> {
    use std::io::Write;
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Phase {
    Work,
    Paused,
    Warning {
        until: Instant,
    },
    Postponed {
        until: Instant,
    },
    Break {
        until: Instant,
        can_resume: bool,
    },
    Temporary {
        until: Instant,
        break_left: Duration,
    },
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Work,
    Paused,
    Warning,
    Postponed,
    Break,
    Temporary,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: Status,
    pub remaining: u64,
    pub elapsed: u64,
    pub progress: f64,
    pub can_resume: bool,
    pub idle: bool,
    pub effects_warning: bool,
    pub settings: Settings,
}

pub struct Timer {
    pub settings: Settings,
    phase: Phase,
    active: Duration,
    last_tick: Instant,
    idle: bool,
}

fn minutes(amount: i32) -> Duration {
    Duration::from_secs(amount as u64 * 60)
}

impl Timer {
    pub fn new(settings: Settings, now: Instant) -> Self {
        Self {
            settings,
            phase: Phase::Work,
            active: Duration::ZERO,
            last_tick: now,
            idle: false,
        }
    }

    pub fn tick(&mut self, now: Instant, idle: Duration) {
        let elapsed = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        self.idle = idle >= Duration::from_secs(self.settings.idle_threshold_seconds as u64);
        match self.phase {
            Phase::Work => {
                if !self.idle && elapsed <= Duration::from_secs(2) {
                    self.active += elapsed;
                }
                if self.active >= minutes(self.settings.work_minutes) {
                    self.phase = Phase::Warning {
                        until: now + Duration::from_secs(self.settings.countdown_seconds as u64),
                    };
                }
            }
            Phase::Warning { until } | Phase::Postponed { until } if now >= until => {
                self.start_break(now);
            }
            Phase::Break { until, .. } if now >= until => self.reset(now),
            Phase::Temporary { until, .. } if now >= until => self.start_break(now),
            _ => {}
        }
    }

    pub fn refresh_warning(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Warning { .. }) {
            self.phase = Phase::Warning {
                until: now + Duration::from_secs(self.settings.countdown_seconds as u64),
            };
        }
    }
    pub fn start_break(&mut self, now: Instant) {
        match self.phase {
            Phase::Break { .. } => {}
            Phase::Temporary { break_left, .. } => {
                self.phase = Phase::Break {
                    until: now + break_left,
                    can_resume: false,
                };
            }
            _ => {
                self.phase = Phase::Break {
                    until: now + minutes(self.settings.break_minutes),
                    can_resume: true,
                };
            }
        }
    }

    pub fn toggle_pause(&mut self, now: Instant) -> bool {
        self.phase = match self.phase {
            Phase::Work => Phase::Paused,
            Phase::Paused => Phase::Work,
            _ => return false,
        };
        self.last_tick = now;
        matches!(self.phase, Phase::Paused)
    }

    pub fn postpone(&mut self, now: Instant, amount: i32) {
        if matches!(self.phase, Phase::Warning { until } if now < until) {
            self.phase = Phase::Postponed {
                until: now + minutes(amount.clamp(1, self.settings.max_postpone_minutes)),
            };
        }
    }

    pub fn resume_temporarily(&mut self, now: Instant) {
        if let Phase::Break {
            until,
            can_resume: true,
        } = self.phase
            && now < until
        {
            self.phase = Phase::Temporary {
                until: now + minutes(self.settings.temporary_resume_minutes),
                break_left: until - now,
            };
        }
    }

    pub fn reset(&mut self, now: Instant) {
        *self = Self::new(self.settings, now);
    }

    pub fn records_usage(&self, idle: Duration) -> bool {
        !matches!(self.phase, Phase::Break { .. })
            && idle < Duration::from_secs(self.settings.idle_threshold_seconds as u64)
    }
    pub fn snapshot(&self, now: Instant) -> Snapshot {
        let work = minutes(self.settings.work_minutes);
        let work_left = work.saturating_sub(self.active);
        let left = |until: Instant| until.saturating_duration_since(now);
        let (status, remaining, can_resume) = match self.phase {
            Phase::Work => (Status::Work, work_left, false),
            Phase::Paused => (Status::Paused, work_left, false),
            Phase::Warning { until } => (Status::Warning, left(until), false),
            Phase::Postponed { until } => (Status::Postponed, left(until), false),
            Phase::Break { until, can_resume } => (Status::Break, left(until), can_resume),
            Phase::Temporary { until, .. } => (Status::Temporary, left(until), false),
        };
        Snapshot {
            status,
            remaining: remaining.as_millis().div_ceil(1000) as u64,
            elapsed: self.active.as_secs(),
            progress: (self.active.as_secs() as f64 / work.as_secs_f64()).min(1.0),
            can_resume,
            idle: status == Status::Work && self.idle,
            effects_warning: false,
            settings: self.settings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_pause_and_sleep_do_not_add_active_time() {
        let now = Instant::now();
        let mut timer = Timer::new(Settings::default(), now);
        let second = Duration::from_secs(1);

        timer.tick(now + second, Duration::ZERO);
        timer.tick(now + second * 2, Duration::from_secs(60));
        timer.toggle_pause(now + second * 2);
        timer.tick(now + second * 3, Duration::ZERO);
        assert!(timer.snapshot(now + second * 3).status == Status::Paused);

        timer.toggle_pause(now + second * 3);
        timer.tick(now + second * 20, Duration::ZERO);
        timer.tick(now + second * 21, Duration::ZERO);
        assert_eq!(timer.snapshot(now + second * 21).elapsed, 2);
    }

    #[test]
    fn warning_postponement_and_single_temporary_resume_complete_cycle() {
        let start = Instant::now();
        let settings = Settings {
            work_minutes: 1,
            break_minutes: 1,
            max_postpone_minutes: 1,
            temporary_resume_minutes: 1,
            ..Settings::default()
        };
        let mut timer = Timer::new(settings, start);
        let at = |seconds| start + Duration::from_secs(seconds);

        for elapsed in 1..=60 {
            timer.tick(at(elapsed), Duration::ZERO);
        }
        assert!(timer.snapshot(at(60)).status == Status::Warning);
        timer.postpone(at(61), 10);
        timer.postpone(at(62), 1);
        assert_eq!(timer.snapshot(at(62)).remaining, 59);

        timer.tick(at(121), Duration::ZERO);
        assert!(timer.snapshot(at(121)).status == Status::Break);
        timer.resume_temporarily(at(141));
        assert!(timer.snapshot(at(141)).status == Status::Temporary);
        timer.tick(at(201), Duration::ZERO);
        assert_eq!(timer.snapshot(at(201)).remaining, 40);
        assert!(!timer.snapshot(at(201)).can_resume);
        timer.resume_temporarily(at(202));
        assert!(timer.snapshot(at(202)).status == Status::Break);
        timer.tick(at(241), Duration::ZERO);
        assert!(timer.snapshot(at(241)).status == Status::Work);
        assert_eq!(timer.snapshot(at(241)).elapsed, 0);
    }

    #[test]
    fn reads_legacy_settings_and_replaces_the_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("settings.json");
        fs::write(
            &file,
            br#"{"WorkMinutes":35,"BreakMinutes":-1,"CountdownSeconds":120}"#,
        )
        .unwrap();
        let mut settings = Settings::load(directory.path());
        assert_eq!(settings.work_minutes, 35);
        assert_eq!(settings.break_minutes, 1);
        assert_eq!(settings.countdown_seconds, 30);
        assert_eq!(settings.idle_threshold_seconds, 60);
        settings.work_minutes = 45;
        assert!(settings == settings.save(directory.path()).unwrap());
        assert!(settings == Settings::load(directory.path()));
    }
}
