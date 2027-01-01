//! Deleting history older than a date, on request.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use chrono::{Days, NaiveDate};

use crate::{db::Db, export, report};

/// Where the files made from the history are.
#[derive(Debug, Clone, Copy)]
pub struct Folders<'a> {
    pub reports: &'a Path,
    pub exports: &'a Path,
}

/// The first day that is kept when deleting history older than `keep_days`.
/// It is a Monday, so that no week is left half deleted.
pub fn cutoff(today: NaiveDate, keep_days: u64) -> NaiveDate {
    report::week_bounds(today - Days::new(keep_days)).0
}

/// How many days with data are older than `before`.
pub fn old_days(db: &Db, before: NaiveDate) -> Result<usize> {
    Ok(db.data_days()?.iter().filter(|&&day| day < before).count())
}

/// Removes everything recorded before `before`, a Monday. With `files`, the reports and CSV
/// exports of that time are deleted too.
pub fn delete_before(db: &mut Db, before: NaiveDate, files: Option<Folders>) -> Result<()> {
    // Files first: if one is locked, the history is still there and the button works again.
    if let Some(folders) = files {
        delete_reports(db, before, folders.reports)?;
        delete_exports(before, folders.exports)?;
    }
    db.delete_before(before)
}

/// The first day of a stored report period, `YYYY-MM-DD` or `YYYY-Www`.
fn first_day(period: &str) -> Option<NaiveDate> {
    period
        .parse()
        .ok()
        .or_else(|| NaiveDate::parse_from_str(&format!("{period}-1"), "%G-W%V-%u").ok())
}

fn remove_if_there(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("could not delete {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn delete_reports(db: &mut Db, before: NaiveDate, folder: &Path) -> Result<()> {
    for row in db.reports()? {
        if first_day(&row.period).is_some_and(|day| day < before) {
            remove_if_there(&folder.join(&row.md_file))?;
            remove_if_there(&folder.join(&row.json_file))?;
            db.forget_report(row.id)?;
        }
    }
    Ok(())
}

/// Removes the old exports. Only files that ChronoLog writes are touched, and a folder goes
/// only once it is empty.
fn delete_exports(before: NaiveDate, root: &Path) -> Result<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let folder: PathBuf = entry?.path();
        let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        // `label` or `label (2)`.
        let label = name.split(" (").next().unwrap_or(name).to_owned();
        // An export of everything holds old days too.
        let old = label == "all" || first_day(&label).is_some_and(|day| day < before);
        if !old || !folder.is_dir() {
            continue;
        }
        for table in export::TABLES {
            remove_if_there(&folder.join(format!("{label}_{table}.csv")))?;
        }
        // Fails, on purpose, when the user put something else in it.
        let _ = fs::remove_dir(&folder);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
