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
        product: None,
        site: None,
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
    let report = build_daily(&config(), day(20), &rows, stats, &[]);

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
    let report = build_weekly(
        &config(),
        day(16),
        &rows,
        DayStats::default(),
        &previous,
        &[],
    );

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
    db.write_batch(&[row("a|b.exe", 20, 9, 0, 60)], &[], &[])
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

fn browsing(product: &str, site: Option<&str>, d: u32, hour: u32, secs: i64) -> SessionRow {
    SessionRow {
        product: Some(product.into()),
        site: site.map(str::to_owned),
        ..row("chrome.exe", d, hour, 0, secs)
    }
}

fn audio(app: &str, secs: i64) -> AudioRow {
    AudioRow {
        app_name: app.into(),
        product: None,
        secs,
    }
}

#[test]
fn apps_are_ranked_by_product_and_site() {
    let rows = [
        browsing("Helium", Some("GitHub"), 20, 9, 400),
        browsing("Helium", None, 20, 10, 300),
        browsing("Google Chrome", Some("GitHub"), 20, 11, 200),
        // Recorded by v1: neither product nor site is known.
        row("chrome.exe", 20, 12, 0, 100),
    ];
    let report = build_daily(&config(), day(20), &rows, DayStats::default(), &[]);
    let ranking: Vec<_> = report
        .apps
        .iter()
        .map(|a| (a.display_name.as_str(), a.total_secs))
        .collect();
    assert_eq!(
        ranking,
        [
            ("GitHub (Helium)", 400),
            ("Helium", 300),
            ("GitHub (Google Chrome)", 200),
            ("chrome.exe", 100)
        ]
    );
    assert_eq!(report.timeline[0].display_name, "GitHub (Helium)");

    let json = serde_json::to_value(&report).unwrap();
    for entry in [&json["apps"][0], &json["timeline"][0]] {
        assert_eq!(entry["app_name"], "chrome.exe");
        assert_eq!(entry["product"], "Helium");
        assert_eq!(entry["site"], "GitHub");
    }
    assert!(json["apps"][3]["product"].is_null());
    assert!(json["apps"][3]["site"].is_null());
}

#[test]
fn the_weekly_change_compares_the_same_product_and_site() {
    let rows = [browsing("Helium", Some("GitHub"), 14, 9, 7200)];
    let previous = [
        browsing("Helium", Some("GitHub"), 8, 9, 3600),
        browsing("Helium", None, 9, 9, 3600),
        browsing("Google Chrome", Some("GitHub"), 9, 11, 3600),
    ];
    let report = build_weekly(
        &config(),
        day(16),
        &rows,
        DayStats::default(),
        &previous,
        &[],
    );
    assert_eq!(report.top_apps[0].previous_secs, 3600);
}

#[test]
fn background_audio_is_reported_apart_from_active_time() {
    let rows = [row("eldenring.exe", 20, 9, 0, 600)];
    let heard = [
        audio("eldenring.exe", 120),
        audio("Bitwarden.exe", 90),
        audio("Discord.exe", 300),
    ];
    let daily = build_daily(&config(), day(20), &rows, DayStats::default(), &heard);
    assert_eq!(daily.totals.active_secs, 600);
    let entries: Vec<_> = daily
        .background_audio
        .iter()
        .map(|a| (a.display_name.as_str(), a.total_secs, a.total.as_str()))
        .collect();
    // Longest first, friendly names, and no blacklisted programs.
    assert_eq!(
        entries,
        [("Discord.exe", 300, "5m"), ("Elden Ring", 120, "2m")]
    );
    let weekly = build_weekly(&config(), day(20), &rows, DayStats::default(), &[], &heard);
    assert_eq!(weekly.totals.active_secs, 600);
    assert_eq!(weekly.background_audio.len(), 2);
}

#[test]
fn generated_reports_contain_stored_background_audio() {
    let dir = std::env::temp_dir().join(format!("chronolog-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut db = Db::open_in_memory().unwrap();
    // Two days of one week, and nothing focused at all.
    let heard = [
        (day(19), audio("Discord.exe", 60)),
        (day(20), audio("Discord.exe", 120)),
    ];
    db.write_batch(&[], &[], &heard).unwrap();
    let now = Local.with_ymd_and_hms(2026, 12, 20, 18, 0, 0).unwrap();
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();

    let daily = generate(&mut db, &config(), &dir, Period::Day(day(20)), now).unwrap();
    let md = read(&daily.md_file);
    assert!(md.contains("No activity was recorded for this day."));
    assert!(md.contains("## Background Audio"));
    assert!(md.contains("| Discord.exe | 2m |"));
    let json: serde_json::Value = serde_json::from_str(&read(&daily.json_file)).unwrap();
    assert_eq!(json["background_audio"][0]["total_secs"], 120);

    let weekly = generate(&mut db, &config(), &dir, Period::Week(day(20)), now).unwrap();
    assert!(read(&weekly.md_file).contains("| Discord.exe | 3m |"));
}

#[test]
fn reports_without_background_audio_have_an_empty_list_and_no_section() {
    let rows = [row("a.exe", 20, 9, 0, 60)];
    let report = build_daily(&config(), day(20), &rows, DayStats::default(), &[]);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["background_audio"], serde_json::json!([]));
    assert!(!daily_markdown(&report, "x.json").contains("Background Audio"));
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// A stored report created at noon on `created`.
fn made(kind: &str, period: &str, created: NaiveDate) -> ReportRow {
    ReportRow {
        id: 1,
        kind: kind.into(),
        period: period.into(),
        created_at: Local
            .from_local_datetime(&created.and_hms_opt(12, 0, 0).unwrap())
            .unwrap()
            .timestamp(),
        md_file: String::new(),
        json_file: String::new(),
    }
}

/// A day whose last activity ended at `hour`.
fn active(day: NaiveDate, hour: u32) -> (NaiveDate, i64) {
    let end = Local
        .from_local_datetime(&day.and_hms_opt(hour, 0, 0).unwrap())
        .unwrap();
    (day, end.timestamp())
}

#[test]
fn a_report_that_misses_nothing_counts_whatever_the_time_zone_says() {
    // Made just after midnight, then read one time zone further west: 23:00 on its own day.
    let days = [active(date(2027, 1, 1), 22)];
    let mut daily = made("daily", "2027-01-01", date(2027, 1, 1));
    daily.created_at = active(date(2027, 1, 1), 23).1;
    let weekly = made("weekly", "2026-W53", date(2027, 1, 4));
    assert!(due_periods(&days, &[daily, weekly], date(2027, 1, 4)).is_empty());
}

#[test]
fn finished_days_and_weeks_are_due_oldest_first() {
    let days = [
        active(date(2026, 12, 31), 18),
        active(date(2027, 1, 1), 18),
        active(date(2027, 1, 4), 18),
    ];
    assert_eq!(
        due_periods(&days, &[], date(2027, 1, 4)),
        [
            Period::Day(date(2026, 12, 31)),
            Period::Day(date(2027, 1, 1)),
            Period::Week(date(2026, 12, 28)),
        ]
    );
}

#[test]
fn the_current_week_is_not_due_on_sunday() {
    let days = [active(date(2027, 1, 1), 18)];
    assert_eq!(
        due_periods(&days, &[], date(2027, 1, 3)),
        [Period::Day(date(2027, 1, 1))]
    );
}

#[test]
fn a_report_that_misses_later_activity_does_not_count() {
    let days = [active(date(2027, 1, 1), 18), active(date(2027, 1, 3), 18)];
    let partial = [
        made("daily", "2027-01-01", date(2027, 1, 1)),
        made("weekly", "2026-W53", date(2027, 1, 3)),
    ];
    assert_eq!(due_periods(&days, &partial, date(2027, 1, 4)).len(), 3);
    let complete = [
        made("daily", "2027-01-01", date(2027, 1, 2)),
        made("daily", "2027-01-03", date(2027, 1, 4)),
        made("weekly", "2026-W53", date(2027, 1, 4)),
    ];
    assert!(due_periods(&days, &complete, date(2027, 1, 4)).is_empty());
}
