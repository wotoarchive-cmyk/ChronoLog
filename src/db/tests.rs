use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn row(app: &str, d: u32, start: i64, secs: i64) -> SessionRow {
    SessionRow {
        id: None,
        app_name: app.into(),
        day: day(d),
        start_at: start,
        end_at: start + secs,
        duration_secs: secs,
    }
}

#[test]
fn a_session_is_inserted_once_and_updated_afterwards() {
    let mut db = Db::open_in_memory().unwrap();
    let mut session = row("a.exe", 20, 100, 30);
    let ids = db.write_batch(&[session.clone()], &[]).unwrap();
    session.id = Some(ids[0]);
    session.end_at = 190;
    session.duration_secs = 90;
    assert_eq!(db.write_batch(&[session.clone()], &[]).unwrap(), ids);
    assert_eq!(
        db.sessions_between(day(20), day(20)).unwrap(),
        vec![session]
    );
}

#[test]
fn queries_are_limited_to_the_day_range() {
    let mut db = Db::open_in_memory().unwrap();
    let rows = [
        row("late.exe", 20, 500, 5),
        row("early.exe", 19, 100, 5),
        row("out.exe", 13, 1, 5),
    ];
    let stats = |afk, switches| DayStats {
        afk_secs: afk,
        switch_count: switches,
    };
    db.write_batch(&rows, &[(day(19), stats(10, 1)), (day(20), stats(20, 2))])
        .unwrap();
    db.write_batch(&[], &[(day(20), stats(5, 3)), (day(13), stats(999, 999))])
        .unwrap();

    let names: Vec<_> = db
        .sessions_between(day(14), day(20))
        .unwrap()
        .into_iter()
        .map(|s| s.app_name)
        .collect();
    assert_eq!(names, ["early.exe", "late.exe"]);
    assert_eq!(db.stats_between(day(14), day(20)).unwrap(), stats(35, 6));
    assert_eq!(
        db.stats_between(day(1), day(2)).unwrap(),
        DayStats::default()
    );
}

#[test]
fn report_ids_are_shared_across_kinds_and_skip_taken_files() {
    let mut db = Db::open_in_memory().unwrap();
    let files = |id: i64| Ok(Some((format!("{id}.md"), format!("{id}.json"))));
    assert_eq!(
        db.create_report("daily", "2026-12-20", 0, files)
            .unwrap()
            .id,
        1
    );
    let skipped = db
        .create_report("weekly", "2026-W51", 0, |id| {
            if id < 4 {
                Ok(None)
            } else {
                files(id)
            }
        })
        .unwrap();
    assert_eq!(skipped.id, 4);
    let ids: Vec<_> = db.reports().unwrap().iter().map(|r| r.id).collect();
    assert_eq!(ids, [4, 1]);
    assert_eq!(db.reports().unwrap()[0].md_file, "4.md");
}

#[test]
fn a_failed_report_leaves_no_row_behind() {
    let mut db = Db::open_in_memory().unwrap();
    let result = db.create_report("daily", "2026-12-20", 0, |_| anyhow::bail!("disk full"));
    assert!(result.is_err());
    assert!(db.reports().unwrap().is_empty());
}
