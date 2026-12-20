//! Windows polling, AFK rules, the session merge and batched writes.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::Result;
use chrono::{DateTime, Local, NaiveDate, NaiveTime};

use crate::{
    config::Config,
    db::{DayStats, Db, ReportRow, SessionRow},
    report::{self, Period},
};

mod probe;
pub use probe::Probe;

pub const POLL_INTERVAL: Duration = Duration::from_secs(3);
const FLUSH_INTERVAL: Duration = Duration::from_secs(60);
/// A longer pause between two polls means the PC slept or stalled; that time is not counted.
const MAX_TICK_GAP: Duration = Duration::from_secs(15);
/// Tolerance for jitter between the wall clock and the monotonic clock.
const GAP_TOLERANCE_MS: i64 = 1000;

/// One observation of the desktop.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    /// Executable name of the focused window, if any.
    pub app: Option<String>,
    /// Time since the last mouse or keyboard input.
    pub idle: Duration,
    pub fullscreen: bool,
    pub audio: bool,
}

pub type SharedEngine = Arc<Mutex<Engine>>;

/// Locks the engine; a panic elsewhere must not stop tracking or lose pending data.
pub fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A session that may still grow or has not been written yet.
struct Tracked {
    id: Option<i64>,
    app: String,
    day: NaiveDate,
    start: DateTime<Local>,
    end: DateTime<Local>,
    duration: Duration,
    dirty: bool,
}

impl Tracked {
    fn row(&self) -> SessionRow {
        SessionRow {
            id: self.id,
            app_name: self.app.clone(),
            day: self.day,
            start_at: self.start.timestamp(),
            end_at: self.end.timestamp(),
            duration_secs: ((self.duration.as_millis() + 500) / 1000) as i64,
        }
    }
}

/// Per-day counters not yet written.
#[derive(Default)]
struct Pending {
    afk: Duration,
    switches: i64,
}

pub struct Engine {
    pub db: Db,
    /// Why the last write failed, shown in the window.
    pub last_error: Option<String>,
    config: Config,
    paused: bool,
    sessions: Vec<Tracked>,
    pending: BTreeMap<NaiveDate, Pending>,
    last_app: Option<String>,
    last_poll: Option<Instant>,
    last_flush: Option<Instant>,
    last_seen: Option<DateTime<Local>>,
}

impl Engine {
    pub fn new(db: Db, config: Config) -> Self {
        Self {
            db,
            last_error: None,
            config,
            paused: false,
            sessions: Vec::new(),
            pending: BTreeMap::new(),
            last_app: None,
            last_poll: None,
            last_flush: None,
            last_seen: None,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        // Pause first: a failed write must not keep tracking running.
        self.paused = paused;
        self.last_poll = None;
        if paused {
            self.flush()?;
        }
        Ok(())
    }

    /// Accounts for the time since the previous poll.
    pub fn tick(&mut self, now: DateTime<Local>, mono: Instant, sample: Sample) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        let delta = self
            .last_poll
            .map(|previous| mono.saturating_duration_since(previous))
            .filter(|elapsed| *elapsed <= MAX_TICK_GAP)
            .unwrap_or_default();
        self.last_poll = Some(mono);
        self.last_seen = Some(now);
        let last_flush = *self.last_flush.get_or_insert(mono);

        let app = sample
            .app
            .as_deref()
            .filter(|app| !self.config.is_blacklisted(app));
        // The media exception only applies to a tracked app, so a lock screen still goes AFK.
        let media = app
            .is_some_and(|app| sample.fullscreen || sample.audio || self.config.is_afk_exempt(app));
        let afk = sample.idle >= Duration::from_secs(self.config.afk_timeout_secs) && !media;

        if !delta.is_zero() {
            if afk {
                self.pending.entry(now.date_naive()).or_default().afk += delta;
            } else if let Some(app) = app {
                self.record(app, now, delta);
            }
        }

        if mono.saturating_duration_since(last_flush) >= FLUSH_INTERVAL {
            self.flush()?;
        }
        Ok(())
    }

    fn record(&mut self, app: &str, now: DateTime<Local>, delta: Duration) {
        let day = now.date_naive();
        let mut from = now - chrono::Duration::milliseconds(delta.as_millis() as i64);
        // Sessions never cross midnight.
        if let Some(midnight) = day
            .and_time(NaiveTime::MIN)
            .and_local_timezone(Local)
            .earliest()
        {
            from = from.max(midnight);
        }

        if self
            .last_app
            .as_deref()
            .is_some_and(|last| !last.eq_ignore_ascii_case(app))
        {
            self.pending.entry(day).or_default().switches += 1;
        }
        self.last_app = Some(app.to_owned());

        let gap_secs = i64::try_from(self.config.session_merge_gap_secs).unwrap_or(i64::MAX);
        let max_gap_ms = gap_secs
            .saturating_mul(1000)
            .saturating_add(GAP_TOLERANCE_MS);
        let latest = self
            .sessions
            .iter_mut()
            .rev()
            .find(|session| session.day == day && session.app.eq_ignore_ascii_case(app));
        match latest {
            Some(session) if (from - session.end).num_milliseconds() <= max_gap_ms => {
                session.end = session.end.max(now);
                session.duration += delta;
                session.dirty = true;
            }
            _ => self.sessions.push(Tracked {
                id: None,
                app: app.to_owned(),
                day,
                start: from,
                end: now,
                duration: delta,
                dirty: true,
            }),
        }
    }

    /// Writes everything pending to the database. On failure it is kept for the next attempt.
    pub fn flush(&mut self) -> Result<()> {
        self.last_flush = self.last_poll;
        let result = self.write_pending();
        // Only another write can clear a write problem.
        self.last_error = result.as_ref().err().map(|error| format!("{error:#}"));
        result
    }

    fn write_pending(&mut self) -> Result<()> {
        let dirty: Vec<usize> = (0..self.sessions.len())
            .filter(|&i| self.sessions[i].dirty)
            .collect();
        let rows: Vec<SessionRow> = dirty.iter().map(|&i| self.sessions[i].row()).collect();
        let deltas: Vec<(NaiveDate, DayStats)> = self
            .pending
            .iter()
            .map(|(day, pending)| {
                let stats = DayStats {
                    afk_secs: pending.afk.as_secs() as i64,
                    switch_count: pending.switches,
                };
                (*day, stats)
            })
            .filter(|(_, stats)| *stats != DayStats::default())
            .collect();

        if !rows.is_empty() || !deltas.is_empty() {
            let ids = self.db.write_batch(&rows, &deltas)?;
            for (&index, id) in dirty.iter().zip(ids) {
                self.sessions[index].id = Some(id);
                self.sessions[index].dirty = false;
            }
            for (day, written) in deltas {
                if let Some(pending) = self.pending.get_mut(&day) {
                    // Fractions of a second stay pending.
                    pending.afk -= Duration::from_secs(written.afk_secs as u64);
                    pending.switches -= written.switch_count;
                }
            }
            self.pending
                .retain(|_, pending| !pending.afk.is_zero() || pending.switches != 0);
        }

        // Forget sessions that can no longer be continued.
        if let Some(now) = self.last_seen {
            let keep = self.config.session_merge_gap_secs + MAX_TICK_GAP.as_secs();
            self.sessions.retain(|session| {
                session.dirty || (now - session.end).num_seconds() <= keep as i64
            });
        }
        Ok(())
    }

    /// Writes pending data, then creates the report files.
    pub fn generate_report(
        &mut self,
        dir: &Path,
        period: Period,
        now: DateTime<Local>,
    ) -> Result<ReportRow> {
        self.flush()?;
        report::generate(&mut self.db, &self.config, dir, period, now)
    }

    /// Stored data for one day merged with what has not been written yet.
    pub fn day_snapshot(&self, day: NaiveDate) -> Result<(Vec<SessionRow>, DayStats)> {
        let mut rows = self.db.sessions_between(day, day)?;
        for session in self.sessions.iter().filter(|session| session.day == day) {
            let row = session.row();
            let stored = row
                .id
                .and_then(|id| rows.iter_mut().find(|stored| stored.id == Some(id)));
            match stored {
                Some(stored) => *stored = row,
                None => rows.push(row),
            }
        }
        rows.retain(|row| !self.config.is_blacklisted(&row.app_name));
        rows.sort_by_key(|row| row.start_at);

        let mut stats = self.db.stats_between(day, day)?;
        if let Some(pending) = self.pending.get(&day) {
            stats.afk_secs += pending.afk.as_secs() as i64;
            stats.switch_count += pending.switches;
        }
        Ok((rows, stats))
    }
}

#[cfg(test)]
mod tests;
