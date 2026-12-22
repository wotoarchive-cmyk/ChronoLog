//! `config.toml` loading, saving and defaults.

use std::{collections::BTreeMap, fs, io, path::Path};

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use toml_edit::{value, Array, DocumentMut};

/// Template written on first launch; it is also the shipped example file.
pub const DEFAULT_CONFIG: &str = include_str!("../config.example.toml");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub afk_timeout_secs: u64,
    pub session_merge_gap_secs: u64,
    pub blacklist: Vec<String>,
    pub afk_exempt: Vec<String>,
    /// Lower-cased executable name to friendly display name.
    pub aliases: BTreeMap<String, String>,
    /// Executables treated as web browsers.
    pub browsers: Vec<String>,
    /// Lower-cased title fragment to the site name that is recorded.
    pub browser_rules: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        Self {
            afk_timeout_secs: 300,
            session_merge_gap_secs: 60,
            blacklist: list(&[
                "Bitwarden.exe",
                "bitwarden.exe",
                "LockApp.exe",
                "chronolog.exe",
            ]),
            afk_exempt: list(&["mpv.exe", "vlc.exe", "discord.exe"]),
            aliases: BTreeMap::new(),
            browsers: list(&[
                "chrome.exe",
                "helium.exe",
                "msedge.exe",
                "brave.exe",
                "firefox.exe",
            ]),
            browser_rules: BTreeMap::new(),
        }
    }
}

/// The file as written; missing keys fall back to the defaults.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    afk_timeout_secs: u64,
    session_merge_gap_secs: u64,
    blacklist: Vec<String>,
    afk_exempt: Vec<String>,
    aliases: toml::Table,
    browsers: Vec<String>,
    browser_rules: toml::Table,
}

impl Default for RawConfig {
    fn default() -> Self {
        let config = Config::default();
        Self {
            afk_timeout_secs: config.afk_timeout_secs,
            session_merge_gap_secs: config.session_merge_gap_secs,
            blacklist: config.blacklist,
            afk_exempt: config.afk_exempt,
            aliases: toml::Table::new(),
            browsers: config.browsers,
            browser_rules: toml::Table::new(),
        }
    }
}

/// An unquoted `game.exe = "Game"` is a nested table in TOML, so join the key parts back.
/// Keys are lower-cased. `kind` names the entry in error messages.
fn flatten_names(
    kind: &str,
    prefix: &str,
    table: &toml::Table,
    out: &mut BTreeMap<String, String>,
) -> Result<()> {
    for (key, entry) in table {
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match entry {
            toml::Value::String(text) => {
                out.insert(name.to_lowercase(), text.clone());
            }
            toml::Value::Table(nested) => flatten_names(kind, &name, nested, out)?,
            _ => bail!("the {kind} for {name:?} must be text in quotes"),
        }
    }
    Ok(())
}

fn contains_ignore_case(list: &[String], app: &str) -> bool {
    let app = app.to_lowercase();
    list.iter().any(|entry| entry.trim().to_lowercase() == app)
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let raw: RawConfig = toml::from_str(text)?;
        if raw.afk_timeout_secs == 0 {
            bail!("afk_timeout_secs must be at least 1");
        }
        let mut aliases = BTreeMap::new();
        flatten_names("alias", "", &raw.aliases, &mut aliases)?;
        let mut browser_rules = BTreeMap::new();
        flatten_names("browser rule", "", &raw.browser_rules, &mut browser_rules)?;
        if browser_rules
            .iter()
            .any(|(pattern, site)| pattern.trim().is_empty() || site.trim().is_empty())
        {
            bail!("browser rules need both a title fragment and a site name");
        }
        Ok(Self {
            afk_timeout_secs: raw.afk_timeout_secs,
            session_merge_gap_secs: raw.session_merge_gap_secs,
            blacklist: raw.blacklist,
            afk_exempt: raw.afk_exempt,
            aliases,
            browsers: raw.browsers,
            browser_rules,
        })
    }

    /// Reads the file, creating it from the template first if it does not exist.
    /// An invalid file is an error: falling back to defaults could track blacklisted apps.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(path, DEFAULT_CONFIG)
                .with_context(|| format!("could not create {}", path.display()))?;
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        Self::parse(&text)
            .with_context(|| format!("{} is not a valid configuration file", path.display()))
    }

    /// Writes the settings editable in the app, keeping comments, aliases and browser rules.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => DEFAULT_CONFIG.to_owned(),
            Err(error) => return Err(error.into()),
        };
        let mut document: DocumentMut = text
            .parse()
            .with_context(|| format!("{} is not a valid configuration file", path.display()))?;
        let array = |list: &[String]| value(list.iter().map(String::as_str).collect::<Array>());
        document["afk_timeout_secs"] = value(i64::try_from(self.afk_timeout_secs)?);
        document["session_merge_gap_secs"] = value(i64::try_from(self.session_merge_gap_secs)?);
        document["blacklist"] = array(&self.blacklist);
        document["afk_exempt"] = array(&self.afk_exempt);

        let temporary = path.with_extension("toml.tmp");
        fs::write(&temporary, document.to_string())?;
        fs::rename(&temporary, path)
            .with_context(|| format!("could not replace {}", path.display()))?;
        Ok(())
    }

    pub fn is_blacklisted(&self, app: &str) -> bool {
        contains_ignore_case(&self.blacklist, app)
    }

    pub fn is_afk_exempt(&self, app: &str) -> bool {
        contains_ignore_case(&self.afk_exempt, app)
    }

    pub fn display_name<'a>(&'a self, app: &'a str) -> &'a str {
        self.aliases
            .get(&app.to_lowercase())
            .map_or(app, String::as_str)
    }

    /// The name shown for a recorded program, and for the site if a browser rule matched.
    /// A resolved product wins over the executable, which several products can share.
    pub fn label(&self, app: &str, product: Option<&str>, site: Option<&str>) -> String {
        let program = self.display_name(product.unwrap_or(app));
        match site {
            Some(site) => format!("{site} ({program})"),
            None => program.to_owned(),
        }
    }

    pub fn is_browser(&self, app: &str) -> bool {
        contains_ignore_case(&self.browsers, app)
    }

    /// Whether the window title of `app` needs to be looked at.
    pub fn wants_title(&self, app: &str) -> bool {
        !self.browser_rules.is_empty() && self.is_browser(app) && !self.is_blacklisted(app)
    }

    /// The site of the most specific (longest) browser rule found in `title`.
    pub fn site_for(&self, title: &str) -> Option<&str> {
        let title = title.to_lowercase();
        self.browser_rules
            .iter()
            .filter(|(pattern, _)| title.contains(pattern.as_str()))
            // `rev` makes the alphabetically first pattern win a tie.
            .rev()
            .max_by_key(|(pattern, _)| pattern.chars().count())
            .map(|(_, site)| site.as_str())
    }
}

#[cfg(test)]
mod tests;
