//! Coding-agent logs: where each agent keeps them, and what they hold.
//!
//! For now this finds the logs and counts sessions. Reading them (tokens, cost, tool calls,
//! the commands an agent ran) comes next; see PLAN.md §12.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;

use crate::sources::{Locations, display_path};

/// A coding agent whose logs bangbang can find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Agent {
    ClaudeCode,
    Codex,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
        }
    }

    /// A stable identifier for config files: `claude-code`, `codex`.
    pub fn key(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
        }
    }
}

/// One agent's logs on this machine.
#[derive(Debug, Clone)]
pub struct AgentLog {
    pub agent: Agent,
    /// The folder holding the agent's sessions.
    pub root: PathBuf,
    pub sessions: Vec<SessionFile>,
}

/// One session's log file.
#[derive(Debug, Clone)]
pub struct SessionFile {
    pub path: PathBuf,
    /// When the session last wrote to its log.
    pub modified: Option<Timestamp>,
}

impl AgentLog {
    /// The earliest and latest session activity, from file times.
    pub fn span(&self) -> Option<(Timestamp, Timestamp)> {
        let times = self.sessions.iter().filter_map(|s| s.modified);
        let first = times.clone().min()?;
        let last = times.max()?;
        Some((first, last))
    }
}

/// Finds the agent logs on this machine. Agents with no sessions are left out.
///
/// `var` looks up environment variables, so tests can supply their own.
pub fn discover(locations: &Locations, var: impl Fn(&str) -> Option<OsString>) -> Vec<AgentLog> {
    let home = locations.home.as_deref();
    let dir = |env: &str, default: &str| {
        var(env)
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(default)))
    };
    let mut logs = Vec::new();

    // Claude Code: `<config>/projects/<project>/<session>.jsonl`. Subagents' transcripts sit
    // one level deeper, in `<session>/subagents/`, and belong to their parent session.
    if let Some(root) = dir("CLAUDE_CONFIG_DIR", ".claude").map(|d| d.join("projects")) {
        let sessions = subdirs(&root)
            .flat_map(|project| jsonl_files(&project))
            .collect();
        logs.push(AgentLog {
            agent: Agent::ClaudeCode,
            root,
            sessions,
        });
    }

    // Codex: `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl`.
    if let Some(root) = dir("CODEX_HOME", ".codex").map(|d| d.join("sessions")) {
        let mut sessions = Vec::new();
        collect_jsonl(&root, 4, &mut sessions);
        logs.push(AgentLog {
            agent: Agent::Codex,
            root,
            sessions,
        });
    }

    logs.retain(|log| !log.sessions.is_empty());
    for log in &mut logs {
        log.sessions.sort_by(|a, b| a.path.cmp(&b.path));
    }
    logs
}

fn subdirs(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
}

/// The `.jsonl` files directly inside `dir`.
fn jsonl_files(dir: &Path) -> Vec<SessionFile> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .map(|e| SessionFile {
            modified: e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| Timestamp::try_from(t).ok()),
            path: e.path(),
        })
        .collect()
}

/// `.jsonl` files in `dir` and its subfolders, down to `depth` levels.
fn collect_jsonl(dir: &Path, depth: usize, out: &mut Vec<SessionFile>) {
    out.extend(jsonl_files(dir));
    if depth > 0 {
        for sub in subdirs(dir) {
            collect_jsonl(&sub, depth - 1, out);
        }
    }
}

/// What the recap says about your coding agents.
#[derive(Debug, Clone, Serialize)]
pub struct AgentReport {
    pub sources: Vec<AgentSource>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSource {
    pub agent: Agent,
    pub path: String,
    /// Sessions active during the year, going by when each log was last written.
    pub sessions: usize,
}

/// Builds the agent side of the recap from the logs chosen for it.
pub fn build(logs: &[&AgentLog], year: i16, tz: &TimeZone, home: Option<&Path>) -> AgentReport {
    AgentReport {
        sources: logs
            .iter()
            .map(|log| AgentSource {
                agent: log.agent,
                path: display_path(&log.root, home),
                sessions: log
                    .sessions
                    .iter()
                    .filter(|s| {
                        s.modified
                            .is_none_or(|m| m.to_zoned_datetime(tz.clone()).year() == year)
                    })
                    .count(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "{}\n").unwrap();
    }

    #[test]
    fn finds_claude_code_and_codex_sessions() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        touch(&h.join(".claude/projects/-work-app/aaa.jsonl"));
        touch(&h.join(".claude/projects/-work-app/bbb.jsonl"));
        touch(&h.join(".claude/projects/-work-app/aaa/subagents/agent-1.jsonl"));
        touch(&h.join(".claude/projects/-work-api/ccc.jsonl"));
        touch(&h.join(".claude/projects/-work-api/notes.txt"));
        touch(&h.join(".codex/sessions/2026/03/04/rollout-1.jsonl"));
        let locations = Locations {
            home: Some(h.to_path_buf()),
            ..Default::default()
        };

        let logs = discover(&locations, |_| None);
        let counts: Vec<_> = logs.iter().map(|l| (l.agent, l.sessions.len())).collect();
        assert_eq!(counts, [(Agent::ClaudeCode, 3), (Agent::Codex, 1)]);
        assert!(logs[0].span().is_some());

        // Environment variables move each agent's folder.
        let elsewhere = tempfile::tempdir().unwrap();
        touch(&elsewhere.path().join("projects/p/x.jsonl"));
        let moved = elsewhere.path().as_os_str().to_owned();
        let logs = discover(&locations, |key| {
            (key == "CLAUDE_CONFIG_DIR").then(|| moved.clone())
        });
        assert_eq!(logs[0].root, elsewhere.path().join("projects"));
        assert_eq!(logs[0].sessions.len(), 1);
    }

    #[test]
    fn leaves_out_agents_without_sessions() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".codex/sessions")).unwrap();
        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        assert!(discover(&locations, |_| None).is_empty());
    }

    #[test]
    fn counts_sessions_active_in_the_year() {
        let at = |s: &str| Some(s.parse::<Timestamp>().unwrap());
        let log = AgentLog {
            agent: Agent::ClaudeCode,
            root: PathBuf::from("/h/.claude/projects"),
            sessions: [at("2025-12-31T12:00:00Z"), at("2026-01-02T00:00:00Z"), None]
                .into_iter()
                .enumerate()
                .map(|(i, modified)| SessionFile {
                    path: PathBuf::from(format!("{i}.jsonl")),
                    modified,
                })
                .collect(),
        };
        let report = build(&[&log], 2026, &TimeZone::UTC, Some(Path::new("/h")));
        assert_eq!(report.sources[0].sessions, 2);
        assert_eq!(
            report.sources[0].path.replace('\\', "/"),
            "~/.claude/projects"
        );
    }
}
