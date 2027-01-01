use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn row(app: &str, d: u32, start: i64, secs: i64) -> SessionRow {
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

#[test]
fn a_session_is_inserted_once_and_updated_afterwards() {
    let mut db = Db::open_in_memory().unwrap();
    let mut session = row("a.exe", 20, 100, 30);
    let ids = db.write_batch(&[session.clone()], &[], &[]).unwrap();
    session.id = Some(ids[0]);
    session.end_at = 190;
    session.duration_secs = 90;
    assert_eq!(db.write_batch(&[session.clone()], &[], &[]).unwrap(), ids);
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
    db.write_batch(
        &rows,
        &[(day(19), stats(10, 1)), (day(20), stats(20, 2))],
        &[],
    )
    .unwrap();
    db.write_batch(
        &[],
        &[(day(20), stats(5, 3)), (day(13), stats(999, 999))],
        &[],
    )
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

#[test]
fn a_session_keeps_its_product_and_site() {
    let mut db = Db::open_in_memory().unwrap();
    let mut session = row("chrome.exe", 20, 100, 30);
    session.product = Some("Helium".into());
    session.site = Some("GitHub".into());
    let ids = db.write_batch(&[session.clone()], &[], &[]).unwrap();
    session.id = Some(ids[0]);
    assert_eq!(
        db.sessions_between(day(20), day(20)).unwrap(),
        vec![session]
    );
}

fn audio(app: &str, product: Option<&str>, secs: i64) -> AudioRow {
    AudioRow {
        app_name: app.into(),
        product: product.map(str::to_owned),
        secs,
    }
}

#[test]
fn background_audio_is_summed_per_program_over_the_range() {
    let mut db = Db::open_in_memory().unwrap();
    let first = [
        (day(19), audio("Discord.exe", None, 10)),
        (day(20), audio("Discord.exe", None, 20)),
        (day(20), audio("chrome.exe", Some("Helium"), 100)),
        (day(13), audio("Discord.exe", None, 999)),
    ];
    db.write_batch(&[], &[], &first).unwrap();
    // The same program in different letter case adds to the same total.
    db.write_batch(&[], &[], &[(day(20), audio("discord.exe", None, 5))])
        .unwrap();
    db.write_batch(&[], &[], &[(day(20), audio("chrome.exe", None, 1))])
        .unwrap();
    assert_eq!(
        db.audio_between(day(14), day(20)).unwrap(),
        [
            audio("chrome.exe", Some("Helium"), 100),
            audio("Discord.exe", None, 35),
            audio("chrome.exe", None, 1),
        ]
    );
}

/// The schema exactly as ChronoLog v1 ran it on every start.
const V1_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id INTEGER PRIMARY KEY, app_name TEXT NOT NULL, day TEXT NOT NULL,
    start_at INTEGER NOT NULL, end_at INTEGER NOT NULL, duration_secs INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_sessions_day ON sessions(day);
CREATE TABLE IF NOT EXISTS daily_stats (
    day TEXT PRIMARY KEY, afk_secs INTEGER NOT NULL DEFAULT 0,
    switch_count INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('daily', 'weekly')), period TEXT NOT NULL,
    created_at INTEGER NOT NULL, md_file TEXT NOT NULL, json_file TEXT NOT NULL);
PRAGMA user_version = 1;
";

fn temp_database(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("chronolog-db-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("chronolog.db")
}

fn version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_v1_database_is_migrated_without_changing_its_rows() {
    let path = temp_database("migrate");
    let v1 = Connection::open(&path).unwrap();
    v1.execute_batch(V1_SCHEMA).unwrap();
    v1.execute_batch(
        "INSERT INTO sessions VALUES (7, 'chrome.exe', '2026-12-20', 100, 130, 30);
         INSERT INTO daily_stats VALUES ('2026-12-20', 60, 4);
         INSERT INTO reports VALUES (1, 'daily', '2026-12-20', 5, 'a.md', 'a.json');",
    )
    .unwrap();
    drop(v1);

    let db = Db::open(&path).unwrap();
    assert_eq!(version(&db.conn), 2);
    let mut expected = row("chrome.exe", 20, 100, 30);
    expected.id = Some(7);
    assert_eq!(
        db.sessions_between(day(20), day(20)).unwrap(),
        vec![expected]
    );
    assert_eq!(db.stats_between(day(20), day(20)).unwrap().switch_count, 4);
    assert_eq!(db.reports().unwrap()[0].md_file, "a.md");
    assert!(db.audio_between(day(20), day(20)).unwrap().is_empty());
}

#[test]
fn a_database_reopened_by_v1_still_opens() {
    let path = temp_database("downgrade");
    drop(Db::open(&path).unwrap());
    // v1 sets the version back to 1 every time it starts.
    let v1 = Connection::open(&path).unwrap();
    v1.execute_batch(V1_SCHEMA).unwrap();
    assert_eq!(version(&v1), 1);
    drop(v1);

    let db = Db::open(&path).unwrap();
    assert_eq!(version(&db.conn), 2);
}

#[test]
fn a_database_from_a_newer_version_is_refused_and_left_alone() {
    let path = temp_database("newer");
    let newer = Connection::open(&path).unwrap();
    newer.execute_batch("PRAGMA user_version = 3").unwrap();
    assert!(Db::open(&path).is_err());
    assert_eq!(version(&newer), 3);
    let tables: i64 = newer
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0);
}

#[test]
fn activity_days_are_distinct_and_ascending() {
    let mut db = Db::open_in_memory().unwrap();
    let row = |day: &str, end_at: i64| SessionRow {
        id: None,
        app_name: "a.exe".into(),
        product: None,
        site: None,
        day: day.parse().unwrap(),
        start_at: 0,
        end_at,
        duration_secs: 1,
    };
    db.write_batch(
        &[
            row("2027-01-02", 9),
            row("2026-12-31", 5),
            row("2027-01-02", 7),
        ],
        &[],
        &[],
    )
    .unwrap();
    let days: Vec<(String, i64)> = db
        .activity_days()
        .unwrap()
        .into_iter()
        .map(|(day, end)| (day.to_string(), end))
        .collect();
    assert_eq!(days, [("2026-12-31".into(), 5), ("2027-01-02".into(), 9)]);
}
