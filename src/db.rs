//! SQLite schema and migrations, range queries and the report ID counter.

use std::{path::Path, time::Duration};

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use rusqlite::{params, types::Type, Connection, Row, TransactionBehavior};

/// Schema version stored in `PRAGMA user_version`.
const VERSION: i64 = 2;

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id            INTEGER PRIMARY KEY,
    app_name      TEXT    NOT NULL,
    day           TEXT    NOT NULL,  -- local calendar day, YYYY-MM-DD
    start_at      INTEGER NOT NULL,  -- unix seconds
    end_at        INTEGER NOT NULL,
    duration_secs INTEGER NOT NULL   -- focused time only
);
CREATE INDEX IF NOT EXISTS idx_sessions_day ON sessions(day);

CREATE TABLE IF NOT EXISTS daily_stats (
    day          TEXT PRIMARY KEY,
    afk_secs     INTEGER NOT NULL DEFAULT 0,
    switch_count INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS reports (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL CHECK (kind IN ('daily', 'weekly')),
    period     TEXT    NOT NULL,     -- YYYY-MM-DD or YYYY-Www
    created_at INTEGER NOT NULL,
    md_file    TEXT    NOT NULL,
    json_file  TEXT    NOT NULL
);
";

/// Added by version 2. Existing rows keep NULL in the new columns.
const V2_SESSION_COLUMNS: [&str; 2] = ["product", "site"];
const SCHEMA_V2: &str = "
CREATE TABLE IF NOT EXISTS background_audio (
    day      TEXT    NOT NULL,
    app_name TEXT    NOT NULL COLLATE NOCASE,
    product  TEXT    NOT NULL DEFAULT '',  -- empty when there is none
    secs     INTEGER NOT NULL,
    PRIMARY KEY (day, app_name, product)
);
";

/// Brings the database to `VERSION` in one transaction.
/// Every step can be repeated, because v1 sets the version back to 1 each time it starts.
fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > VERSION {
        bail!("the database was written by a newer version of ChronoLog");
    }
    if version == VERSION {
        return Ok(());
    }
    if version < 1 {
        tx.execute_batch(SCHEMA_V1)?;
    }
    for column in V2_SESSION_COLUMNS {
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('sessions') WHERE name = ?1)",
            [column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {column} TEXT"))?;
        }
    }
    tx.execute_batch(SCHEMA_V2)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: Option<i64>,
    /// Executable file name, such as `chrome.exe`.
    pub app_name: String,
    /// Product name of a browser, such as `Helium`.
    pub product: Option<String>,
    /// Name from the browser rule that matched, never the window title itself.
    pub site: Option<String>,
    /// Local calendar day the session belongs to.
    pub day: NaiveDate,
    /// Unix seconds.
    pub start_at: i64,
    pub end_at: i64,
    /// Focused time only; can be shorter than `end_at - start_at` after a merge.
    pub duration_secs: i64,
}

/// Seconds a program had an active audio session while another program was focused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioRow {
    pub app_name: String,
    pub product: Option<String>,
    pub secs: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DayStats {
    pub afk_secs: i64,
    pub switch_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRow {
    pub id: i64,
    pub kind: String,
    pub period: String,
    pub created_at: i64,
    pub md_file: String,
    pub json_file: String,
}

pub struct Db {
    conn: Connection,
}

fn session_from_row(row: &Row) -> rusqlite::Result<SessionRow> {
    let day: String = row.get(4)?;
    let day = day.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
    })?;
    Ok(SessionRow {
        id: row.get(0)?,
        app_name: row.get(1)?,
        product: row.get(2)?,
        site: row.get(3)?,
        day,
        start_at: row.get(5)?,
        end_at: row.get(6)?,
        duration_secs: row.get(7)?,
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("could not open the database {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Writes sessions, per-day counters and background audio in one transaction.
    /// Returns the row ID of every session, in input order.
    pub fn write_batch(
        &mut self,
        sessions: &[SessionRow],
        deltas: &[(NaiveDate, DayStats)],
        audio: &[(NaiveDate, AudioRow)],
    ) -> Result<Vec<i64>> {
        let tx = self.conn.transaction()?;
        let mut ids = Vec::with_capacity(sessions.len());
        for session in sessions {
            // A NULL id makes SQLite assign one; an existing id updates that row.
            tx.execute(
                "INSERT INTO sessions
                    (id, app_name, product, site, day, start_at, end_at, duration_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                    end_at = excluded.end_at, duration_secs = excluded.duration_secs",
                params![
                    session.id,
                    session.app_name,
                    session.product,
                    session.site,
                    session.day.to_string(),
                    session.start_at,
                    session.end_at,
                    session.duration_secs
                ],
            )?;
            ids.push(session.id.unwrap_or_else(|| tx.last_insert_rowid()));
        }
        for (day, delta) in deltas {
            tx.execute(
                "INSERT INTO daily_stats (day, afk_secs, switch_count) VALUES (?1, ?2, ?3)
                 ON CONFLICT(day) DO UPDATE SET
                    afk_secs = afk_secs + excluded.afk_secs,
                    switch_count = switch_count + excluded.switch_count",
                params![day.to_string(), delta.afk_secs, delta.switch_count],
            )?;
        }
        for (day, row) in audio {
            tx.execute(
                "INSERT INTO background_audio (day, app_name, product, secs)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(day, app_name, product) DO UPDATE SET secs = secs + excluded.secs",
                params![
                    day.to_string(),
                    row.app_name,
                    row.product.as_deref().unwrap_or_default(),
                    row.secs
                ],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Sessions whose day is within `from..=to`, ordered by start time.
    pub fn sessions_between(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<SessionRow>> {
        let mut statement = self.conn.prepare(
            "SELECT id, app_name, product, site, day, start_at, end_at, duration_secs FROM sessions
             WHERE day BETWEEN ?1 AND ?2 ORDER BY start_at, id",
        )?;
        let rows = statement.query_map([from.to_string(), to.to_string()], session_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Background audio per program for `from..=to`, longest first.
    pub fn audio_between(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<AudioRow>> {
        let mut statement = self.conn.prepare(
            "SELECT app_name, NULLIF(product, ''), SUM(secs) AS total FROM background_audio
             WHERE day BETWEEN ?1 AND ?2
             GROUP BY app_name, product ORDER BY total DESC, app_name, product",
        )?;
        let rows = statement.query_map([from.to_string(), to.to_string()], |row| {
            Ok(AudioRow {
                app_name: row.get(0)?,
                product: row.get(1)?,
                secs: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Days with at least one session, oldest first, each with the end of its last one.
    pub fn activity_days(&self) -> Result<Vec<(NaiveDate, i64)>> {
        let mut statement = self
            .conn
            .prepare("SELECT day, MAX(end_at) FROM sessions GROUP BY day ORDER BY day")?;
        let days = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        days.map(|day| {
            let (day, end) = day?;
            Ok((day.parse()?, end))
        })
        .collect()
    }

    /// Days with anything recorded, oldest first.
    pub fn data_days(&self) -> Result<Vec<NaiveDate>> {
        let mut statement = self.conn.prepare(
            "SELECT day FROM sessions UNION SELECT day FROM daily_stats
             UNION SELECT day FROM background_audio ORDER BY day",
        )?;
        let days = statement.query_map([], |row| row.get::<_, String>(0))?;
        days.map(|day| Ok(day?.parse()?)).collect()
    }

    /// Deletes everything recorded before `before` and rewrites the file, so that the deleted
    /// rows cannot be recovered from it.
    pub fn delete_before(&mut self, before: NaiveDate) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["sessions", "daily_stats", "background_audio"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE day < ?1"),
                [before.to_string()],
            )?;
        }
        tx.commit()?;
        self.conn.execute_batch("VACUUM")?;
        Ok(())
    }

    /// Removes a report from the list. Its number is not used again.
    pub fn forget_report(&mut self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM reports WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Summed counters for `from..=to`.
    pub fn stats_between(&self, from: NaiveDate, to: NaiveDate) -> Result<DayStats> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(afk_secs), 0), COALESCE(SUM(switch_count), 0)
             FROM daily_stats WHERE day BETWEEN ?1 AND ?2",
            [from.to_string(), to.to_string()],
            |row| {
                Ok(DayStats {
                    afk_secs: row.get(0)?,
                    switch_count: row.get(1)?,
                })
            },
        )?)
    }

    /// Reserves the next report ID and records the files returned by `write`.
    /// `write` returns `None` when files for that ID already exist, to try the next one.
    pub fn create_report(
        &mut self,
        kind: &str,
        period: &str,
        created_at: i64,
        mut write: impl FnMut(i64) -> Result<Option<(String, String)>>,
    ) -> Result<ReportRow> {
        let tx = self.conn.transaction()?;
        for _ in 0..10_000 {
            tx.execute(
                "INSERT INTO reports (kind, period, created_at, md_file, json_file)
                 VALUES (?1, ?2, ?3, '', '')",
                params![kind, period, created_at],
            )?;
            let id = tx.last_insert_rowid();
            let Some((md_file, json_file)) = write(id)? else {
                tx.execute("DELETE FROM reports WHERE id = ?1", [id])?;
                continue;
            };
            tx.execute(
                "UPDATE reports SET md_file = ?1, json_file = ?2 WHERE id = ?3",
                params![md_file, json_file, id],
            )?;
            tx.commit()?;
            return Ok(ReportRow {
                id,
                kind: kind.to_owned(),
                period: period.to_owned(),
                created_at,
                md_file,
                json_file,
            });
        }
        bail!("could not find a free report ID; move old files out of the reports folder")
    }

    /// All reports, newest first.
    pub fn reports(&self) -> Result<Vec<ReportRow>> {
        let mut statement = self.conn.prepare(
            "SELECT id, kind, period, created_at, md_file, json_file FROM reports
             ORDER BY id DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(ReportRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                period: row.get(2)?,
                created_at: row.get(3)?,
                md_file: row.get(4)?,
                json_file: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests;
