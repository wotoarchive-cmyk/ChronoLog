use chrono::NaiveDate;

use super::*;
use crate::db::AudioRow;

#[test]
fn saving_unchanged_settings_keeps_the_configuration() {
    let config = Config::parse("afk_timeout_secs = 100\n[aliases]\n\"a.exe\" = \"A\"").unwrap();
    assert_eq!(SettingsForm::from_config(&config).apply(&config), config);
}

#[test]
fn settings_lists_are_one_program_per_line() {
    let mut form = SettingsForm::from_config(&Config::default());
    form.afk_minutes = 10.0;
    form.merge_gap_secs = 30;
    form.blacklist = " a.exe \r\n\n b.exe\n".into();
    let config = form.apply(&Config::default());
    assert_eq!(config.afk_timeout_secs, 600);
    assert_eq!(config.session_merge_gap_secs, 30);
    assert_eq!(config.blacklist, ["a.exe", "b.exe"]);
}

fn session(site: &str, start_at: i64) -> SessionRow {
    SessionRow {
        id: None,
        app_name: "chrome.exe".into(),
        product: Some("Helium".into()),
        site: Some(site.into()),
        day: NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(),
        start_at,
        end_at: start_at + 60,
        duration_secs: 60,
    }
}

#[test]
fn each_site_shows_its_own_last_interval() {
    let sessions = [session("GitHub", 0), session("YouTube", 36_000)];
    let view = today_view(&Config::default(), &sessions, DayStats::default(), &[]);
    let rows: Vec<_> = view
        .rows
        .iter()
        .map(|row| (row.app.display_name.as_str(), row.last_interval.clone()))
        .collect();
    let interval = |start| format!("{} - {}", clock(start), clock(start + 60));
    assert_eq!(
        rows,
        [
            ("GitHub (Helium)", interval(0)),
            ("YouTube (Helium)", interval(36_000))
        ]
    );
    assert_eq!(view.background_audio, None);
}

#[test]
fn background_audio_is_summed_up_in_one_line() {
    let audio = |app: &str, secs| AudioRow {
        app_name: app.into(),
        product: None,
        secs,
    };
    let heard = [audio("Spotify.exe", 180), audio("Discord.exe", 720)];
    let view = today_view(&Config::default(), &[], DayStats::default(), &heard);
    assert_eq!(
        view.background_audio.as_deref(),
        Some("Background audio: Discord.exe 12m, Spotify.exe 3m")
    );
    assert_eq!(view.active_secs, 0);
}

#[test]
fn explorer_is_started_from_the_windows_folder_only() {
    let explorer = explorer_path();
    assert!(explorer.is_absolute() && explorer.is_file(), "{explorer:?}");
}
