//! Codex: sessions, models, and token totals from its thread index, `state_<n>.sqlite` in
//! `$CODEX_HOME` (default `~/.codex`).
//!
//! Checked on 2026-12-10 against `state_5.sqlite`: its `threads` table has a row per session
//! with `rollout_path`, `created_at` and `updated_at` (Unix seconds), `model`, and
//! `tokens_used`, a single total. Only those columns are read; titles, first messages,
//! folders, and git details are not. The transcripts themselves
//! (`sessions/YYYY/MM/DD/rollout-*.jsonl`) aren't read yet, so Codex adds sessions and
//! tokens to the recap but no tools, commands, or prompts.

use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};

/// One Codex session from the index.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    /// Where its transcript is (or was).
    pub rollout: PathBuf,
    pub created: Timestamp,
    pub updated: Timestamp,
    /// The model ID, e.g. `gpt-5.4`.
    pub model: String,
    /// All tokens the session used, of every kind.
    pub tokens: u64,
}

/// The newest thread index in `home`: `state_5.sqlite` over `state_4.sqlite`.
pub fn find_index(home: &Path) -> Option<PathBuf> {
    fs::read_dir(home)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let version: u32 = name
                .strip_prefix("state_")?
                .strip_suffix(".sqlite")?
                .parse()
                .ok()?;
            Some((version, e.path()))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, path)| path)
}

/// Sessions that used tokens. Ones that didn't never did any work: Codex indexes every
/// `codex exec` run, and scripts can start thousands of those. `None` if the index can't be
/// read, say because its layout changed.
pub fn threads(index: &Path) -> Option<Vec<Thread>> {
    let conn = Connection::open_with_flags(
        index,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let mut statement = conn
        .prepare(
            "SELECT rollout_path, created_at, updated_at, model, tokens_used FROM threads
             WHERE tokens_used > 0",
        )
        .ok()?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .ok()?;
    Some(
        rows.flatten()
            .filter_map(|(rollout, created, updated, model, tokens)| {
                Some(Thread {
                    rollout: PathBuf::from(rollout),
                    created: Timestamp::from_second(created).ok()?,
                    updated: Timestamp::from_second(updated).ok()?,
                    model: model.unwrap_or_default(),
                    tokens: u64::try_from(tokens).ok()?,
                })
            })
            .collect(),
    )
}

/// What a set of Codex sessions adds up to over a span of time.
#[derive(Debug, Default, PartialEq)]
pub struct CodexStats {
    pub sessions: usize,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// Tokens by model ID, in the order models first appear.
    pub models: Vec<(String, u64)>,
}

/// Sessions started in `[start, end)`.
pub fn read(threads: &[Thread], start: Timestamp, end: Timestamp) -> CodexStats {
    let mut stats = CodexStats::default();
    for thread in threads
        .iter()
        .filter(|t| t.created >= start && t.created < end)
    {
        stats.sessions += 1;
        stats.first = Some(
            stats
                .first
                .map_or(thread.created, |f| f.min(thread.created)),
        );
        let last = thread.updated.max(thread.created).min(end);
        stats.last = Some(stats.last.map_or(last, |l| l.max(last)));
        match stats.models.iter_mut().find(|(m, _)| *m == thread.model) {
            Some((_, tokens)) => *tokens += thread.tokens,
            None => stats.models.push((thread.model.clone(), thread.tokens)),
        }
    }
    stats
}

/// A model's name as OpenAI writes it, `gpt-5.1-codex-mini` → `GPT-5.1-Codex-Mini`, for
/// OpenAI's own models only. Others, such as fine-tunes (`ft:gpt-4o:my-org:…`), whose IDs
/// can name a company or project, get `None`.
pub fn model_name(id: &str) -> Option<String> {
    let family = id.split('-').next()?;
    let openai = family == "gpt"
        || family == "codex"
        || (family.starts_with('o')
            && family[1..].chars().all(|c| c.is_ascii_digit())
            && family.len() > 1);
    let tidy = id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.');
    if !openai || !tidy || id.len() > 40 {
        return None;
    }
    // The o-series is written in lowercase: `o3`, `o4-mini`.
    if family.starts_with('o') {
        return Some(id.to_string());
    }
    Some(
        id.split('-')
            .map(|part| match part {
                "gpt" => "GPT".to_string(),
                _ => {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                        .unwrap_or_default()
                }
            })
            .collect::<Vec<_>>()
            .join("-"),
    )
}

/// A thread index shaped like Codex's `state_5.sqlite`, with the columns that hold
/// private text filled in, to check they're never read.
#[cfg(test)]
pub(super) fn sample_index(dir: &Path) -> PathBuf {
    let path = dir.join("state_5.sqlite");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL,
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, source TEXT NOT NULL,
            model_provider TEXT NOT NULL, cwd TEXT NOT NULL, title TEXT NOT NULL,
            tokens_used INTEGER NOT NULL DEFAULT 0, first_user_message TEXT, model TEXT);
         INSERT INTO threads VALUES
            ('a', '/h/.codex/sessions/2026/03/27/rollout-a.jsonl', 1774621442, 1774621551,
             'vscode', 'openai', '/secret/project', 'Secret title', 348742,
             'my private prompt', 'gpt-5.4'),
            ('b', '/h/.codex/sessions/2026/03/28/rollout-b.jsonl', 1774700000, 1774700100,
             'exec', 'openai', '/secret/project', 'x', 0, 'x', 'gpt-5.1-codex-mini'),
            ('c', '/h/.codex/sessions/2026/04/01/rollout-c.jsonl', 1775000000, 1775003600,
             'cli', 'openai', '/secret/project', 'x', 1000, 'x', 'gpt-5.4'),
            ('d', '/h/.codex/sessions/2025/12/31/rollout-d.jsonl', 1767200000, 1767210000,
             'cli', 'openai', '/secret/project', 'x', 5000, 'x', NULL);",
    )
    .unwrap();
    // Newer files win; anything else is ignored.
    fs::write(dir.join("state_4.sqlite"), "old").unwrap();
    fs::write(dir.join("state_x.sqlite"), "odd").unwrap();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sessions_that_did_work() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_index(dir.path());
        assert_eq!(find_index(dir.path()), Some(path.clone()));
        let threads = threads(&path).unwrap();
        assert_eq!(threads.len(), 3, "the zero-token exec run isn't a session");
        assert!(format!("{threads:?}").find("ecret").is_none());

        let stats = read(
            &threads,
            "2026-01-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        );
        assert_eq!(stats.sessions, 2);
        assert_eq!(stats.models, [("gpt-5.4".to_string(), 349_742)]);
        assert_eq!(
            stats.first.map(|t| t.to_string()),
            Some("2026-03-27T14:24:02Z".into())
        );
        assert_eq!(
            stats.last.map(|t| t.to_string()),
            Some("2026-04-01T00:33:20Z".into())
        );
    }

    #[test]
    fn unreadable_indexes_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state_5.sqlite");
        fs::write(&path, "not a database").unwrap();
        assert_eq!(threads(&path), None);
        let conn = Connection::open(dir.path().join("state_6.sqlite")).unwrap();
        conn.execute_batch("CREATE TABLE threads (id TEXT)")
            .unwrap();
        assert_eq!(threads(&dir.path().join("state_6.sqlite")), None);
    }

    #[test]
    fn names_openai_models_only() {
        assert_eq!(model_name("gpt-5.4").as_deref(), Some("GPT-5.4"));
        assert_eq!(
            model_name("gpt-5.1-codex-mini").as_deref(),
            Some("GPT-5.1-Codex-Mini")
        );
        assert_eq!(model_name("o4-mini").as_deref(), Some("o4-mini"));
        assert_eq!(model_name("ft:gpt-4o:acme:secret-project"), None);
        assert_eq!(model_name("my-company-model"), None);
        assert_eq!(model_name("oops"), None);
        assert_eq!(model_name(""), None);
    }
}
