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
        [
            "Bitwarden.exe",
            "bitwarden.exe",
            "LockApp.exe",
            "chronolog.exe"
        ]
    );
    assert_eq!(
        parsed.browsers,
        [
            "chrome.exe",
            "helium.exe",
            "msedge.exe",
            "brave.exe",
            "firefox.exe"
        ]
    );
    // Window titles are only read once the user adds a rule.
    assert!(parsed.browser_rules.is_empty());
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

fn with_rules(text: &str) -> Config {
    Config::parse(&format!("[browser_rules]\n{text}")).unwrap()
}

#[test]
fn browser_rules_match_any_part_of_a_title_ignoring_case() {
    let cfg = with_rules("\"whatsapp\" = \"WhatsApp Web\"\ngithub.com = \"GitHub\"\n");
    assert_eq!(cfg.site_for("(3) WhatsApp - Helium"), Some("WhatsApp Web"));
    assert_eq!(cfg.site_for("Sign in to GitHub.com"), Some("GitHub"));
    assert_eq!(cfg.site_for("Quarterly plan - Google Docs"), None);
}

#[test]
fn the_longest_matching_browser_rule_wins() {
    let cfg = with_rules("\"YouTube\" = \"YouTube\"\n\"YouTube Music\" = \"Music\"\n");
    assert_eq!(cfg.site_for("Song - YouTube Music"), Some("Music"));
    assert_eq!(cfg.site_for("Video - YouTube"), Some("YouTube"));
}

#[test]
fn blank_browser_rules_are_rejected() {
    // An empty pattern would match every title.
    assert!(Config::parse("[browser_rules]\n\"\" = \"Everything\"").is_err());
    assert!(Config::parse("[browser_rules]\n\"  \" = \"Everything\"").is_err());
    assert!(Config::parse("[browser_rules]\n\"GitHub\" = \" \"").is_err());
}

#[test]
fn titles_are_only_wanted_for_tracked_browsers_that_have_rules() {
    let rules = "[browser_rules]\n\"GitHub\" = \"GitHub\"\n";
    let cfg = Config::parse(rules).unwrap();
    assert!(cfg.wants_title("Chrome.EXE"));
    assert!(!cfg.wants_title("notepad.exe"));
    assert!(!Config::default().wants_title("chrome.exe"));
    let hidden = Config::parse(&format!("blacklist = [\"chrome.exe\"]\n{rules}")).unwrap();
    assert!(!hidden.wants_title("chrome.exe"));
}

#[test]
fn labels_prefer_the_product_over_an_alias_for_the_shared_executable() {
    let cfg = Config::parse(
        "[aliases]\n\"chrome.exe\" = \"Chrome\"\n\"Google Chrome\" = \"Work browser\"\n",
    )
    .unwrap();
    // Helium also runs as chrome.exe, so the executable alias must not rename it.
    assert_eq!(cfg.label("chrome.exe", Some("Helium"), None), "Helium");
    assert_eq!(
        cfg.label("chrome.exe", Some("Google Chrome"), None),
        "Work browser"
    );
    // Rows recorded before products were resolved still use the executable alias.
    assert_eq!(cfg.label("chrome.exe", None, None), "Chrome");
    assert_eq!(
        cfg.label("chrome.exe", Some("Helium"), Some("GitHub")),
        "GitHub (Helium)"
    );
}

#[test]
fn save_keeps_browser_rules_and_their_comments() {
    let path = temp_file("save-rules");
    let mut cfg = Config::load_or_create(&path).unwrap();
    let edited = DEFAULT_CONFIG.replace(
        "[browser_rules]",
        "[browser_rules]\n# Mine\n\"GitHub\" = \"GitHub\"",
    );
    std::fs::write(&path, edited).unwrap();

    cfg.afk_timeout_secs = 600;
    cfg.save(&path).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# Mine"));
    let reloaded = Config::parse(&text).unwrap();
    assert_eq!(reloaded.site_for("GitHub"), Some("GitHub"));
    assert_eq!(reloaded.afk_timeout_secs, 600);
    assert_eq!(reloaded.browsers, Config::default().browsers);
}
