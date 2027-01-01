//! Windows polling, AFK rules, the session merge, background audio and batched writes.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::Result;
use chrono::{DateTime, Local, NaiveDate, NaiveTime};

use crate::{
    cleanup::{self, Folders},
    config::Config,
    db::{AudioRow, DayStats, Db, ReportRow, SessionRow},
    export::{self, CsvStyle},
    report::{self, Period},
};

mod probe;
pub use probe::Probe;

pub const POLL_INTERVAL: Duration = Duration::from_secs(3);
const FLUSH_INTERVAL: Duration = Duration::from_secs(60);
/// A longer pause between two polls means the PC slept or stalled; that time is not counted.
const MAX_TICK_GAP: Duration = Duration::from_secs(15);
/// How long to wait before trying failed automatic reports again.
const REPORT_RETRY: Duration = Duration::from_secs(600);
/// Tolerance for jitter between the wall clock and the monotonic clock.
const GAP_TOLERANCE_MS: i64 = 1000;

/// A running program. Browsers carry their product name, as several share an executable name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub product: Option<String>,
}

/// Lower-cased executable name and product.
type ProgramKey = (String, Option<String>);

impl Program {
    /// Equal for the same program, whatever the letter case of its executable.
    fn key(name: &str, product: Option<&str>) -> ProgramKey {
        (name.to_lowercase(), product.map(str::to_owned))
    }
}

/// One observation of the desktop.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    /// Executable name of the focused window, if any.
    pub app: Option<String>,
    /// Product name of the focused program, if it is a browser.
    pub product: Option<String>,
    /// Name from the browser rule matching the focused window.
    pub site: Option<String>,
    /// Programs with an active audio session, focused or not.
    pub background_audio: Vec<Program>,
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
    product: Option<String>,
    site: Option<String>,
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
            product: self.product.clone(),
            site: self.site.clone(),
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
    /// Why the last automatic report failed, shown in the window.
    pub report_error: Option<String>,
    /// The date for which no automatic report is left to make.
    reports_checked: Option<NaiveDate>,
    report_failed_at: Option<Instant>,
    config: Config,
    paused: bool,
    sessions: Vec<Tracked>,
    pending: BTreeMap<NaiveDate, Pending>,
    /// Background audio not yet written, by day and `Program::key`.
    pending_audio: BTreeMap<(NaiveDate, ProgramKey), (String, Duration)>,
    last_program: Option<ProgramKey>,
    last_poll: Option<Instant>,
    last_flush: Option<Instant>,
    last_seen: Option<DateTime<Local>>,
}

impl Engine {
    pub fn new(db: Db, config: Config) -> Self {
        Self {
            db,
            last_error: None,
            report_error: None,
            reports_checked: None,
            report_failed_at: None,
            config,
            paused: false,
            sessions: Vec::new(),
            pending: BTreeMap::new(),
            pending_audio: BTreeMap::new(),
            last_program: None,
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
                self.record(app, &sample, now, delta);
            }
            // A separate metric: it is counted whether or not the user is away.
            self.record_audio(&sample, now.date_naive(), delta);
        }

        if mono.saturating_duration_since(last_flush) >= FLUSH_INTERVAL {
            self.flush()?;
        }
        Ok(())
    }

    fn record_audio(&mut self, sample: &Sample, day: NaiveDate, delta: Duration) {
        let focused = sample
            .app
            .as_deref()
            .map(|app| Program::key(app, sample.product.as_deref()));
        let mut counted = BTreeSet::new();
        for program in &sample.background_audio {
            let key = Program::key(&program.name, program.product.as_deref());
            if Some(&key) == focused.as_ref()
                || self.config.is_blacklisted(&program.name)
                || !counted.insert(key.clone())
            {
                continue;
            }
            let entry = self
                .pending_audio
                .entry((day, key))
                .or_insert_with(|| (program.name.clone(), Duration::ZERO));
            entry.1 += delta;
        }
    }

    fn record(&mut self, app: &str, sample: &Sample, now: DateTime<Local>, delta: Duration) {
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

        // Changing tabs changes the site, not the program, so it is not a switch.
        let program = Program::key(app, sample.product.as_deref());
        if self
            .last_program
            .as_ref()
            .is_some_and(|last| *last != program)
        {
            self.pending.entry(day).or_default().switches += 1;
        }
        self.last_program = Some(program);

        let gap_secs = i64::try_from(self.config.session_merge_gap_secs).unwrap_or(i64::MAX);
        let max_gap_ms = gap_secs
            .saturating_mul(1000)
            .saturating_add(GAP_TOLERANCE_MS);
        let latest = self.sessions.iter_mut().rev().find(|session| {
            session.day == day
                && session.app.eq_ignore_ascii_case(app)
                && session.product == sample.product
                && session.site == sample.site
        });
        match latest {
            Some(session) if (from - session.end).num_milliseconds() <= max_gap_ms => {
                session.end = session.end.max(now);
                session.duration += delta;
                session.dirty = true;
            }
            _ => self.sessions.push(Tracked {
                id: None,
                app: app.to_owned(),
                product: sample.product.clone(),
                site: sample.site.clone(),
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
        let audio: Vec<(NaiveDate, AudioRow)> = self
            .pending_audio
            .iter()
            .map(|((day, key), (name, time))| (*day, audio_row(name, key, *time)))
            .filter(|(_, row)| row.secs > 0)
            .collect();

        if !rows.is_empty() || !deltas.is_empty() || !audio.is_empty() {
            let ids = self.db.write_batch(&rows, &deltas, &audio)?;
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
            for (day, row) in audio {
                let key = (day, Program::key(&row.app_name, row.product.as_deref()));
                if let Some((_, time)) = self.pending_audio.get_mut(&key) {
                    *time -= Duration::from_secs(row.secs as u64);
                }
            }
            self.pending_audio.retain(|_, (_, time)| !time.is_zero());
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

    /// Writes pending data, then exports `period`, or everything, as CSV files.
    pub fn export_csv(
        &mut self,
        root: &Path,
        period: Option<Period>,
        style: CsvStyle,
    ) -> Result<PathBuf> {
        self.flush()?;
        export::export(&self.db, &self.config, root, period, style)
    }

    /// Writes pending data, then deletes the history older than `before`.
    pub fn delete_history(&mut self, before: NaiveDate, files: Option<Folders>) -> Result<()> {
        self.flush()?;
        // What could still be written back belongs to recent sessions only.
        self.sessions.retain(|session| session.day >= before);
        cleanup::delete_before(&mut self.db, before, files)
    }

    /// Creates the reports of finished days and weeks once the date has changed.
    /// Cheap to call on every poll.
    pub fn auto_report(&mut self, dir: &Path, now: DateTime<Local>, mono: Instant) {
        let today = now.date_naive();
        let failed_recently = self
            .report_failed_at
            .is_some_and(|at| mono.saturating_duration_since(at) < REPORT_RETRY);
        if self.reports_checked == Some(today) || failed_recently {
            return;
        }
        match self.generate_due_reports(dir, now) {
            Ok(()) => {
                self.reports_checked = Some(today);
                self.report_failed_at = None;
                self.report_error = None;
            }
            Err(error) => {
                self.report_failed_at = Some(mono);
                self.report_error = Some(format!("{error:#}"));
            }
        }
    }

    fn generate_due_reports(&mut self, dir: &Path, now: DateTime<Local>) -> Result<()> {
        self.flush()?;
        let days = self.db.activity_days()?;
        let reports = self.db.reports()?;
        for period in report::due_periods(&days, &reports, now.date_naive()) {
            report::generate(&mut self.db, &self.config, dir, period, now)?;
        }
        Ok(())
    }

    /// Stored background audio for one day plus what has not been written yet, longest first.
    pub fn day_audio(&self, day: NaiveDate) -> Result<Vec<AudioRow>> {
        let mut rows = self.db.audio_between(day, day)?;
        for ((pending_day, key), (name, time)) in &self.pending_audio {
            if *pending_day != day {
                continue;
            }
            let pending = audio_row(name, key, *time);
            match rows
                .iter_mut()
                .find(|row| Program::key(&row.app_name, row.product.as_deref()) == *key)
            {
                Some(row) => row.secs += pending.secs,
                None => rows.push(pending),
            }
        }
        rows.retain(|row| row.secs > 0 && !self.config.is_blacklisted(&row.app_name));
        rows.sort_by_key(|row| std::cmp::Reverse(row.secs));
        Ok(rows)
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

fn audio_row(name: &str, key: &ProgramKey, time: Duration) -> AudioRow {
    AudioRow {
        app_name: name.to_owned(),
        product: key.1.clone(),
        secs: time.as_secs() as i64,
    }
}

#[cfg(test)]
mod tests;
