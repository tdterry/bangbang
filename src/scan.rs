//! Everything bangbang found to recap, and which of it to include.
//!
//! Each history file and agent log becomes a [`Found`] with a stable key, which is how
//! [`Config`] remembers your choice for it. Sources you haven't decided on default to
//! included for shell history and left out for agent logs, so nothing reads your agent
//! transcripts until you've said yes.

use std::path::Path;

use clap::ValueEnum;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::agents::AgentLog;
use crate::config::Config;
use crate::render::thousands;
use crate::sources::{History, display_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Shell,
    Agents,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Shell => "Shell history",
            Group::Agents => "Coding agents",
        }
    }
}

/// `--only`: recap just one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Only {
    Shell,
    Agents,
}

/// A source found on this machine, described for the checklist.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `zsh:/home/me/.zsh_history`, `claude-code:/home/me/.claude/projects`.
    pub key: String,
    pub group: Group,
    /// `zsh`, `Claude Code`.
    pub name: String,
    /// `~/.zsh_history`.
    pub path: String,
    /// `5,212 commands · Jan 2024 → Dec 2026`.
    pub detail: String,
}

impl Found {
    pub fn shell(history: &History, home: Option<&Path>, tz: &TimeZone) -> Self {
        let commands = history.entries.iter().filter(|e| !e.duplicate).count();
        let times = history.entries.iter().filter_map(|e| e.time);
        let span = match (times.clone().min(), times.max()) {
            (Some(first), Some(last)) => months(first, last, tz),
            _ => "no timestamps".to_string(),
        };
        Found {
            key: key(history.shell.name(), &history.path),
            group: Group::Shell,
            name: history.shell.name().to_string(),
            path: display_path(&history.path, home),
            detail: format!("{} · {span}", plural(commands, "command")),
        }
    }

    pub fn agent(log: &AgentLog, home: Option<&Path>, tz: &TimeZone) -> Self {
        let span = log
            .span()
            .map(|(first, last)| months(first, last, tz))
            .unwrap_or_default();
        let mut detail = plural(log.sessions.len(), "session");
        if !span.is_empty() {
            detail = format!("{detail} · {span}");
        }
        Found {
            key: key(log.agent.key(), &log.root),
            group: Group::Agents,
            name: log.agent.name().to_string(),
            path: display_path(&log.root, home),
            detail,
        }
    }

    /// Included unless you've said otherwise: shell history yes, agent logs no.
    pub fn default_choice(&self) -> bool {
        self.group == Group::Shell
    }
}

/// `kind:absolute-path`, stable from run to run.
fn key(kind: &str, path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    format!("{kind}:{}", path.display())
}

/// `Jan 2024 → Dec 2026`, or one month when they match.
fn months(first: Timestamp, last: Timestamp, tz: &TimeZone) -> String {
    let month = |t: Timestamp| {
        t.to_zoned_datetime(tz.clone())
            .strftime("%b %Y")
            .to_string()
    };
    let (first, last) = (month(first), month(last));
    if first == last {
        first
    } else {
        format!("{first} → {last}")
    }
}

fn plural(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// Which sources to include: your saved choice, else the default, then narrowed by `--only`.
pub fn selected(found: &[Found], config: &Config, only: Option<Only>) -> Vec<bool> {
    found
        .iter()
        .map(|f| {
            let chosen = config.choice(&f.key).unwrap_or_else(|| f.default_choice());
            let allowed = match only {
                Some(Only::Shell) => f.group == Group::Shell,
                Some(Only::Agents) => f.group == Group::Agents,
                None => true,
            };
            chosen && allowed
        })
        .collect()
}

/// The sources there's no saved choice for yet.
pub fn undecided<'a>(found: &'a [Found], config: &Config) -> Vec<&'a Found> {
    found
        .iter()
        .filter(|f| config.choice(&f.key).is_none())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::agents::{Agent, SessionFile};
    use crate::sources::{self, Shell};

    fn found(key: &str, group: Group) -> Found {
        Found {
            key: key.into(),
            group,
            name: String::new(),
            path: String::new(),
            detail: String::new(),
        }
    }

    #[test]
    fn saved_choices_win_then_defaults_then_only() {
        let found = [
            found("zsh:/z", Group::Shell),
            found("bash:/b", Group::Shell),
            found("claude-code:/c", Group::Agents),
            found("codex:/x", Group::Agents),
        ];
        let mut config = Config::default();
        config.sources.insert("bash:/b".into(), false);
        config.sources.insert("codex:/x".into(), true);

        assert_eq!(selected(&found, &config, None), [true, false, false, true]);
        assert_eq!(
            selected(&found, &config, Some(Only::Shell)),
            [true, false, false, false]
        );
        assert_eq!(
            selected(&found, &config, Some(Only::Agents)),
            [false, false, false, true]
        );
        let keys: Vec<_> = undecided(&found, &config)
            .iter()
            .map(|f| f.key.as_str())
            .collect();
        assert_eq!(keys, ["zsh:/z", "claude-code:/c"]);
    }

    #[test]
    fn describes_what_it_found() {
        let history = History {
            shell: Shell::Zsh,
            path: PathBuf::from("/home/me/.zsh_history"),
            modified: None,
            entries: sources::parse(
                Shell::Zsh,
                ": 1767268800:0;ls\n: 1780272000:0;git status\nno time\n".as_bytes(),
            )
            .unwrap(),
        };
        let f = Found::shell(&history, Some(Path::new("/home/me")), &TimeZone::UTC);
        assert_eq!(f.key.replace('\\', "/"), "zsh:/home/me/.zsh_history");
        assert_eq!(f.path.replace('\\', "/"), "~/.zsh_history");
        assert_eq!(f.detail, "3 commands · Jan 2026 → Jun 2026");
        assert!(f.default_choice());

        let at = |s: &str| Some(s.parse::<Timestamp>().unwrap());
        let log = AgentLog {
            agent: Agent::ClaudeCode,
            root: PathBuf::from("/home/me/.claude/projects"),
            sessions: vec![SessionFile {
                path: PathBuf::from("a.jsonl"),
                modified: at("2026-03-01T00:00:00Z"),
            }],
            index: None,
        };
        let f = Found::agent(&log, Some(Path::new("/home/me")), &TimeZone::UTC);
        assert_eq!(f.name, "Claude Code");
        assert_eq!(f.detail, "1 session · Mar 2026");
        assert!(!f.default_choice(), "agent logs wait for a yes");
    }
}
