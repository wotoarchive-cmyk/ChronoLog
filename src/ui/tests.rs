use super::*;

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
