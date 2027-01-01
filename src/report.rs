//! Daily and weekly reports, written as a linked Markdown and JSON pair.

use std::{collections::BTreeMap, fmt::Write as _, fs, io::Write as _, path::Path};

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, SecondsFormat, TimeZone};
use serde::Serialize;

use crate::{
    config::Config,
    db::{AudioRow, DayStats, Db, ReportRow, SessionRow},
};

const TOP_APPS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day(NaiveDate),
    /// The ISO week containing this date.
    Week(NaiveDate),
}

#[derive(Debug, Serialize)]
pub struct AppEntry {
    pub app_name: String,
    pub product: Option<String>,
    pub site: Option<String>,
    pub display_name: String,
    pub total_secs: i64,
    pub total: String,
    pub percent: f64,
    pub sessions: usize,
}

#[derive(Debug, Serialize)]
pub struct Interval {
    pub start: String,
    pub end: String,
    pub start_at: String,
    pub end_at: String,
    pub duration_secs: i64,
    pub duration: String,
    pub app_name: String,
    pub product: Option<String>,
    pub site: Option<String>,
    pub display_name: String,
}

#[derive(Debug, Serialize)]
pub struct AudioEntry {
    pub app_name: String,
    pub product: Option<String>,
    pub display_name: String,
    pub total_secs: i64,
    pub total: String,
}

#[derive(Debug, Serialize)]
pub struct DailyTotals {
    pub active_secs: i64,
    pub active: String,
    pub afk_secs: i64,
    pub afk: String,
    pub app_switches: i64,
}

#[derive(Debug, Serialize)]
pub struct DailyReport {
    pub report_id: i64,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub date: String,
    pub generated_at: String,
    pub totals: DailyTotals,
    pub apps: Vec<AppEntry>,
    pub timeline: Vec<Interval>,
    /// Not part of the active time.
    pub background_audio: Vec<AudioEntry>,
}

#[derive(Debug, Serialize)]
pub struct WeeklyTotals {
    pub active_secs: i64,
    pub active: String,
    pub active_hours: f64,
    pub afk_secs: i64,
    pub afk: String,
    pub app_switches: i64,
    pub days_with_activity: i64,
    pub daily_average_secs: i64,
    pub daily_average: String,
}

#[derive(Debug, Serialize)]
pub struct DayTotal {
    pub date: String,
    pub active_secs: i64,
    pub active: String,
}

#[derive(Debug, Serialize)]
pub struct WeeklyApp {
    #[serde(flatten)]
    pub entry: AppEntry,
    pub hours: f64,
    pub previous_secs: i64,
    pub delta_secs: i64,
    pub delta_percent: Option<f64>,
    pub delta: String,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub previous_week: String,
    pub previous_active_secs: i64,
    pub delta_secs: i64,
    pub delta_percent: Option<f64>,
    pub delta: String,
}

#[derive(Debug, Serialize)]
pub struct WeeklyReport {
    pub report_id: i64,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub week: String,
    pub start_date: String,
    pub end_date: String,
    pub generated_at: String,
    pub week_in_progress: bool,
    pub totals: WeeklyTotals,
    pub days: Vec<DayTotal>,
    pub top_apps: Vec<WeeklyApp>,
    pub comparison: Comparison,
    /// Not part of the active time.
    pub background_audio: Vec<AudioEntry>,
}

pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (hours, minutes) = (secs / 3600, secs % 3600 / 60);
    match secs {
        0 => "0m".to_owned(),
        1..=59 => format!("{secs}s"),
        _ if hours == 0 => format!("{minutes}m"),
        _ => format!("{hours}h {minutes}m"),
    }
}

fn percent_change(current: i64, previous: i64) -> Option<f64> {
    (previous != 0).then(|| round1((current - previous) as f64 * 100.0 / previous as f64))
}

/// Absolute and percentage change, such as `+2h 15m (+18%)`.
pub fn format_delta(current: i64, previous: i64) -> String {
    let difference = current - previous;
    let sign = match difference.signum() {
        1 => "+",
        -1 => "-",
        _ => "",
    };
    let amount = format!("{sign}{}", format_duration(difference.abs()));
    if previous == 0 {
        return if current == 0 {
            amount
        } else {
            format!("{amount} (new)")
        };
    }
    match (difference as f64 * 100.0 / previous as f64).round() as i64 {
        0 => format!("{amount} (0%)"),
        percent => format!("{amount} ({percent:+}%)"),
    }
}

/// ISO week label such as `2026-W51`.
pub fn week_label(date: NaiveDate) -> String {
    let week = date.iso_week();
    format!("{}-W{:02}", week.year(), week.week())
}

/// Monday and Sunday of the ISO week containing `date`.
pub fn week_bounds(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let monday = date - Days::new(date.weekday().num_days_from_monday().into());
    (monday, monday + Days::new(6))
}

/// Finished days and weeks with activity that still lack a complete report, in the order they
/// ended. `days` holds the end of each day's last session. A week is identified by its Monday.
///
/// A report is complete if nothing was recorded after it was made. Comparing instants, not
/// calendar dates, keeps this true when the PC changes time zone.
pub fn due_periods(
    days: &[(NaiveDate, i64)],
    reports: &[ReportRow],
    today: NaiveDate,
) -> Vec<Period> {
    let missing = |kind: &str, label: String, last_end: i64| {
        !reports.iter().any(|report| {
            report.kind == kind && report.period == label && report.created_at >= last_end
        })
    };
    // The latest activity of each week, by Monday.
    let mut weeks = BTreeMap::new();
    for &(day, end) in days {
        let last_end = weeks.entry(week_bounds(day).0).or_insert(end);
        *last_end = end.max(*last_end);
    }
    // Keyed by last day; a day sorts before the week ending with it.
    let mut due = BTreeMap::new();
    for &(day, end) in days {
        if day < today && missing("daily", day.to_string(), end) {
            due.insert((day, 0), Period::Day(day));
        }
    }
    for (monday, end) in weeks {
        let sunday = week_bounds(monday).1;
        if sunday < today && missing("weekly", week_label(monday), end) {
            due.insert((sunday, 1), Period::Week(monday));
        }
    }
    due.into_values().collect()
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn tracked<'a>(config: &'a Config, rows: &'a [SessionRow]) -> impl Iterator<Item = &'a SessionRow> {
    rows.iter()
        .filter(|row| row.duration_secs > 0 && !config.is_blacklisted(&row.app_name))
}

/// What one ranking entry stands for: executable, product and site.
type AppKey = (String, Option<String>, Option<String>);

fn app_key(app: &str, product: &Option<String>, site: &Option<String>) -> AppKey {
    (app.to_lowercase(), product.clone(), site.clone())
}

impl AppEntry {
    fn key(&self) -> AppKey {
        app_key(&self.app_name, &self.product, &self.site)
    }

    /// Whether `row` is part of this entry.
    pub fn covers(&self, row: &SessionRow) -> bool {
        self.key() == app_key(&row.app_name, &row.product, &row.site)
    }
}

fn label(config: &Config, row: &SessionRow) -> String {
    config.label(&row.app_name, row.product.as_deref(), row.site.as_deref())
}

/// Totals per program and site, longest first.
pub fn rank_apps(config: &Config, rows: &[SessionRow]) -> Vec<AppEntry> {
    let mut apps: BTreeMap<AppKey, (&SessionRow, i64, usize)> = BTreeMap::new();
    for row in tracked(config, rows) {
        let app = apps
            .entry(app_key(&row.app_name, &row.product, &row.site))
            .or_insert((row, 0, 0));
        app.1 += row.duration_secs;
        app.2 += 1;
    }
    let active: i64 = apps.values().map(|app| app.1).sum();
    let mut ranking: Vec<AppEntry> = apps
        .into_values()
        .map(|(row, total_secs, sessions)| AppEntry {
            app_name: row.app_name.clone(),
            product: row.product.clone(),
            site: row.site.clone(),
            display_name: label(config, row),
            total_secs,
            total: format_duration(total_secs),
            percent: round1(total_secs as f64 * 100.0 / active as f64),
            sessions,
        })
        .collect();
    ranking.sort_by(|a, b| {
        b.total_secs
            .cmp(&a.total_secs)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    ranking
}

/// Background audio entries, longest first, without blacklisted programs.
pub fn rank_audio(config: &Config, rows: &[AudioRow]) -> Vec<AudioEntry> {
    let mut entries: Vec<AudioEntry> = rows
        .iter()
        .filter(|row| row.secs > 0 && !config.is_blacklisted(&row.app_name))
        .map(|row| AudioEntry {
            app_name: row.app_name.clone(),
            product: row.product.clone(),
            display_name: config.label(&row.app_name, row.product.as_deref(), None),
            total_secs: row.secs,
            total: format_duration(row.secs),
        })
        .collect();
    entries.sort_by(|a, b| {
        b.total_secs
            .cmp(&a.total_secs)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    entries
}

fn local(timestamp: i64) -> DateTime<Local> {
    Local
        .timestamp_opt(timestamp, 0)
        .earliest()
        .unwrap_or_default()
}

pub fn build_daily(
    config: &Config,
    date: NaiveDate,
    rows: &[SessionRow],
    stats: DayStats,
    audio: &[AudioRow],
) -> DailyReport {
    let mut ordered: Vec<&SessionRow> = tracked(config, rows).collect();
    ordered.sort_by_key(|row| row.start_at);
    let timeline: Vec<Interval> = ordered
        .into_iter()
        .map(|row| {
            let (start, end) = (local(row.start_at), local(row.end_at));
            Interval {
                start: start.format("%H:%M").to_string(),
                end: end.format("%H:%M").to_string(),
                start_at: start.to_rfc3339_opts(SecondsFormat::Secs, false),
                end_at: end.to_rfc3339_opts(SecondsFormat::Secs, false),
                duration_secs: row.duration_secs,
                duration: format_duration(row.duration_secs),
                app_name: row.app_name.clone(),
                product: row.product.clone(),
                site: row.site.clone(),
                display_name: label(config, row),
            }
        })
        .collect();
    let active_secs = timeline.iter().map(|interval| interval.duration_secs).sum();
    DailyReport {
        report_id: 0,
        kind: "daily",
        date: date.to_string(),
        generated_at: String::new(),
        totals: DailyTotals {
            active_secs,
            active: format_duration(active_secs),
            afk_secs: stats.afk_secs,
            afk: format_duration(stats.afk_secs),
            app_switches: stats.switch_count,
        },
        apps: rank_apps(config, rows),
        timeline,
        background_audio: rank_audio(config, audio),
    }
}

pub fn build_weekly(
    config: &Config,
    date: NaiveDate,
    rows: &[SessionRow],
    stats: DayStats,
    previous_rows: &[SessionRow],
    audio: &[AudioRow],
) -> WeeklyReport {
    let (monday, sunday) = week_bounds(date);
    let days: Vec<DayTotal> = monday
        .iter_days()
        .take(7)
        .map(|day| {
            let active_secs = tracked(config, rows)
                .filter(|row| row.day == day)
                .map(|row| row.duration_secs)
                .sum();
            DayTotal {
                date: day.to_string(),
                active_secs,
                active: format_duration(active_secs),
            }
        })
        .collect();
    let active_secs: i64 = days.iter().map(|day| day.active_secs).sum();
    let days_with_activity = days.iter().filter(|day| day.active_secs > 0).count() as i64;
    let daily_average_secs = active_secs / days_with_activity.max(1);

    let previous = rank_apps(config, previous_rows);
    let previous_active_secs: i64 = previous.iter().map(|app| app.total_secs).sum();
    let top_apps = rank_apps(config, rows)
        .into_iter()
        .take(TOP_APPS)
        .map(|entry| {
            let previous_secs = previous
                .iter()
                .find(|app| app.key() == entry.key())
                .map_or(0, |app| app.total_secs);
            WeeklyApp {
                hours: round1(entry.total_secs as f64 / 3600.0),
                previous_secs,
                delta_secs: entry.total_secs - previous_secs,
                delta_percent: percent_change(entry.total_secs, previous_secs),
                delta: format_delta(entry.total_secs, previous_secs),
                entry,
            }
        })
        .collect();

    WeeklyReport {
        report_id: 0,
        kind: "weekly",
        week: week_label(date),
        start_date: monday.to_string(),
        end_date: sunday.to_string(),
        generated_at: String::new(),
        week_in_progress: false,
        totals: WeeklyTotals {
            active_secs,
            active: format_duration(active_secs),
            active_hours: round1(active_secs as f64 / 3600.0),
            afk_secs: stats.afk_secs,
            afk: format_duration(stats.afk_secs),
            app_switches: stats.switch_count,
            days_with_activity,
            daily_average_secs,
            daily_average: format_duration(daily_average_secs),
        },
        days,
        top_apps,
        comparison: Comparison {
            previous_week: week_label(monday - Days::new(7)),
            previous_active_secs,
            delta_secs: active_secs - previous_active_secs,
            delta_percent: percent_change(active_secs, previous_active_secs),
            delta: format_delta(active_secs, previous_active_secs),
        },
        background_audio: rank_audio(config, audio),
    }
}

/// Keeps a name from breaking a Markdown table.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// Appends the section, if there is anything to show.
fn audio_markdown(md: &mut String, entries: &[AudioEntry]) {
    if entries.is_empty() {
        return;
    }
    md.push_str(
        "\n## Background Audio\n\n\
         Time each program had an active audio stream while another program was focused. \
         It is not part of the active time.\n\n\
         | App | Time |\n|---|---:|\n",
    );
    for entry in entries {
        let _ = writeln!(md, "| {} | {} |", cell(&entry.display_name), entry.total);
    }
}

fn daily_markdown(report: &DailyReport, json_file: &str) -> String {
    let totals = &report.totals;
    let mut md = format!(
        "# Daily Report {date}\n\n\
         - Report ID: {id:04}\n\
         - Date: {date}\n\
         - Generated: {generated}\n\
         - Data file: {json_file}\n\
         - Total active time: {active}\n\
         - Total AFK time: {afk}\n\
         - Total app switches: {switches}\n",
        date = report.date,
        id = report.report_id,
        generated = report.generated_at,
        active = totals.active,
        afk = totals.afk,
        switches = totals.app_switches,
    );
    if report.apps.is_empty() {
        md.push_str("\nNo activity was recorded for this day.\n");
        audio_markdown(&mut md, &report.background_audio);
        return md;
    }
    md.push_str(
        "\n## App Ranking\n\n| # | App | Time | Share | Sessions |\n|---:|---|---:|---:|---:|\n",
    );
    for (position, app) in report.apps.iter().enumerate() {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {:.1}% | {} |",
            position + 1,
            cell(&app.display_name),
            app.total,
            app.percent,
            app.sessions
        );
    }
    md.push_str(
        "\n## Timeline\n\n\
         Durations count focused time only. Intervals can overlap when a short switch away \
         was merged into a session.\n\n\
         | Interval | Duration | App |\n|---|---:|---|\n",
    );
    for interval in &report.timeline {
        let _ = writeln!(
            md,
            "| {} - {} | {} | {} |",
            interval.start,
            interval.end,
            interval.duration,
            cell(&interval.display_name)
        );
    }
    audio_markdown(&mut md, &report.background_audio);
    md
}

fn weekly_markdown(report: &WeeklyReport, json_file: &str) -> String {
    let (totals, comparison) = (&report.totals, &report.comparison);
    let mut md = format!(
        "# Weekly Report {week}\n\n\
         - Report ID: {id:04}\n\
         - Week: {start} to {end}\n\
         - Generated: {generated}\n\
         - Data file: {json_file}\n\
         - Total active time: {active} ({hours:.1} hours)\n\
         - Daily average: {average} (over {days} {day_word} with activity)\n\
         - Total AFK time: {afk}\n\
         - Total app switches: {switches}\n",
        week = report.week,
        id = report.report_id,
        start = report.start_date,
        end = report.end_date,
        generated = report.generated_at,
        active = totals.active,
        hours = totals.active_hours,
        average = totals.daily_average,
        days = totals.days_with_activity,
        day_word = if totals.days_with_activity == 1 {
            "day"
        } else {
            "days"
        },
        afk = totals.afk,
        switches = totals.app_switches,
    );
    let _ = write!(
        md,
        "\n## Comparison with Previous Week\n\n\
         Compared with {}: **{}** (previous {}, this week {}).\n",
        comparison.previous_week,
        comparison.delta,
        format_duration(comparison.previous_active_secs),
        totals.active,
    );
    if report.week_in_progress {
        md.push_str(
            "\nThis week is still in progress and is compared with the full previous week.\n",
        );
    }
    if !report.top_apps.is_empty() {
        md.push_str(
            "\n## Top Apps\n\n\
             | # | App | Time | Hours | Share | Sessions | Previous week | Change |\n\
             |---:|---|---:|---:|---:|---:|---:|---:|\n",
        );
        for (position, app) in report.top_apps.iter().enumerate() {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {:.1} | {:.1}% | {} | {} | {} |",
                position + 1,
                cell(&app.entry.display_name),
                app.entry.total,
                app.hours,
                app.entry.percent,
                app.entry.sessions,
                format_duration(app.previous_secs),
                app.delta
            );
        }
    }
    md.push_str("\n## Days\n\n| Date | Active time |\n|---|---:|\n");
    for day in &report.days {
        let _ = writeln!(md, "| {} | {} |", day.date, day.active);
    }
    audio_markdown(&mut md, &report.background_audio);
    md
}

/// Writes a file that must not exist yet.
fn write_new(path: &Path, text: &str) -> Result<()> {
    fs::File::create_new(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("could not write {}", path.display()))
}

fn id_is_taken(dir: &Path, id: i64) -> Result<bool> {
    let prefix = format!("{id:04}_");
    for entry in fs::read_dir(dir)? {
        if entry?.file_name().to_string_lossy().starts_with(&prefix) {
            return Ok(true);
        }
    }
    Ok(false)
}

enum Built {
    Daily(DailyReport),
    Weekly(WeeklyReport),
}

/// Builds the report for `period`, writes both files into `dir` and records it.
pub fn generate(
    db: &mut Db,
    config: &Config,
    dir: &Path,
    period: Period,
    now: DateTime<Local>,
) -> Result<ReportRow> {
    fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    let generated_at = now.format("%Y-%m-%d %H:%M").to_string();
    let (mut built, label) = match period {
        Period::Day(date) => {
            let rows = db.sessions_between(date, date)?;
            let stats = db.stats_between(date, date)?;
            let audio = db.audio_between(date, date)?;
            let mut report = build_daily(config, date, &rows, stats, &audio);
            report.generated_at = generated_at;
            (Built::Daily(report), date.to_string())
        }
        Period::Week(date) => {
            let (monday, sunday) = week_bounds(date);
            let rows = db.sessions_between(monday, sunday)?;
            let stats = db.stats_between(monday, sunday)?;
            let previous = db.sessions_between(monday - Days::new(7), sunday - Days::new(7))?;
            let audio = db.audio_between(monday, sunday)?;
            let mut report = build_weekly(config, date, &rows, stats, &previous, &audio);
            report.generated_at = generated_at;
            report.week_in_progress = now.date_naive() <= sunday;
            (Built::Weekly(report), week_label(date))
        }
    };
    let kind = match built {
        Built::Daily(_) => "daily",
        Built::Weekly(_) => "weekly",
    };

    db.create_report(kind, &label, now.timestamp(), |id| {
        if id_is_taken(dir, id)? {
            return Ok(None);
        }
        let stem = format!("{id:04}_{kind}_{label}");
        let (md_file, json_file) = (format!("{stem}.md"), format!("{stem}.json"));
        let (markdown, json) = match &mut built {
            Built::Daily(report) => {
                report.report_id = id;
                (
                    daily_markdown(report, &json_file),
                    serde_json::to_string_pretty(report)?,
                )
            }
            Built::Weekly(report) => {
                report.report_id = id;
                (
                    weekly_markdown(report, &json_file),
                    serde_json::to_string_pretty(report)?,
                )
            }
        };
        write_new(&dir.join(&json_file), &json)?;
        if let Err(error) = write_new(&dir.join(&md_file), &markdown) {
            let _ = fs::remove_file(dir.join(&json_file));
            return Err(error);
        }
        Ok(Some((md_file, json_file)))
    })
}

#[cfg(test)]
mod tests;
