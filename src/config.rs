//! Your saved choices: which shell histories and agent logs go into the recap.
//!
//! Stored as TOML in `~/.config/bangbang/config.toml` (`%APPDATA%\bangbang\config.toml` on
//! Windows). It records choices only, never anything read from history.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::sources::Locations;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Source key (see [`crate::scan::Found::key`]) → whether to include it.
    #[serde(default)]
    pub sources: BTreeMap<String, bool>,
}

const HEADER: &str = "\
# bangbang remembers which history files and agent logs go into your recap.
# Change these with `bangbang setup`, or edit them here.

";

/// Where the config lives: `$BANGBANG_CONFIG` if set, else the usual per-user config folder.
pub fn path(locations: &Locations, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(path) = var("BANGBANG_CONFIG") {
        return Some(PathBuf::from(path));
    }
    // Command-line tools on macOS conventionally use ~/.config, not Application Support.
    let dir = if cfg!(windows) {
        locations.config_dir.clone()
    } else {
        var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| locations.home.as_ref().map(|h| h.join(".config")))
    };
    Some(dir?.join("bangbang").join("config.toml"))
}

impl Config {
    /// Reads the config, or returns an empty one if the file doesn't exist yet.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err).with_context(|| format!("can't read {}", path.display())),
        };
        toml::from_str(&text).with_context(|| {
            format!(
                "can't understand {}; fix it, or delete it to choose again",
                path.display()
            )
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
        }
        let text = format!("{HEADER}{}", toml::to_string(self)?);
        fs::write(path, text).with_context(|| format!("can't write {}", path.display()))
    }

    /// The saved choice for a source, if one was made.
    pub fn choice(&self, key: &str) -> Option<bool> {
        self.sources.get(key).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_choices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());

        let mut config = Config::default();
        config
            .sources
            .insert("zsh:/home/me/.zsh_history".into(), true);
        config
            .sources
            .insert("claude-code:/home/me/.claude/projects".into(), false);
        config.save(&path).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# bangbang remembers"));
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, config);
        assert_eq!(loaded.choice("zsh:/home/me/.zsh_history"), Some(true));
        assert_eq!(loaded.choice("fish:/nope"), None);
    }

    #[test]
    fn explains_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "sources = 3").unwrap();
        let err = format!("{:#}", Config::load(&path).unwrap_err());
        assert!(err.contains("delete it to choose again"), "{err}");
    }

    #[test]
    fn finds_the_config_folder() {
        let locations = Locations {
            home: Some(PathBuf::from("/home/me")),
            config_dir: Some(PathBuf::from("/appdata")),
        };
        let set = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        assert_eq!(
            path(&locations, set(&[("BANGBANG_CONFIG", "/tmp/b.toml")])),
            Some(PathBuf::from("/tmp/b.toml"))
        );
        let expected = if cfg!(windows) {
            PathBuf::from("/appdata/bangbang/config.toml")
        } else {
            PathBuf::from("/home/me/.config/bangbang/config.toml")
        };
        assert_eq!(path(&locations, set(&[])), Some(expected));
        if !cfg!(windows) {
            assert_eq!(
                path(&locations, set(&[("XDG_CONFIG_HOME", "/xdg")])),
                Some(PathBuf::from("/xdg/bangbang/config.toml"))
            );
        }
    }
}
