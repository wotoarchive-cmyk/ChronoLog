use super::*;

fn temp_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("chronolog-config-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("config.toml")
}

#[test]
fn shipped_template_matches_the_built_in_defaults() {
    let parsed = Config::parse(DEFAULT_CONFIG).unwrap();
    assert_eq!(parsed, Config::default());
    assert_eq!(parsed.afk_timeout_secs, 300);
    assert_eq!(parsed.session_merge_gap_secs, 60);
    assert_eq!(
        parsed.blacklist,
        ["Bitwarden.exe", "bitwarden.exe", "LockApp.exe"]
    );
    assert_eq!(parsed.afk_exempt, ["mpv.exe", "vlc.exe", "discord.exe"]);
}

#[test]
fn aliases_work_with_and_without_quoted_keys() {
    let cfg = Config::parse(
        "[aliases]\neldenring.exe = \"Elden Ring\"\n\"Code - Insiders.exe\" = \"VS Code\"\n",
    )
    .unwrap();
    assert_eq!(cfg.display_name("EldenRing.exe"), "Elden Ring");
    assert_eq!(cfg.display_name("code - insiders.exe"), "VS Code");
    assert_eq!(cfg.display_name("other.exe"), "other.exe");
}

#[test]
fn executable_lists_ignore_case() {
    let cfg = Config::default();
    assert!(cfg.is_blacklisted("lockapp.EXE"));
    assert!(cfg.is_afk_exempt("Discord.exe"));
    assert!(!cfg.is_blacklisted("chrome.exe"));
}

#[test]
fn misspelled_keys_are_rejected_instead_of_silently_ignored() {
    assert!(Config::parse("blacklst = [\"secret.exe\"]").is_err());
}

#[test]
fn first_launch_creates_the_commented_template() {
    let path = temp_file("create");
    let cfg = Config::load_or_create(&path).unwrap();
    assert_eq!(cfg, Config::default());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_CONFIG);
}

#[test]
fn a_broken_file_is_an_error_and_is_left_untouched() {
    let path = temp_file("broken");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "blacklist = [").unwrap();
    assert!(Config::load_or_create(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "blacklist = [");
}

#[test]
fn save_keeps_comments_and_aliases() {
    let path = temp_file("save");
    let mut cfg = Config::load_or_create(&path).unwrap();
    let edited = DEFAULT_CONFIG.replace("[aliases]", "[aliases]\n\"a.exe\" = \"A\"");
    std::fs::write(&path, edited).unwrap();

    cfg.afk_timeout_secs = 600;
    cfg.blacklist = vec!["secret.exe".into()];
    cfg.save(&path).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# Programs that are never tracked"));
    let reloaded = Config::parse(&text).unwrap();
    assert_eq!(reloaded.afk_timeout_secs, 600);
    assert_eq!(reloaded.blacklist, ["secret.exe"]);
    assert_eq!(reloaded.display_name("a.exe"), "A");
}
