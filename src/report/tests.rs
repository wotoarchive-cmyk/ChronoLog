use chrono::TimeZone;

use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn row(app: &str, d: u32, hour: u32, minute: u32, secs: i64) -> SessionRow {
    let start = Local
        .with_ymd_and_hms(2026, 12, d, hour, minute, 0)
        .unwrap()
        .timestamp();
    SessionRow {
        id: None,
        app_name: app.into(),
        day: day(d),
        start_at: start,
        end_at: start + secs,
        duration_secs: secs,
    }
}

fn config() -> Config {
    Config::parse("[aliases]\n\"eldenring.exe\" = \"Elden Ring\"\n").unwrap()
}

#[test]
fn durations_read_naturally() {
    assert_eq!(format_duration(0), "0m");
    assert_eq!(format_duration(45), "45s");
    assert_eq!(format_duration(40 * 60), "40m");
    assert_eq!(format_duration(2 * 3600 + 15 * 60 + 29), "2h 15m");
    assert_eq!(format_duration(3 * 3600), "3h 0m");
}

#[test]
fn deltas_show_absolute_and_percentage_change() {
    let h = 3600;
    assert_eq!(format_delta(14 * h + 15 * 60, 12 * h), "+2h 15m (+19%)");
    assert_eq!(format_delta(800 * 60, 680 * 60), "+2h 0m (+18%)");
    assert_eq!(format_delta(293 * 60, 333 * 60), "-40m (-12%)");
    assert_eq!(format_delta(h, 0), "+1h 0m (new)");
    assert_eq!(format_delta(h, h), "0m (0%)");
    assert_eq!(format_delta(0, 0), "0m");
}

#[test]
fn weeks_follow_the_iso_calendar() {
    assert_eq!(week_label(day(20)), "2026-W51");
    assert_eq!(week_bounds(day(20)), (day(14), day(20)));
    assert_eq!(
        week_label(NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()),
        "2026-W53"
    );
}

#[test]
fn daily_report_ranks_apps_and_lists_intervals_in_order() {
    let rows = [
        row("chrome.exe", 20, 11, 0, 900),
        row("eldenring.exe", 20, 9, 0, 1800),
        row("chrome.exe", 20, 12, 0, 300),
        row("LockApp.exe", 20, 13, 0, 500),
    ];
    let stats = DayStats {
        afk_secs: 600,
        switch_count: 4,
    };
    let report = build_daily(&config(), day(20), &rows, stats);

    assert_eq!(report.date, "2026-12-20");
    assert_eq!(report.totals.active_secs, 3000);
    assert_eq!(report.totals.afk_secs, 600);
    assert_eq!(report.totals.app_switches, 4);
    let ranking: Vec<_> = report
        .apps
        .iter()
        .map(|a| (a.display_name.as_str(), a.total_secs, a.sessions, a.percent))
        .collect();
    assert_eq!(
        ranking,
        [("Elden Ring", 1800, 1, 60.0), ("chrome.exe", 1200, 2, 40.0)]
    );
    let starts: Vec<_> = report.timeline.iter().map(|i| i.start.as_str()).collect();
    assert_eq!(starts, ["09:00", "11:00", "12:00"]);
    assert_eq!(report.timeline[0].end, "09:30");
}

#[test]
fn weekly_report_compares_with_the_previous_week() {
    let rows = [
        row("a.exe", 14, 9, 0, 7200),
        row("a.exe", 16, 9, 0, 3600),
        row("b.exe", 16, 12, 0, 3600),
    ];
    let previous = [row("a.exe", 8, 9, 0, 3600), row("c.exe", 9, 9, 0, 3600)];
    let report = build_weekly(&config(), day(16), &rows, DayStats::default(), &previous);

    assert_eq!(
        (report.start_date.as_str(), report.end_date.as_str()),
        ("2026-12-14", "2026-12-20")
    );
    assert_eq!(report.totals.active_secs, 14400);
    assert_eq!(report.totals.active_hours, 4.0);
    assert_eq!(report.totals.days_with_activity, 2);
    assert_eq!(report.totals.daily_average_secs, 7200);
    assert_eq!(report.days.len(), 7);
    assert_eq!(report.days[0].active_secs, 7200);
    assert_eq!(report.comparison.previous_week, "2026-W50");
    assert_eq!(report.comparison.delta, "+2h 0m (+100%)");
    assert_eq!(report.top_apps[0].entry.sessions, 2);
    assert_eq!(report.top_apps[0].delta, "+2h 0m (+200%)");
    assert_eq!(report.top_apps[1].delta, "+1h 0m (new)");
    assert_eq!(report.top_apps[1].delta_percent, None);
}

#[test]
fn generating_writes_a_linked_pair_without_overwriting() {
    let dir = std::env::temp_dir().join(format!("chronolog-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Left over from an earlier database: ID 2 must not replace it.
    std::fs::write(dir.join("0002_weekly_2026-W51.json"), "keep").unwrap();

    let mut db = Db::open_in_memory().unwrap();
    db.write_batch(&[row("a|b.exe", 20, 9, 0, 60)], &[])
        .unwrap();
    let now = Local.with_ymd_and_hms(2026, 12, 20, 18, 0, 0).unwrap();
    let daily = generate(&mut db, &config(), &dir, Period::Day(day(20)), now).unwrap();
    let weekly = generate(&mut db, &config(), &dir, Period::Week(day(20)), now).unwrap();

    assert_eq!(daily.md_file, "0001_daily_2026-12-20.md");
    assert_eq!(daily.json_file, "0001_daily_2026-12-20.json");
    assert_eq!(weekly.md_file, "0003_weekly_2026-W51.md");
    assert_eq!(
        std::fs::read_to_string(dir.join("0002_weekly_2026-W51.json")).unwrap(),
        "keep"
    );
    assert!(!dir.join("0002_weekly_2026-W51.md").exists());

    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(&daily.json_file)).unwrap())
            .unwrap();
    assert_eq!(json["report_id"], 1);
    assert_eq!(json["type"], "daily");
    assert_eq!(json["apps"][0]["total_secs"], 60);
    let md = std::fs::read_to_string(dir.join(&daily.md_file)).unwrap();
    assert!(md.contains("# Daily Report 2026-12-20"));
    assert!(md.contains("Report ID: 0001"));
    assert!(md.contains("a\\|b.exe"));
    let weekly_md = std::fs::read_to_string(dir.join(&weekly.md_file)).unwrap();
    assert!(weekly_md.contains("Compared with 2026-W50"));
    assert!(weekly_md.contains("(over 1 day with activity)"));
}
