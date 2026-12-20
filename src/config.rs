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
}

impl Default for Config {
    fn default() -> Self {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        Self {
            afk_timeout_secs: 300,
            session_merge_gap_secs: 60,
            blacklist: list(&["Bitwarden.exe", "bitwarden.exe", "LockApp.exe"]),
            afk_exempt: list(&["mpv.exe", "vlc.exe", "discord.exe"]),
            aliases: BTreeMap::new(),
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
        }
    }
}

/// An unquoted `game.exe = "Game"` is a nested table in TOML, so join the key parts back.
fn flatten_aliases(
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
            toml::Value::String(alias) => {
                out.insert(name.to_lowercase(), alias.clone());
            }
            toml::Value::Table(nested) => flatten_aliases(&name, nested, out)?,
            _ => bail!("the alias for {name:?} must be text in quotes"),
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
        flatten_aliases("", &raw.aliases, &mut aliases)?;
        Ok(Self {
            afk_timeout_secs: raw.afk_timeout_secs,
            session_merge_gap_secs: raw.session_merge_gap_secs,
            blacklist: raw.blacklist,
            afk_exempt: raw.afk_exempt,
            aliases,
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

    /// Writes the settings editable in the app, keeping comments and aliases.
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
}

#[cfg(test)]
mod tests;
