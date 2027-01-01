use chrono::TimeZone;

use super::*;

/// Drives an engine with a simulated clock, one poll every three seconds.
struct Sim {
    engine: Engine,
    now: DateTime<Local>,
    mono: Instant,
}

impl Sim {
    fn at(h: u32, m: u32, s: u32) -> Self {
        Self {
            engine: Engine::new(Db::open_in_memory().unwrap(), Config::default()),
            now: Local.with_ymd_and_hms(2026, 12, 20, h, m, s).unwrap(),
            mono: Instant::now(),
        }
    }

    fn advance(&mut self, secs: u64) {
        self.now += chrono::Duration::seconds(secs as i64);
        self.mono += Duration::from_secs(secs);
    }

    fn tick(&mut self, sample: Sample) {
        self.engine.tick(self.now, self.mono, sample).unwrap();
    }

    /// Polls `sample` for `secs` seconds.
    fn run(&mut self, sample: Sample, secs: u64) {
        for _ in 0..secs / 3 {
            self.advance(3);
            self.tick(sample.clone());
        }
    }

    fn today(&self) -> (Vec<SessionRow>, DayStats) {
        self.engine.day_snapshot(self.now.date_naive()).unwrap()
    }

    fn durations(&self) -> Vec<(String, i64)> {
        self.today()
            .0
            .into_iter()
            .map(|s| (s.app_name, s.duration_secs))
            .collect()
    }

    fn stored(&self) -> Vec<SessionRow> {
        let day = self.now.date_naive();
        self.engine.db.sessions_between(day, day).unwrap()
    }
}

fn app(name: &str) -> Sample {
    Sample {
        app: Some(name.into()),
        ..Sample::default()
    }
}

fn idle(name: &str) -> Sample {
    Sample {
        idle: Duration::from_secs(301),
        ..app(name)
    }
}

fn owned(list: &[(&str, i64)]) -> Vec<(String, i64)> {
    list.iter().map(|(a, d)| (a.to_string(), *d)).collect()
}

/// A simulator whose first poll has already happened.
fn started(first: &str) -> Sim {
    let mut sim = Sim::at(10, 0, 0);
    sim.tick(app(first));
    sim
}

#[test]
fn staying_in_one_app_builds_one_session() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    let (sessions, stats) = sim.today();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].duration_secs, 30);
    assert_eq!(sessions[0].end_at - sessions[0].start_at, 30);
    assert_eq!(stats.switch_count, 0);
}

#[test]
fn a_quick_return_continues_the_session_without_double_counting() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.run(app("b.exe"), 30);
    sim.run(app("a.exe"), 30);
    assert_eq!(sim.durations(), owned(&[("a.exe", 60), ("b.exe", 30)]));
    assert_eq!(sim.today().1.switch_count, 2);
}

#[test]
fn a_return_after_the_merge_gap_is_a_new_session() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.run(app("b.exe"), 66);
    sim.run(app("a.exe"), 30);
    assert_eq!(
        sim.durations(),
        owned(&[("a.exe", 30), ("b.exe", 66), ("a.exe", 30)])
    );
}

#[test]
fn idle_time_without_media_counts_as_afk() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.run(idle("a.exe"), 60);
    assert_eq!(sim.durations(), owned(&[("a.exe", 30)]));
    assert_eq!(sim.today().1.afk_secs, 60);
}

#[test]
fn fullscreen_audio_and_exempt_apps_prevent_afk() {
    let cases = [
        Sample {
            fullscreen: true,
            ..idle("game.exe")
        },
        Sample {
            audio: true,
            ..idle("chrome.exe")
        },
        idle("VLC.exe"),
    ];
    for sample in cases {
        let mut sim = started(sample.app.as_deref().unwrap());
        sim.run(sample.clone(), 30);
        assert_eq!(sim.today().0[0].duration_secs, 30, "{sample:?}");
        assert_eq!(sim.today().1.afk_secs, 0, "{sample:?}");
    }
}

#[test]
fn a_fullscreen_lock_screen_does_not_hide_afk_time() {
    let mut sim = started("a.exe");
    sim.run(
        Sample {
            fullscreen: true,
            ..idle("LockApp.exe")
        },
        30,
    );
    assert_eq!(sim.today().1.afk_secs, 30);
}

#[test]
fn blacklisted_apps_leave_no_trace() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.run(app("Bitwarden.exe"), 30);
    sim.run(app("a.exe"), 30);
    assert_eq!(sim.durations(), owned(&[("a.exe", 60)]));
    assert_eq!(sim.today().1.switch_count, 0);
}

#[test]
fn time_asleep_is_not_counted() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.advance(3600);
    sim.tick(app("a.exe"));
    sim.run(app("a.exe"), 30);
    assert_eq!(sim.durations(), owned(&[("a.exe", 30), ("a.exe", 30)]));
}

#[test]
fn a_session_is_split_at_midnight() {
    let mut sim = Sim::at(23, 59, 30);
    sim.tick(app("a.exe"));
    sim.run(app("a.exe"), 60);
    let next = sim.now.date_naive();
    let previous = next.pred_opt().unwrap();
    let secs = |day| -> Vec<i64> {
        let sessions = sim.engine.day_snapshot(day).unwrap().0;
        sessions.iter().map(|s| s.duration_secs).collect()
    };
    assert_eq!(secs(previous), [27]);
    assert_eq!(secs(next), [33]);
}

#[test]
fn writes_are_batched_every_sixty_seconds() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 57);
    assert!(sim.stored().is_empty());
    sim.run(app("a.exe"), 3);
    assert_eq!(sim.stored()[0].duration_secs, 60);
    sim.run(app("a.exe"), 60);
    assert_eq!(sim.stored().len(), 1);
    assert_eq!(sim.stored()[0].duration_secs, 120);
}

#[test]
fn pausing_flushes_and_paused_time_is_not_counted() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    sim.engine.set_paused(true).unwrap();
    assert_eq!(sim.stored()[0].duration_secs, 30);
    sim.run(app("b.exe"), 30);
    sim.engine.set_paused(false).unwrap();
    sim.run(app("c.exe"), 9);
    // The first poll after resuming only marks the new starting point.
    assert_eq!(sim.durations(), owned(&[("a.exe", 30), ("c.exe", 6)]));
}

#[test]
fn reports_include_data_that_is_not_written_yet() {
    let dir = std::env::temp_dir().join(format!("chronolog-tracker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    assert!(sim.stored().is_empty());

    let day = Period::Day(sim.now.date_naive());
    let report = sim.engine.generate_report(&dir, day, sim.now).unwrap();

    assert_eq!(sim.stored()[0].duration_secs, 30);
    let md = std::fs::read_to_string(dir.join(report.md_file)).unwrap();
    assert!(md.contains("Total active time: 30s"));
}

#[test]
fn newly_blacklisted_apps_are_hidden_from_the_day_view() {
    let mut sim = started("a.exe");
    sim.run(app("a.exe"), 30);
    let mut config = Config::default();
    config.blacklist.push("a.exe".into());
    sim.engine.set_config(config);
    assert!(sim.durations().is_empty());
}

#[test]
fn a_failed_write_stays_reported_until_a_write_succeeds() {
    let dir = std::env::temp_dir().join(format!("chronolog-failing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("chronolog.db");

    let mut sim = started("a.exe");
    sim.engine = Engine::new(Db::open(&path).unwrap(), Config::default());
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    sim.tick(app("a.exe"));
    sim.run(app("a.exe"), 30);
    assert!(sim.engine.flush().is_err());

    // Later polls that write nothing must not hide the problem.
    sim.run(app("a.exe"), 6);
    assert!(sim
        .engine
        .last_error
        .as_deref()
        .unwrap()
        .contains("disk full"));

    other.execute_batch("DROP TRIGGER broken").unwrap();
    sim.engine.flush().unwrap();
    assert_eq!(sim.engine.last_error, None);
    assert_eq!(sim.stored()[0].duration_secs, 36);
}

fn browser(product: &str, site: Option<&str>) -> Sample {
    Sample {
        product: Some(product.into()),
        site: site.map(str::to_owned),
        ..app("chrome.exe")
    }
}

fn program(name: &str, product: Option<&str>) -> Program {
    Program {
        name: name.into(),
        product: product.map(str::to_owned),
    }
}

fn playing(focused: Sample, background: &[Program]) -> Sample {
    Sample {
        background_audio: background.to_vec(),
        ..focused
    }
}

/// `(product, site, seconds)` per session.
fn sites(sim: &Sim) -> Vec<(Option<String>, Option<String>, i64)> {
    sim.today()
        .0
        .into_iter()
        .map(|s| (s.product, s.site, s.duration_secs))
        .collect()
}

fn audio_secs(sim: &Sim) -> Vec<(String, Option<String>, i64)> {
    sim.engine
        .day_audio(sim.now.date_naive())
        .unwrap()
        .into_iter()
        .map(|a| (a.app_name, a.product, a.secs))
        .collect()
}

#[test]
fn browsers_sharing_an_executable_are_separate_programs() {
    let mut sim = started("a.exe");
    sim.run(browser("Helium", None), 30);
    sim.run(browser("Google Chrome", None), 30);
    let helium = Some("Helium".to_owned());
    let chrome = Some("Google Chrome".to_owned());
    assert_eq!(sites(&sim), [(helium, None, 30), (chrome, None, 30)]);
    assert_eq!(sim.today().1.switch_count, 1);
}

#[test]
fn a_tab_change_splits_time_by_site_without_counting_an_app_switch() {
    let mut sim = started("chrome.exe");
    sim.run(browser("Helium", Some("GitHub")), 30);
    sim.run(browser("Helium", Some("YouTube")), 30);
    sim.run(browser("Helium", Some("GitHub")), 30);
    let session = |site: &str, secs| (Some("Helium".to_owned()), Some(site.to_owned()), secs);
    assert_eq!(sites(&sim), [session("GitHub", 60), session("YouTube", 30)]);
    assert_eq!(sim.today().1.switch_count, 0);
}

#[test]
fn background_audio_is_counted_apart_from_focused_time() {
    let mut sim = started("game.exe");
    let discord = program("Discord.exe", None);
    // Several streams of one program count once; the focused program does not count.
    let background = [discord.clone(), discord.clone(), program("game.exe", None)];
    sim.run(playing(app("game.exe"), &background), 30);
    assert_eq!(audio_secs(&sim), [("Discord.exe".to_owned(), None, 30)]);
    assert_eq!(sim.durations(), owned(&[("game.exe", 30)]));
    assert_eq!(sim.today().1.switch_count, 0);
}

#[test]
fn another_browser_on_the_same_executable_is_background_audio() {
    let mut sim = started("chrome.exe");
    let background = [
        program("chrome.exe", Some("Google Chrome")),
        program("chrome.exe", Some("Helium")),
    ];
    sim.run(playing(browser("Google Chrome", None), &background), 30);
    let helium = Some("Helium".to_owned());
    assert_eq!(audio_secs(&sim), [("chrome.exe".to_owned(), helium, 30)]);
}

#[test]
fn blacklisted_programs_have_no_background_audio() {
    let mut sim = started("a.exe");
    let background = [program("bitwarden.exe", None)];
    sim.run(playing(app("a.exe"), &background), 30);
    assert!(audio_secs(&sim).is_empty());
}

#[test]
fn background_audio_is_written_once_and_not_while_paused() {
    let mut sim = started("a.exe");
    let background = [program("Discord.exe", None)];
    sim.run(playing(app("a.exe"), &background), 90);
    let total = vec![("Discord.exe".to_owned(), None, 90)];
    // 60 seconds are stored, 30 are still pending.
    let day = sim.now.date_naive();
    assert_eq!(sim.engine.db.audio_between(day, day).unwrap()[0].secs, 60);
    assert_eq!(audio_secs(&sim), total);

    sim.engine.set_paused(true).unwrap();
    sim.run(playing(app("a.exe"), &background), 30);
    assert_eq!(audio_secs(&sim), total);
    assert_eq!(sim.engine.db.audio_between(day, day).unwrap()[0].secs, 90);
}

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

// `Sim` starts on Sunday 2026-12-20.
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
