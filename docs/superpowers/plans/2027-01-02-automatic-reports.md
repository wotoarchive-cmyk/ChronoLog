# Automatic Reports Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finished days and weeks get their report without a click.

**Architecture:** A pure function lists the finished periods that lack a complete report. `Engine` generates them with the existing report code, and the tracker thread asks it on every poll, also when paused.

**Tech Stack:** Rust, chrono, rusqlite, eframe/egui. No new dependencies.

**Spec:** `docs/superpowers/specs/2027-01-02-automatic-reports-design.md`

## Global Constraints

- No new settings, notifications, popups or scheduled tasks.
- Today and the current ISO week are never reported automatically.
- Existing reports and files are never changed or deleted.
- No database schema change.
- Work on branch `feat/automatic-reports`, not on `main`.

## Review Focus

- Many old days at first start: all are generated, oldest first, with IDs in date order.
- The user deletes an automatic report's files: it is not recreated (the database row counts).
- Reports folder not writable: the window shows why, tracking goes on, no retry on every poll.
- App open and paused across midnight: yesterday is still reported.
- Week over New Year: 2027-01-01 belongs to `2026-W53`, reported once, from Monday 2027-01-04.

---

### Task 1: Which reports are due

**Files:**
- Modify: `src/db.rs`, `src/report.rs`
- Test: `src/db/tests.rs`, `src/report/tests.rs`

**Interfaces:**
- Consumes: `Period`, `week_label`, `week_bounds`, `ReportRow`.
- Produces: `Db::activity_days(&self) -> Result<Vec<NaiveDate>>` (distinct `sessions.day`, ascending) and `report::due_periods(days: &[NaiveDate], reports: &[ReportRow], today: NaiveDate) -> Vec<Period>`.

- [ ] **Step 1: Write the failing tests**

In `src/report/tests.rs`:

```rust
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

#[test]
fn finished_days_and_weeks_are_due_oldest_first() {
    let days = [date(2026, 12, 31), date(2027, 1, 1), date(2027, 1, 4)];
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
    let days = [date(2027, 1, 1)];
    assert_eq!(
        due_periods(&days, &[], date(2027, 1, 3)),
        [Period::Day(date(2027, 1, 1))]
    );
}

#[test]
fn only_a_report_made_after_the_period_ended_counts() {
    let days = [date(2027, 1, 1)];
    let partial = [
        made("daily", "2027-01-01", date(2027, 1, 1)),
        made("weekly", "2026-W53", date(2027, 1, 3)),
    ];
    assert_eq!(due_periods(&days, &partial, date(2027, 1, 4)).len(), 2);
    let complete = [
        made("daily", "2027-01-01", date(2027, 1, 2)),
        made("weekly", "2026-W53", date(2027, 1, 4)),
    ];
    assert!(due_periods(&days, &complete, date(2027, 1, 4)).is_empty());
}
```

In `src/db/tests.rs`:

```rust
#[test]
fn activity_days_are_distinct_and_ascending() {
    let mut db = Db::open_in_memory().unwrap();
    let row = |day: &str| SessionRow {
        id: None,
        app_name: "a.exe".into(),
        product: None,
        site: None,
        day: day.parse().unwrap(),
        start_at: 0,
        end_at: 1,
        duration_secs: 1,
    };
    db.write_batch(&[row("2027-01-02"), row("2026-12-31"), row("2027-01-02")], &[], &[])
        .unwrap();
    let days: Vec<String> = db.activity_days().unwrap().iter().map(|d| d.to_string()).collect();
    assert_eq!(days, ["2026-12-31", "2027-01-02"]);
}
```

- [ ] **Step 2: Run `cargo test`**. Expected: compile errors, `due_periods` and `activity_days` not found.

- [ ] **Step 3: Implement both functions**

`due_periods`: `Period::Week` carries the Monday. A period is due when its last day is before `today` and no row of the same kind and label has a local `created_at` date after that last day. Order by last day, with the day before the week when both end together.

- [ ] **Step 4: Run `cargo test`**. Expected: all pass.

- [ ] **Step 5: Commit** the four files: `feat: work out which reports are due`

### Task 2: Generate them automatically

**Files:**
- Modify: `src/tracker.rs`, `src/main.rs:115-154`, `src/ui.rs:375-415`
- Test: `src/tracker/tests.rs`

**Interfaces:**
- Consumes: Task 1's two functions, `Engine::flush`, `report::generate`.
- Produces: `Engine::auto_report(&mut self, dir: &Path, now: DateTime<Local>, mono: Instant)` and the field `pub report_error: Option<String>`.

- [ ] **Step 1: Write the failing tests**

```rust
fn reports_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("chronolog-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&dir);
    dir
}

fn periods(sim: &Sim) -> Vec<String> {
    let mut rows = sim.engine.db.reports().unwrap();
    rows.reverse();
    rows.into_iter().map(|row| row.period).collect()
}

// Sim starts on Sunday 2026-12-20.
#[test]
fn reports_appear_once_the_date_changes_even_when_paused() {
    let dir = reports_dir("auto");
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert!(periods(&sim).is_empty());

    sim.engine.set_paused(true).unwrap();
    sim.advance(86_400);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert_eq!(periods(&sim), ["2026-12-20", "2026-W51"]);

    sim.advance(3);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert_eq!(periods(&sim).len(), 2);
}

#[test]
fn a_failed_automatic_report_is_shown_and_retried_ten_minutes_later() {
    let dir = reports_dir("blocked");
    std::fs::write(&dir, "a file where the folder should be").unwrap();
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.advance(86_400);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert!(sim.engine.report_error.is_some());

    std::fs::remove_file(&dir).unwrap();
    sim.advance(599);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert!(periods(&sim).is_empty());

    sim.advance(1);
    sim.engine.auto_report(&dir, sim.now, sim.mono);
    assert_eq!(periods(&sim).len(), 2);
    assert!(sim.engine.report_error.is_none());
}
```

- [ ] **Step 2: Run `cargo test tracker`**. Expected: compile error, `auto_report` not found.

- [ ] **Step 3: Implement `auto_report`**

Keep the date of the last successful check and the `Instant` of the last failure. Return at once if the date was already checked, or if a failure is younger than 10 minutes. Otherwise flush, call `due_periods`, and call `report::generate` for each. Put the error text in `report_error`; do not use `last_error`, which every `flush` overwrites.

- [ ] **Step 4: Run `cargo test`**. Expected: all pass.

- [ ] **Step 5: Wire it up**

`spawn_tracker(engine: SharedEngine, reports: PathBuf)`: call `auto_report` on every loop pass, outside the `if !paused` block. In `ChronoApp::header`, show `report_error` in the error color as `Could not create automatic reports: {error}`.

- [ ] **Step 6: Run `cargo test` and `cargo clippy --all-targets -- -D warnings`**. Expected: both clean.

- [ ] **Step 7: Commit** the four files: `feat: create finished reports automatically`

### Task 3: README and real run

**Files:**
- Modify: `README.md` (around line 95, "Reports are made when you ask for them")

- [ ] **Step 1: Update the README** with the spec's Behaviour rules, keeping the manual buttons documented.
- [ ] **Step 2: Try it on a test profile:** set `$env:CHRONOLOG_DATA_DIR` to a scratch folder holding a database with past days, then `cargo run`. Expected: one file pair per finished day and week in its `reports` folder. Close only this test copy.
- [ ] **Step 3: Commit** `README.md`: `docs: describe automatic reports`
- [ ] **Step 4: Tell the user** to run the installer again so the installed copy is updated.

### Task 4: CSV export (added after approval; the user delegated all decisions)

**Files:** create `src/export.rs`, `src/export/tests.rs`; modify `src/db.rs`, `src/tracker.rs`, `src/ui.rs`, `src/main.rs`, `Cargo.toml`, `README.md`.

**Interfaces:**
- Produces: `export::CsvStyle { separator: char, decimal: char }` with `CsvStyle::system()`; `export::export(db: &Db, config: &Config, root: &Path, period: Option<Period>, style: CsvStyle) -> Result<PathBuf>` (`None` = all history); `Db::data_days(from, to) -> Result<Vec<NaiveDate>>`; `Engine::export_csv(&mut self, root: &Path, period: Option<Period>) -> Result<PathBuf>`.

**Decisions:**
- Four tables per export, one header row each, one row per fact, with Date and Week columns for filtering and pivots: `days`, `apps`, `timeline`, `background_audio`.
- Separator and decimal mark follow the Windows regional settings; UTF-8 with BOM; CRLF.
- Durations as `h:mm:ss` plus decimal hours (minutes in the timeline).
- Text starting with `=`, `+`, `-` or `@` is prefixed with `'`, so no name runs as a formula.
- Each export goes to a new folder under `exports`; nothing is overwritten.

- [ ] **Step 1: Failing tests in `src/export/tests.rs`**
- [ ] **Step 2: Implement and wire up the buttons**
- [ ] **Step 3: README, full tests and clippy, commit**
