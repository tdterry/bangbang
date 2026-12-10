//! Shell aliases, read from rc files or from the output of the `alias` command.

use std::collections::HashMap;

use crate::cmdparse::{self, Dialect};

#[derive(Debug, Default, Clone)]
pub struct Aliases {
    map: HashMap<String, String>,
}

impl Aliases {
    /// Parses the output of running `alias` in zsh (`name=value`) or bash (`alias name='value'`).
    pub fn from_dump(text: &str) -> Self {
        let mut aliases = Self::default();
        aliases.add_dump(text);
        aliases
    }

    /// Adds `alias name=value` definitions found in a shell rc file such as `.zshrc`.
    pub fn add_rc(&mut self, text: &str) {
        self.add(text, false);
    }

    /// Adds definitions from the output of the `alias` command.
    pub fn add_dump(&mut self, text: &str) {
        self.add(text, true);
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// In an rc file only `alias …` lines count, since `name=value` there sets a variable.
    fn add(&mut self, text: &str, bare_definitions: bool) {
        for line in text.lines() {
            for words in cmdparse::split(line, Dialect::Posix) {
                let mut words = words.as_slice();
                while let Some((first, rest)) = words.split_first()
                    && matches!(first.as_str(), "then" | "do" | "else" | "{")
                {
                    words = rest;
                }
                let definitions = match words.split_first() {
                    Some((first, rest)) if first == "alias" => {
                        // `alias -g` (global) and `alias -s` (suffix) aliases work differently.
                        if rest.iter().any(|w| w == "-g" || w == "-s") {
                            continue;
                        }
                        rest
                    }
                    Some(_) if bare_definitions && words.len() == 1 => words,
                    _ => continue,
                };
                for definition in definitions {
                    if let Some((name, value)) = definition.split_once('=')
                        && is_alias_name(name)
                        && !value.trim().is_empty()
                    {
                        self.map.insert(name.to_string(), value.to_string());
                    }
                }
            }
        }
    }
}

fn is_alias_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(|c: char| c.is_whitespace() || c == '/' || c == '=')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rc_files() {
        let mut aliases = Aliases::default();
        aliases.add_rc(
            "export EDITOR=vim\nalias ll='ls -l' la=\"ls -a\"\n  alias g=git # short\nFOO=bar\nalias -g G='| grep'\nif true; then alias k=kubectl; fi\n",
        );
        assert_eq!(aliases.get("ll"), Some("ls -l"));
        assert_eq!(aliases.get("la"), Some("ls -a"));
        assert_eq!(aliases.get("g"), Some("git"));
        assert_eq!(aliases.get("k"), Some("kubectl"));
        assert_eq!(aliases.get("FOO"), None);
        assert_eq!(aliases.get("G"), None);
        assert_eq!(aliases.len(), 4);
    }

    #[test]
    fn reads_alias_command_output() {
        let aliases = Aliases::from_dump(
            "gst='git status'\nalias gco='git checkout'\nq='echo '\\''hi'\\'''\n",
        );
        assert_eq!(aliases.get("gst"), Some("git status"));
        assert_eq!(aliases.get("gco"), Some("git checkout"));
        assert_eq!(aliases.get("q"), Some("echo 'hi'"));
    }
}
