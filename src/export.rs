//! CSV export for spreadsheets: one table per file, one fact per row.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use chrono::NaiveDate;
use windows::{
    core::PCWSTR,
    Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_SLIST},
};

use crate::{
    config::Config,
    db::Db,
    report::{self, DailyReport, Period},
};

/// The tables of an export, as used in the file names.
pub const TABLES: [&str; 4] = ["days", "apps", "timeline", "background_audio"];

/// How the spreadsheet on this PC expects to read a CSV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvStyle {
    pub separator: char,
    pub decimal: char,
}

impl CsvStyle {
    /// The list separator and decimal mark from the Windows regional settings.
    pub fn system() -> Self {
        let read = |kind| {
            let mut buffer = [0u16; 8];
            // SAFETY: a null name means the user's locale; the buffer length is passed with it.
            let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut buffer)) };
            // The returned length includes the terminating zero.
            String::from_utf16_lossy(&buffer[..(length.max(1) - 1) as usize])
        };
        Self::from_settings(&read(LOCALE_SLIST), &read(LOCALE_SDECIMAL))
    }

    fn from_settings(list: &str, decimal: &str) -> Self {
        let decimal = if decimal == "," { ',' } else { '.' };
        let separator = match list.chars().next() {
            Some(separator) if separator != decimal => separator,
            _ if decimal == ',' => ';',
            _ => ',',
        };
        Self { separator, decimal }
    }

    fn number(self, value: f64, places: usize) -> String {
        format!("{value:.places$}").replace('.', &self.decimal.to_string())
    }

    /// Quotes where needed, and keeps a name from being read as a formula.
    fn field(self, text: &str) -> String {
        let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            format!("'{text}")
        } else {
            text.to_owned()
        };
        if text.contains([self.separator, '"', '\r', '\n']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    }
}

/// `h:mm:ss`, which spreadsheets read as a duration that can be summed.
fn clock(secs: i64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

struct Table {
    name: &'static str,
    style: CsvStyle,
    text: String,
}

impl Table {
    fn new(name: &'static str, style: CsvStyle, header: &[&str]) -> Self {
        let mut table = Self {
            name,
            style,
            // The byte order mark makes Excel read the file as UTF-8.
            text: "\u{feff}".to_owned(),
        };
        table.row(header.iter().map(|title| title.to_string()).collect());
        table
    }

    fn row(&mut self, fields: Vec<String>) {
        let fields: Vec<String> = fields.iter().map(|text| self.style.field(text)).collect();
        self.text
            .push_str(&fields.join(&self.style.separator.to_string()));
        self.text.push_str("\r\n");
    }
}

/// The days with data in `period`, each as its daily report.
fn days(db: &Db, config: &Config, period: Option<Period>) -> Result<Vec<(NaiveDate, DailyReport)>> {
    let range = period.map(|period| match period {
        Period::Day(date) => (date, date),
        Period::Week(date) => report::week_bounds(date),
    });
    db.data_days()?
        .into_iter()
        .filter(|day| range.is_none_or(|(from, to)| (from..=to).contains(day)))
        .map(|day| {
            let rows = db.sessions_between(day, day)?;
            let stats = db.stats_between(day, day)?;
            let audio = db.audio_between(day, day)?;
            let report = report::build_daily(config, day, &rows, stats, &audio);
            Ok((day, report))
        })
        .collect()
}

fn tables(days: &[(NaiveDate, DailyReport)], style: CsvStyle) -> [Table; 4] {
    let mut totals = Table::new(
        TABLES[0],
        style,
        &[
            "Date",
            "Weekday",
            "Week",
            "Active time",
            "Active hours",
            "AFK time",
            "AFK hours",
            "App switches",
            "Most used app",
        ],
    );
    let mut apps = Table::new(
        TABLES[1],
        style,
        &[
            "Date",
            "Week",
            "App",
            "Program",
            "Website",
            "Time",
            "Hours",
            "Share (%)",
            "Sessions",
        ],
    );
    let mut timeline = Table::new(
        TABLES[2],
        style,
        &[
            "Date", "Week", "Start", "End", "Duration", "Minutes", "App", "Program", "Website",
        ],
    );
    let mut audio = Table::new(
        TABLES[3],
        style,
        &["Date", "Week", "App", "Program", "Time", "Hours"],
    );
    let hours = |secs: i64| style.number(secs as f64 / 3600.0, 2);

    for (day, report) in days {
        let (date, week) = (day.to_string(), report::week_label(*day));
        totals.row(vec![
            date.clone(),
            day.format("%A").to_string(),
            week.clone(),
            clock(report.totals.active_secs),
            hours(report.totals.active_secs),
            clock(report.totals.afk_secs),
            hours(report.totals.afk_secs),
            report.totals.app_switches.to_string(),
            report
                .apps
                .first()
                .map(|app| app.display_name.clone())
                .unwrap_or_default(),
        ]);
        for app in &report.apps {
            apps.row(vec![
                date.clone(),
                week.clone(),
                app.display_name.clone(),
                app.app_name.clone(),
                app.site.clone().unwrap_or_default(),
                clock(app.total_secs),
                hours(app.total_secs),
                style.number(app.percent, 1),
                app.sessions.to_string(),
            ]);
        }
        for interval in &report.timeline {
            timeline.row(vec![
                date.clone(),
                week.clone(),
                interval.start.clone(),
                interval.end.clone(),
                clock(interval.duration_secs),
                style.number(interval.duration_secs as f64 / 60.0, 2),
                interval.display_name.clone(),
                interval.app_name.clone(),
                interval.site.clone().unwrap_or_default(),
            ]);
        }
        for entry in &report.background_audio {
            audio.row(vec![
                date.clone(),
                week.clone(),
                entry.display_name.clone(),
                entry.app_name.clone(),
                clock(entry.total_secs),
                hours(entry.total_secs),
            ]);
        }
    }
    [totals, apps, timeline, audio]
}

/// Creates `root/label`, or `root/label (2)` and so on, so nothing is ever overwritten.
fn new_folder(root: &Path, label: &str) -> Result<PathBuf> {
    fs::create_dir_all(root).with_context(|| format!("could not create {}", root.display()))?;
    let mut name = label.to_owned();
    for attempt in 2.. {
        let folder = root.join(&name);
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                name = format!("{label} ({attempt})");
            }
            Err(error) => {
                return Err(error).with_context(|| format!("could not create {}", folder.display()))
            }
        }
    }
    unreachable!("the attempts never run out")
}

/// Writes the four tables of `period`, or of everything for `None`, into a new folder
/// under `root` and returns that folder.
pub fn export(
    db: &Db,
    config: &Config,
    root: &Path,
    period: Option<Period>,
    style: CsvStyle,
) -> Result<PathBuf> {
    let label = match period {
        Some(Period::Day(date)) => date.to_string(),
        Some(Period::Week(date)) => report::week_label(date),
        None => "all".to_owned(),
    };
    let days = days(db, config, period)?;
    let folder = new_folder(root, &label)?;
    for table in tables(&days, style) {
        let path = folder.join(format!("{label}_{}.csv", table.name));
        fs::write(&path, table.text)
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(folder)
}

#[cfg(test)]
mod tests;
