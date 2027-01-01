use chrono::{Local, TimeZone};

use super::*;
use crate::db::{AudioRow, DayStats, SessionRow};

const ITALIAN: CsvStyle = CsvStyle {
    separator: ';',
    decimal: ',',
};

fn date(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, d).unwrap()
}

fn row(app: &str, site: Option<&str>, d: u32, hour: u32, secs: i64) -> SessionRow {
    let start = Local
        .with_ymd_and_hms(2027, 1, d, hour, 0, 0)
        .unwrap()
        .timestamp();
    SessionRow {
        id: None,
        app_name: app.into(),
        product: None,
        site: site.map(str::to_owned),
        day: date(d),
        start_at: start,
        end_at: start + secs,
        duration_secs: secs,
    }
}

fn db() -> Db {
    let mut db = Db::open_in_memory().unwrap();
    let stats = DayStats {
        afk_secs: 600,
        switch_count: 3,
    };
    let audio = AudioRow {
        app_name: "spotify.exe".into(),
        product: None,
        secs: 90,
    };
    db.write_batch(
        &[
            row("code.exe", None, 1, 9, 5400),
            row("chrome.exe", Some("=SUM(A1);x"), 1, 11, 1800),
            row("code.exe", None, 4, 9, 60),
        ],
        &[(date(1), stats)],
        &[(date(1), audio)],
    )
    .unwrap();
    db
}

fn root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chronolog-csv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The lines of one exported table, without the byte order mark.
fn lines(folder: &Path, name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(folder.join(name)).unwrap();
    let text = text.strip_prefix('\u{feff}').expect("byte order mark");
    assert!(text.ends_with("\r\n"));
    text.lines().map(str::to_owned).collect()
}

#[test]
fn a_day_exports_four_tables_in_the_regional_style() {
    let period = Some(Period::Day(date(1)));
    let folder = export(&db(), &Config::default(), &root("day"), period, ITALIAN).unwrap();
    assert_eq!(folder.file_name().unwrap(), "2027-01-01");

    assert_eq!(
        lines(&folder, "2027-01-01_days.csv"),
        [
            "Date;Weekday;Week;Active time;Active hours;AFK time;AFK hours;App switches;Most used app",
            "2027-01-01;Friday;2026-W53;2:00:00;2,00;0:10:00;0,17;3;code.exe",
        ]
    );
    let apps = lines(&folder, "2027-01-01_apps.csv");
    assert_eq!(
        apps[0],
        "Date;Week;App;Program;Website;Time;Hours;Share (%);Sessions"
    );
    assert_eq!(
        apps[1],
        "2027-01-01;2026-W53;code.exe;code.exe;;1:30:00;1,50;75,0;1"
    );
    let timeline = lines(&folder, "2027-01-01_timeline.csv");
    assert_eq!(
        timeline[0],
        "Date;Week;Start;End;Duration;Minutes;App;Program;Website"
    );
    assert_eq!(
        timeline[1],
        "2027-01-01;2026-W53;09:00;10:30;1:30:00;90,00;code.exe;code.exe;"
    );
    assert_eq!(
        lines(&folder, "2027-01-01_background_audio.csv"),
        [
            "Date;Week;App;Program;Time;Hours",
            "2027-01-01;2026-W53;spotify.exe;spotify.exe;0:01:30;0,03",
        ]
    );
}

#[test]
fn names_cannot_break_columns_or_run_as_formulas() {
    let period = Some(Period::Day(date(1)));
    let folder = export(&db(), &Config::default(), &root("escape"), period, ITALIAN).unwrap();
    let site = &lines(&folder, "2027-01-01_timeline.csv")[2];
    assert!(site.ends_with(";\"'=SUM(A1);x\""), "{site}");
}

#[test]
fn a_week_and_everything_cover_their_days() {
    let (db, config, root) = (db(), Config::default(), root("ranges"));
    let week = export(&db, &config, &root, Some(Period::Week(date(1))), ITALIAN).unwrap();
    assert_eq!(week.file_name().unwrap(), "2026-W53");
    assert_eq!(lines(&week, "2026-W53_days.csv").len(), 2);

    let all = export(&db, &config, &root, None, ITALIAN).unwrap();
    assert_eq!(all.file_name().unwrap(), "all");
    let days = lines(&all, "all_days.csv");
    assert_eq!(days.len(), 3);
    assert!(days[2].starts_with("2027-01-04;Monday;2027-W01;0:01:00;"));
}

#[test]
fn an_earlier_export_is_never_overwritten() {
    let (db, config, root) = (db(), Config::default(), root("twice"));
    let first = export(&db, &config, &root, None, ITALIAN).unwrap();
    std::fs::write(first.join("all_days.csv"), "edited").unwrap();
    let second = export(&db, &config, &root, None, ITALIAN).unwrap();
    assert_eq!(second.file_name().unwrap(), "all (2)");
    assert_eq!(
        std::fs::read_to_string(first.join("all_days.csv")).unwrap(),
        "edited"
    );
}

#[test]
fn the_separator_never_equals_the_decimal_mark() {
    assert_eq!(CsvStyle::from_settings(";", ","), ITALIAN);
    let english = CsvStyle {
        separator: ',',
        decimal: '.',
    };
    assert_eq!(CsvStyle::from_settings(",", "."), english);
    assert_eq!(CsvStyle::from_settings(",", ","), ITALIAN);
    assert_eq!(CsvStyle::from_settings("", ""), english);
}
