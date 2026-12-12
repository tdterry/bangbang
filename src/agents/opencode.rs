//! opencode: sessions in its database, `opencode/opencode.db` under `$XDG_DATA_HOME`
//! (default `~/.local/share`).
//!
//! Checked on 2026-12-11 against opencode 2.5.1, which keeps sessions in three tables:
//! - `session_v2`: a row per session, with `parent_id` set for subagents' sessions.
//! - `session_message`: `type` (`user`, `assistant`, `idle`), `time_created` (Unix
//!   milliseconds), and a JSON `data` column: what you typed (`text`) on user messages, and
//!   on assistant messages `model.id` and `tokens`. Token kinds don't overlap: `input`
//!   leaves out cached input and `output` leaves out `reasoning`.
//! - `session_part`: each response's parts by `type`; `tool` parts carry the tool's `name`
//!   and, for the shell tool, `state.input.command`, and `text` parts what the agent wrote.
//!
//! The older `session`, `message`, and `part` tables are empty there and aren't read.
//! Session titles, folders, and file contents are never selected. As with Claude Code, only
//! numbers are kept: text is scored or parsed and dropped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;

use super::prompts;
use super::{
    AgentSaid, SHELL_TOOL, SessionFile, Transcripts, Usage, active_time, programs_in, tool_category,
};

/// The database in opencode's data folder.
pub fn database(data_dir: &Path) -> PathBuf {
    data_dir.join("opencode.db")
}

fn open(db: &Path) -> Option<Connection> {
    Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

/// Your sessions, not subagents', with when each was last updated. `None` if the database
/// can't be read, say because its layout changed.
pub fn sessions(db: &Path) -> Option<Vec<SessionFile>> {
    let conn = open(db)?;
    let mut statement = conn
        .prepare("SELECT time_updated FROM session_v2 WHERE parent_id IS NULL")
        .ok()?;
    let rows = statement.query_map([], |row| row.get::<_, i64>(0)).ok()?;
    Some(
        rows.flatten()
            .map(|updated| SessionFile {
                path: db.to_path_buf(),
                modified: Timestamp::from_millisecond(updated).ok(),
            })
            .collect(),
    )
}

/// What the sessions in `db` add up to in `start..end`. `None` if it can't be read.
pub fn read(db: &Path, start: Timestamp, end: Timestamp) -> Option<Transcripts> {
    let conn = open(db)?;
    let range = (start.as_millisecond(), end.as_millisecond());

    // Subagents' sessions count toward tools, commands, and tokens, but the messages in
    // them come from the agent that started them, not from you.
    let mut subagent: HashMap<String, bool> = HashMap::new();
    let mut statement = conn
        .prepare("SELECT id, parent_id IS NOT NULL FROM session_v2")
        .ok()?;
    for row in statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })
        .ok()?
        .flatten()
    {
        subagent.insert(row.0, row.1);
    }

    let mut out = Transcripts::default();
    let mut times: HashMap<String, Vec<Timestamp>> = HashMap::new();
    let mut previous_prompt: HashMap<String, Option<u64>> = HashMap::new();

    let mut statement = conn
        .prepare(
            "SELECT session_id, type, time_created, data FROM session_message
             ORDER BY session_id, seq",
        )
        .ok()?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .ok()?;
    for (session, kind, created, data) in rows.flatten() {
        let Ok(at) = Timestamp::from_millisecond(created) else {
            continue;
        };
        out.earliest = Some(out.earliest.map_or(at, |e| e.min(at)));
        if created < range.0 || created >= range.1 || kind == "idle" {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Message>(&data) else {
            out.skipped_lines += 1;
            continue;
        };
        times.entry(session.clone()).or_default().push(at);
        match kind.as_str() {
            "user" if !subagent.get(&session).copied().unwrap_or(false) => {
                let Some(text) = message.text.filter(|t| !t.trim().is_empty()) else {
                    continue;
                };
                let score = prompts::score(&text);
                let mut counts = score.counts;
                let previous = previous_prompt.entry(session).or_default();
                if score.fingerprint.is_some() && score.fingerprint == *previous {
                    counts.repeats = 1;
                }
                *previous = score.fingerprint;
                out.prompts.add(&counts);
            }
            "assistant" => {
                if let Some(usage) = message.usage(at) {
                    out.usage.push(usage);
                }
            }
            _ => {}
        }
    }

    let mut statement = conn
        .prepare(
            "SELECT session_id, type, time_created, data FROM session_part
             WHERE type IN ('tool', 'text')",
        )
        .ok()?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .ok()?;
    for (session, kind, created, data) in rows.flatten() {
        if created < range.0 || created >= range.1 {
            continue;
        }
        let (Ok(at), Ok(part)) = (
            Timestamp::from_millisecond(created),
            serde_json::from_str::<Part>(&data),
        ) else {
            out.skipped_lines += 1;
            continue;
        };
        times.entry(session).or_default().push(at);
        if kind == "tool" {
            let tool = tool_category(part.name.as_deref().unwrap_or_default());
            out.add_tool_call(tool);
            let command = part.state.and_then(|s| s.input).and_then(|i| i.command);
            if let Some(command) = command
                && tool == SHELL_TOOL
            {
                out.add_programs(programs_in(&command));
            }
        } else if let Some(text) = part.text {
            let said: AgentSaid = prompts::agent_said(&text);
            out.said.add(&said);
        }
    }

    for (session, mut times) in times {
        times.sort();
        let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
            continue;
        };
        if subagent.get(&session).copied().unwrap_or(false) {
            out.subagents += 1;
            out.first = Some(out.first.map_or(first, |f| f.min(first)));
            out.last = Some(out.last.map_or(last, |l| l.max(last)));
        } else {
            out.add_session(first, last, active_time(&times));
        }
    }
    out.usage
        .sort_by(|a, b| a.model.cmp(&b.model).then(a.at.cmp(&b.at)));
    Some(out)
}

// The fields read from each row's JSON. Everything else is skipped.

#[derive(Deserialize)]
struct Message {
    /// What you typed, on user messages.
    text: Option<String>,
    model: Option<Model>,
    tokens: Option<Tokens>,
}

impl Message {
    fn usage(&self, at: Timestamp) -> Option<Usage> {
        let t = self.tokens.as_ref()?;
        let cache = t.cache.as_ref();
        let usage = Usage {
            at: Some(at),
            model: self
                .model
                .as_ref()
                .and_then(|m| m.id.clone())
                .unwrap_or_default(),
            input: t.input.unwrap_or(0),
            // Reasoning is billed as output.
            output: t.output.unwrap_or(0) + t.reasoning.unwrap_or(0),
            cache_read: cache.and_then(|c| c.read).unwrap_or(0),
            cache_write_5m: cache.and_then(|c| c.write).unwrap_or(0),
            ..Default::default()
        };
        (usage.tokens() > 0).then_some(usage)
    }
}

#[derive(Deserialize)]
struct Model {
    id: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    input: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    cache: Option<Cache>,
}

#[derive(Deserialize)]
struct Cache {
    read: Option<u64>,
    write: Option<u64>,
}

#[derive(Deserialize)]
struct Part {
    /// A tool part's tool.
    name: Option<String>,
    state: Option<State>,
    /// A text part's text.
    text: Option<String>,
}

#[derive(Deserialize)]
struct State {
    input: Option<Input>,
}

#[derive(Deserialize)]
struct Input {
    command: Option<String>,
}

/// A database shaped like opencode 2.5's, with a session, a subagent's session, and the
/// columns that hold private text filled in, to check they're never read.
#[cfg(test)]
pub(crate) fn sample_db(dir: &Path) -> PathBuf {
    let path = database(dir);
    std::fs::create_dir_all(dir).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, project_id TEXT, parent_id TEXT,
            directory TEXT, title TEXT, model TEXT, time_created INTEGER, time_updated INTEGER);
         CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT,
            seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INTEGER,
            type TEXT, call_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT);",
    )
    .unwrap();
    // 2026-06-01T10:00:00Z, in milliseconds.
    let t = |seconds: i64| 1_780_308_000_000 + seconds * 1000;
    let sessions = [
        ("s1", None, t(0), t(1400)),
        ("s2", Some("s1"), t(60), t(90)),
    ];
    for (id, parent, created, updated) in sessions {
        conn.execute(
            "INSERT INTO session_v2 VALUES (?1, 'p', ?2, '/secret/project', 'Secret title',
                '{\"id\":\"claude-sonnet-4-5\",\"providerID\":\"anthropic\"}', ?3, ?4)",
            rusqlite::params![id, parent, created, updated],
        )
        .unwrap();
    }
    let tokens = |model: &str, input: u64, output: u64, reasoning: u64, read: u64| {
        format!(
            r#"{{"agent":"build","model":{{"id":"{model}","providerID":"x","variant":"default"}},"tokens":{{"input":{input},"output":{output},"reasoning":{reasoning},"cache":{{"read":{read},"write":50}}}},"cost":0,"finish":"stop","time":{{"created":0,"completed":0}}}}"#
        )
    };
    let messages = [
        ("m1", "s1", "user", 1, t(1), r#"{"text":"please fix the failing build","files":[],"agents":[],"time":{"created":0}}"#.to_string()),
        ("m2", "s1", "assistant", 2, t(5), tokens("claude-sonnet-4-5", 100, 10, 5, 1000)),
        ("m3", "s1", "idle", 3, t(30), r#"{"outcome":"succeeded","time":{"created":0}}"#.to_string()),
        ("m4", "s1", "user", 4, t(1300), r#"{"text":"please fix the failing build","files":[],"agents":[]}"#.to_string()),
        ("m5", "s1", "assistant", 5, t(1400), tokens("big-pickle", 200, 20, 0, 2000)),
        // The subagent's task comes from the agent, not from you.
        ("m6", "s2", "user", 1, t(60), r#"{"text":"Please find the secret config files"}"#.to_string()),
        ("m7", "s2", "assistant", 2, t(90), tokens("big-pickle", 300, 30, 0, 0)),
        ("m8", "s1", "assistant", 6, t(-86_400 * 200), tokens("big-pickle", 1, 1, 0, 0)),
    ];
    for (id, session, kind, seq, created, data) in messages {
        conn.execute(
            "INSERT INTO session_message VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
            rusqlite::params![id, session, kind, seq, created, data],
        )
        .unwrap();
    }
    let parts = [
        (
            "m2",
            "s1",
            "reasoning",
            None,
            t(3),
            r#"{"text":"secret thoughts"}"#,
        ),
        (
            "m2",
            "s1",
            "tool",
            Some("c1"),
            t(4),
            r#"{"name":"shell","state":{"status":"completed","input":{"command":"cargo build && git status"},"metadata":{"exit":0}}}"#,
        ),
        (
            "m2",
            "s1",
            "tool",
            Some("c2"),
            t(4),
            r#"{"name":"read","state":{"status":"completed","input":{"path":"/secret/project/main.rs"}}}"#,
        ),
        (
            "m2",
            "s1",
            "text",
            None,
            t(5),
            r#"{"text":"Sorry about that, the build passes now."}"#,
        ),
        (
            "m7",
            "s2",
            "tool",
            Some("c3"),
            t(80),
            r#"{"name":"glob","state":{"input":{"pattern":"**/secret*"}}}"#,
        ),
        (
            "m5",
            "s1",
            "tool",
            Some("c4"),
            t(1390),
            r#"{"name":"acme_deploy","state":{"input":{}}}"#,
        ),
        ("m5", "s1", "tool", Some("c5"), t(1395), r#"not json"#),
    ];
    for (message, session, kind, call, created, data) in parts {
        conn.execute(
            "INSERT INTO session_part VALUES (?1, ?2, 0, ?3, ?4, ?5, ?5, ?6)",
            rusqlite::params![message, session, kind, call, created, data],
        )
        .unwrap();
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn year() -> (Timestamp, Timestamp) {
        (
            "2026-01-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        )
    }

    #[test]
    fn lists_your_sessions_not_subagents() {
        let dir = tempfile::tempdir().unwrap();
        let db = sample_db(dir.path());
        let sessions = sessions(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0].modified,
            Some("2026-06-01T10:23:20Z".parse().unwrap())
        );
    }

    #[test]
    fn reads_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let db = sample_db(dir.path());
        let (start, end) = year();
        let stats = read(&db, start, end).unwrap();
        assert_eq!((stats.sessions, stats.subagents), (1, 1));
        // Two prompts from you, the second a repeat; the subagent's task isn't yours.
        let p = stats.prompts;
        assert_eq!((p.prompts, p.please, p.repeats), (2, 2, 1));
        // Three responses in the year; reasoning counts as output.
        assert_eq!(stats.usage.len(), 3);
        let input: u64 = stats.usage.iter().map(|u| u.input).sum();
        let output: u64 = stats.usage.iter().map(|u| u.output).sum();
        let read: u64 = stats.usage.iter().map(|u| u.cache_read).sum();
        assert_eq!((input, output, read), (600, 65, 3000));
        assert!(stats.usage.iter().any(|u| u.model == "claude-sonnet-4-5"));
        let mut tools: Vec<_> = stats.tools.iter().map(|(t, n)| (*t, *n)).collect();
        tools.sort();
        assert_eq!(
            tools,
            [("Bash", 1), ("Glob", 1), ("Other tools", 1), ("Read", 1)]
        );
        assert_eq!(stats.skipped_lines, 1);
        assert_eq!(stats.shell_commands, 1);
        let mut programs: Vec<_> = stats.programs.keys().cloned().collect();
        programs.sort();
        assert_eq!(programs, ["cargo", "git"]);
        assert_eq!(stats.said.apologies, 1);
        // From the first prompt to the last response, minus the 21-minute pause between them.
        assert_eq!(stats.active.as_secs(), 4 + 100);
        assert_eq!(stats.first, Some("2026-06-01T10:00:01Z".parse().unwrap()));
        assert!(stats.earliest < stats.first);
    }

    #[test]
    fn unreadable_databases_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path());
        std::fs::write(&db, "not a database").unwrap();
        let (start, end) = year();
        assert!(sessions(&db).is_none());
        assert!(read(&db, start, end).is_none());
        // An older layout, without the tables read here.
        let other = dir.path().join("old.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE session (id TEXT)")
            .unwrap();
        assert!(read(&other, start, end).is_none());
    }
}
