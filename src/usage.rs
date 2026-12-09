use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use chrono::{Local, NaiveDate, Timelike};
use serde::{Deserialize, Serialize};

use crate::{app_icon, timer::write_json, windows::foreground_app};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Day {
    pub seconds: u64,
    pub emergency_resumes: u32,
    pub pauses: u32,
    pub hourly: [u32; 24],
    pub sessions: Vec<Session>,
    pub apps: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Session {
    pub start: u32,
    pub end: u32,
}

pub enum Action {
    EmergencyResume,
    Pause,
}
impl Day {
    fn record(&mut self, second: u32, app: String) {
        self.seconds += 1;
        self.hourly[(second / 3600) as usize] += 1;
        *self.apps.entry(app).or_default() += 1;
        if let Some(session) = self.sessions.last_mut()
            && (session.end..=session.end.saturating_add(1)).contains(&second)
        {
            session.end = second;
        } else {
            self.sessions.push(Session {
                start: second,
                end: second,
            });
        }
    }
}

pub struct UsageLog {
    directory: PathBuf,
    today: NaiveDate,
    day: Day,
    last_sample: Instant,
    last_flush: Instant,
    dirty: bool,
    seen_icons: HashMap<String, Option<Instant>>,
}

impl UsageLog {
    pub fn open(data: &Path, now: Instant) -> Self {
        let directory = data.join("usage");
        let today = Local::now().date_naive();
        Self {
            day: load(&directory, today).unwrap_or_default(),
            directory,
            today,
            last_sample: now,
            last_flush: now,
            dirty: false,
            seen_icons: HashMap::new(),
        }
    }

    pub fn tick(&mut self, now: Instant, active: bool) {
        if now.saturating_duration_since(self.last_sample) < Duration::from_secs(1) {
            return;
        }
        let gap = now.saturating_duration_since(self.last_sample);
        self.last_sample += Duration::from_secs(gap.as_secs());
        let local = Local::now();
        let date = local.date_naive();
        if !self.select_day(date) {
            return;
        }
        if active
            && gap < Duration::from_secs(3)
            && let Some((app, window)) = foreground_app()
        {
            if self
                .seen_icons
                .get(&app)
                .is_none_or(|retry| retry.is_some_and(|retry| now >= retry))
            {
                let retry = icon_path(&self.icons_directory(), &app).and_then(|icon| {
                    (!icon.is_file() && app_icon::cache(window, &icon).is_none())
                        .then_some(now + Duration::from_secs(60))
                });
                self.seen_icons.insert(app.clone(), retry);
            }
            self.day.record(local.num_seconds_from_midnight(), app);
            self.dirty = true;
        }
        if now.saturating_duration_since(self.last_flush) >= Duration::from_secs(15) {
            self.last_flush = now;
            let _ = self.flush();
        }
    }

    fn select_day(&mut self, date: NaiveDate) -> bool {
        if date != self.today {
            if self.flush().is_err() {
                return false;
            }
            self.today = date;
            self.day = load(&self.directory, date).unwrap_or_default();
        }
        true
    }

    pub fn record_action(&mut self, action: Action) {
        if self.select_day(Local::now().date_naive()) {
            let count = match action {
                Action::EmergencyResume => &mut self.day.emergency_resumes,
                Action::Pause => &mut self.day.pauses,
            };
            *count = count.saturating_add(1);
            self.dirty = true;
            let _ = self.flush();
        }
    }

    pub fn icons_directory(&self) -> PathBuf {
        self.directory.join("window-icons")
    }
    pub fn today(&self) -> (NaiveDate, &Day) {
        (self.today, &self.day)
    }

    pub fn read(&self, date: NaiveDate) -> io::Result<Day> {
        if date == self.today {
            Ok(self.day.clone())
        } else {
            load(&self.directory, date)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.dirty {
            write_json(day_path(&self.directory, self.today), &self.day)?;
            self.dirty = false;
        }
        Ok(())
    }
}

impl Drop for UsageLog {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

pub fn icon_path(directory: &Path, app: &str) -> Option<PathBuf> {
    // A fixed character set prevents app names from becoming path segments.
    if app.is_empty() || app.len() > 100 {
        return None;
    }
    let key: String = app.bytes().map(|byte| format!("{byte:02x}")).collect();
    Some(directory.join(format!("{key}.ico")))
}
fn day_path(directory: &Path, date: NaiveDate) -> PathBuf {
    directory.join(format!("{}.json", date.format("%Y-%m-%d")))
}

fn load(directory: &Path, date: NaiveDate) -> io::Result<Day> {
    match fs::read(day_path(directory, date)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Day::default()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_actions_separately_and_loads_older_days() {
        let today: Day = serde_json::from_str(r#"{"seconds":12}"#).unwrap();
        assert_eq!(today.emergency_resumes, 0);
        assert_eq!(today.pauses, 0);
        let directory = tempfile::tempdir().unwrap();
        let mut log = UsageLog::open(directory.path(), Instant::now());
        log.record_action(Action::EmergencyResume);
        log.record_action(Action::Pause);
        log.record_action(Action::Pause);
        let saved = load(&log.directory, log.today).unwrap();
        assert_eq!(saved.emergency_resumes, 1);
        assert_eq!(saved.pauses, 2);
        assert_eq!(saved.seconds, 0);
    }

    #[test]
    fn samples_accumulate_by_hour_app_and_session() {
        let mut day = Day::default();
        day.record(3599, "Editor.exe".into());
        day.record(3600, "Editor.exe".into());
        day.record(4000, "Browser.exe".into());
        assert_eq!(day.seconds, 3);
        assert_eq!(&day.hourly[..2], &[1, 2]);
        assert_eq!(day.apps["Editor.exe"], 2);
        assert_eq!(
            day.sessions,
            [
                Session {
                    start: 3599,
                    end: 3600
                },
                Session {
                    start: 4000,
                    end: 4000
                }
            ]
        );
    }
}
