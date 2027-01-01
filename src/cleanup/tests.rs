use chrono::NaiveDate;

use super::*;
use crate::db::{DayStats, SessionRow};

fn date(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

#[test]
fn the_cutoff_is_a_monday_so_no_week_is_cut_in_half() {
    // 2027-01-02 is a Saturday; 30 days earlier is Thursday 2026-12-03.
    assert_eq!(cutoff(date("2027-01-02"), 30), date("2026-11-30"));
}

fn session(day: &str) -> SessionRow {
    SessionRow {
        id: None,
        app_name: "a.exe".into(),
        product: None,
        site: None,
        day: date(day),
        start_at: 0,
        end_at: 1,
        duration_secs: 1,
    }
}

/// A profile with one old and one recent day, each with a report and an export.
struct Profile {
    db: Db,
    reports: PathBuf,
    exports: PathBuf,
}

fn touch(path: PathBuf) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "x").unwrap();
}

fn profile(name: &str) -> Profile {
    let root = std::env::temp_dir().join(format!("chronolog-clean-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (reports, exports) = (root.join("reports"), root.join("exports"));
    let mut db = Db::open(&{
        fs::create_dir_all(&root).unwrap();
        root.join("chronolog.db")
    })
    .unwrap();
    let stats = DayStats {
        afk_secs: 1,
        switch_count: 1,
    };
    db.write_batch(
        &[session("2026-11-02"), session("2026-12-30")],
        &[(date("2026-11-02"), stats)],
        &[],
    )
    .unwrap();
    for (kind, period) in [
        ("daily", "2026-11-02"),
        ("weekly", "2026-W45"),
        ("daily", "2026-12-30"),
    ] {
        db.create_report(kind, period, 0, |id| {
            let files = (format!("{id}.md"), format!("{id}.json"));
            touch(reports.join(&files.0));
            touch(reports.join(&files.1));
            Ok(Some(files))
        })
        .unwrap();
    }
    for (folder, label) in [
        ("2026-11-02", "2026-11-02"),
        ("2026-12-30", "2026-12-30"),
        ("all (2)", "all"),
    ] {
        touch(exports.join(folder).join(format!("{label}_days.csv")));
    }
    touch(exports.join("all (2)").join("my notes.xlsx"));
    Profile {
        db,
        reports,
        exports,
    }
}

#[test]
fn old_data_goes_and_files_stay_unless_asked() {
    let mut p = profile("data");
    let before = date("2026-11-30");
    assert_eq!(old_days(&p.db, before).unwrap(), 1);
    delete_before(&mut p.db, before, None).unwrap();
    assert_eq!(p.db.data_days().unwrap(), [date("2026-12-30")]);
    assert_eq!(p.db.reports().unwrap().len(), 3);
    assert!(p.reports.join("1.md").exists());
}

#[test]
fn asked_for_files_are_removed_but_never_the_users_own() {
    let mut p = profile("files");
    let folders = Folders {
        reports: &p.reports,
        exports: &p.exports,
    };
    delete_before(&mut p.db, date("2026-11-30"), Some(folders)).unwrap();

    let left: Vec<_> =
        p.db.reports()
            .unwrap()
            .into_iter()
            .map(|r| r.period)
            .collect();
    assert_eq!(left, ["2026-12-30"]);
    assert!(!p.reports.join("1.md").exists() && !p.reports.join("2.json").exists());
    assert!(p.reports.join("3.md").exists());
    assert!(!p.exports.join("2026-11-02").exists());
    assert!(p
        .exports
        .join("2026-12-30")
        .join("2026-12-30_days.csv")
        .exists());
    // Exports of everything hold old days too, but a file the user added stays.
    assert!(!p.exports.join("all (2)").join("all_days.csv").exists());
    assert!(p.exports.join("all (2)").join("my notes.xlsx").exists());
}
