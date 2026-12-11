//! Codex: its transcripts, `sessions/YYYY/MM/DD/rollout-*.jsonl` in `$CODEX_HOME` (default
//! `~/.codex`), and its thread index, `state_<n>.sqlite`, for sessions whose transcripts are
//! gone.
//!
//! Archived sessions move to one flat folder, `archived_sessions/`. Codex compresses any
//! transcript it hasn't written to for a week, archived or not, into plain zstd next to
//! where it was (`rollout-*.jsonl.zst`, same modification time), and decompresses it
//! again to resume the session. When both copies are there, the plain one is current.
//! The index may still name the `.jsonl`, so transcripts are matched without the `.zst`.
//! (From Codex's source, `codex-rs/rollout/src/compression.rs`, on 2026-12-11.)
//!
//! The index was checked on 2026-12-10 against `state_5.sqlite`: its `threads` table has a
//! row per session with `rollout_path`, `created_at` and `updated_at` (Unix seconds),
//! `model`, and `tokens_used`, a single total. Only those columns are read; titles, first
//! messages, folders, and git details are not.
//!
//! The transcripts were checked on 2026-12-11 against Codex CLI 0.162. Each line is
//! `{timestamp, type, payload}`:
//! - `turn_context` lines carry the model for the turns after them.
//! - `token_usage_record` lines carry one response's tokens (`usage`) and its
//!   `response_id`, but no model. `event_msg` lines of type `token_count` repeat them as
//!   `info.last_token_usage`, and are read instead in files without records. Input counts
//!   include cached input, as in OpenAI's API, and output counts include reasoning.
//! - `event_msg` lines of type `item_completed` carry what you typed (`UserMessage`), what
//!   the agent wrote (`AgentMessage`), and the commands it ran (`CommandExecution`, an argv
//!   such as `["zsh", "-lc", "<script>"]`).
//! - `response_item` lines carry tool calls (`custom_tool_call`, `function_call`) by name.
//!
//! As with Claude Code, only numbers are kept: text is scored or parsed and dropped.

use std::borrow::Cow;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use ruzstd::decoding::StreamingDecoder;
use serde::Deserialize;

use super::prompts::{self, PromptCounts};
use super::{Programs, SessionFile, Transcripts, Usage, active_time, programs_in, tool_category};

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

/// Whether `path` is a transcript: `rollout-*.jsonl`, or `rollout-*.jsonl.zst` compressed.
pub fn is_rollout(path: &Path) -> bool {
    let plain = plain_path(path);
    plain.extension().is_some_and(|x| x == "jsonl")
        && plain
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("rollout-"))
}

/// Whether `path` is a compressed transcript.
fn is_compressed(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "zst")
}

/// A transcript's path without `.zst`: the same for both copies, and how the index may
/// still name a compressed one.
pub fn plain_path(path: &Path) -> PathBuf {
    if is_compressed(path) {
        path.with_extension("")
    } else {
        path.to_path_buf()
    }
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

/// Reads the transcripts among `sessions` for activity in `start..end`. Files last written
/// before `start` are skipped unread, and files that are gone are skipped.
///
/// Also returns the transcripts that were read, by [`plain_path`], so the index's entries
/// for them can be left out.
pub fn read_rollouts(
    sessions: &[SessionFile],
    start: Timestamp,
    end: Timestamp,
) -> (Transcripts, HashSet<PathBuf>) {
    let mut out = Transcripts::default();
    let mut read = HashSet::new();
    // Keyed by response, prompt, and call ID, so forked sessions that copy earlier lines
    // count them once.
    let mut usage: HashMap<u64, Usage> = HashMap::new();
    let mut prompts: HashMap<u64, PromptCounts> = HashMap::new();
    let mut said: HashMap<u64, super::AgentSaid> = HashMap::new();
    let mut tool_calls: HashMap<u64, &'static str> = HashMap::new();
    let mut commands: HashMap<u64, Programs> = HashMap::new();
    for session in sessions {
        if session.modified.is_some_and(|m| m < start) {
            continue;
        }
        let Some(file) = read_rollout(&session.path, start, end) else {
            continue;
        };
        read.insert(plain_path(&session.path));
        out.skipped_lines += file.skipped;
        out.earliest = out.earliest.into_iter().chain(file.earliest).min();
        if let (Some(first), Some(last)) = (file.times.first(), file.times.last()) {
            out.add_session(*first, *last, active_time(&file.times));
        }
        for (key, u) in file.usage {
            match usage.entry(key) {
                Entry::Occupied(mut e) => e.get_mut().merge(&u),
                Entry::Vacant(e) => {
                    e.insert(u);
                }
            }
        }
        for (key, counts) in file.prompts {
            prompts.entry(key).or_insert(counts);
        }
        for (key, s) in file.said {
            said.entry(key).or_insert(s);
        }
        for (key, tool) in file.tool_calls {
            tool_calls.entry(key).or_insert(tool);
        }
        for (key, programs) in file.commands {
            commands.entry(key).or_insert(programs);
        }
    }
    out.usage = usage.into_values().collect();
    out.usage
        .sort_by(|a, b| a.model.cmp(&b.model).then(a.at.cmp(&b.at)));
    for counts in prompts.values() {
        out.prompts.add(counts);
    }
    for s in said.values() {
        out.said.add(s);
    }
    for tool in tool_calls.into_values() {
        out.add_tool_call(tool);
    }
    for programs in commands.into_values() {
        out.add_programs(programs);
    }
    (out, read)
}

/// One transcript's findings.
#[derive(Default)]
struct Rollout {
    /// Activity in the span, in order.
    times: Vec<Timestamp>,
    earliest: Option<Timestamp>,
    usage: Vec<(u64, Usage)>,
    prompts: Vec<(u64, PromptCounts)>,
    said: Vec<(u64, super::AgentSaid)>,
    tool_calls: Vec<(u64, &'static str)>,
    commands: Vec<(u64, Programs)>,
    skipped: usize,
}

fn read_rollout(path: &Path, start: Timestamp, end: Timestamp) -> Option<Rollout> {
    let file = File::open(path).ok()?;
    let source: Box<dyn Read> = if is_compressed(path) {
        Box::new(StreamingDecoder::new(BufReader::new(file)).ok()?)
    } else {
        Box::new(file)
    };
    let mut reader = BufReader::with_capacity(1 << 16, source);
    let mut out = Rollout::default();
    let mut buf = Vec::new();
    let mut line_number = 0u64;
    let mut model = String::new();
    let mut previous_prompt: Option<u64> = None;
    // Token counts from `token_count` events, used when the file has no usage records.
    let mut counted: Vec<(u64, Usage)> = Vec::new();
    let mut previous_total: Option<TokenUsage> = None;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        line_number += 1;
        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(line) = serde_json::from_slice::<Line>(&buf) else {
            out.skipped += 1;
            continue;
        };
        let Some(at) = line
            .timestamp
            .as_deref()
            .and_then(|t| t.parse::<Timestamp>().ok())
        else {
            continue;
        };
        out.earliest = Some(out.earliest.map_or(at, |e| e.min(at)));
        let Some(payload) = line.payload else {
            continue;
        };
        let kind = payload.kind.as_deref().unwrap_or_default();
        // The model applies to later turns, whenever they are.
        if line.kind.as_deref() == Some("turn_context")
            && let Some(m) = &payload.model
        {
            model = m.to_string();
        }
        if at < start || at >= end {
            continue;
        }
        let key = |id: Option<&str>| id.map(hash).unwrap_or_else(|| hash(&(path, line_number)));
        match (line.kind.as_deref().unwrap_or_default(), kind) {
            ("token_usage_record", _) => {
                if let Some(u) = &payload.usage {
                    out.usage
                        .push((key(payload.response_id.as_deref()), u.to_usage(&model, at)));
                    out.times.push(at);
                }
            }
            ("event_msg", "token_count") => {
                let info = payload.info.as_ref();
                let total = info.and_then(|i| i.total_token_usage.clone());
                // The same totals again: a repeat, not a new response.
                if total.is_some() && total == previous_total {
                    continue;
                }
                previous_total = total;
                if let Some(u) = info.and_then(|i| i.last_token_usage.as_ref()) {
                    counted.push((key(None), u.to_usage(&model, at)));
                    out.times.push(at);
                }
            }
            ("event_msg", "item_completed") => {
                let Some(item) = &payload.item else {
                    continue;
                };
                let id = key(item.id.as_deref());
                match item.kind.as_deref().unwrap_or_default() {
                    "UserMessage" => {
                        out.times.push(at);
                        let Some(text) = typed(item) else {
                            continue;
                        };
                        let score = prompts::score(&text);
                        let mut counts = score.counts;
                        if score.fingerprint.is_some() && score.fingerprint == previous_prompt {
                            counts.repeats = 1;
                        }
                        previous_prompt = score.fingerprint;
                        out.prompts.push((id, counts));
                    }
                    "AgentMessage" => {
                        out.times.push(at);
                        let mut said = super::AgentSaid::default();
                        for block in item.content.iter().flatten() {
                            if let Some(text) = &block.text {
                                said.add(&prompts::agent_said(text));
                            }
                        }
                        if said != super::AgentSaid::default() {
                            out.said.push((id, said));
                        }
                    }
                    "CommandExecution" => {
                        out.times.push(at);
                        if let Some(argv) = &item.command {
                            out.commands.push((id, programs_in(&script(argv))));
                        }
                    }
                    _ => {}
                }
            }
            ("response_item", "custom_tool_call" | "function_call" | "local_shell_call") => {
                out.times.push(at);
                let name = payload.name.as_deref().unwrap_or("local_shell");
                out.tool_calls
                    .push((key(payload.call_id.as_deref()), tool_category(name)));
            }
            _ => {}
        }
    }
    if out.usage.is_empty() {
        out.usage = counted;
    }
    out.times.sort();
    Some(out)
}

/// What you typed in a `UserMessage`, without blocks Codex wraps in tags.
fn typed(item: &Item) -> Option<String> {
    let mut text = String::new();
    for block in item.content.iter().flatten() {
        let Some(t) = &block.text else {
            continue;
        };
        if t.trim_start().starts_with('<') {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(t);
    }
    (!text.trim().is_empty()).then_some(text)
}

/// The shell script in a command's argv, `["zsh", "-lc", "git status"]` → `git status`, or
/// the argv itself as a command line.
fn script(argv: &[Cow<str>]) -> String {
    let shell = argv
        .first()
        .and_then(|a| Path::new(a.as_ref()).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let is_shell = matches!(shell, "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish");
    match argv {
        [_, flag, script] if is_shell && flag.starts_with('-') && flag.ends_with('c') => {
            script.to_string()
        }
        _ => argv.join(" "),
    }
}

fn hash(value: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

// The fields read from each line. Everything else is skipped without being copied.

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow)]
    payload: Option<Payload<'a>>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    /// On `turn_context` lines.
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    /// On tool calls.
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    call_id: Option<Cow<'a, str>>,
    /// On `token_usage_record` lines.
    #[serde(borrow)]
    response_id: Option<Cow<'a, str>>,
    usage: Option<TokenUsage>,
    /// On `token_count` events.
    info: Option<TokenInfo>,
    /// On `item_completed` events.
    #[serde(borrow)]
    item: Option<Item<'a>>,
}

#[derive(Deserialize)]
struct Item<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    content: Option<Vec<Block<'a>>>,
    #[serde(borrow)]
    command: Option<Vec<Cow<'a, str>>>,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct TokenInfo {
    last_token_usage: Option<TokenUsage>,
    total_token_usage: Option<TokenUsage>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct TokenUsage {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

impl TokenUsage {
    /// Input counts include cached input, so cached and written tokens come out of it.
    fn to_usage(&self, model: &str, at: Timestamp) -> Usage {
        let cached = self.cached_input_tokens.unwrap_or(0);
        let written = self.cache_write_input_tokens.unwrap_or(0);
        Usage {
            at: Some(at),
            model: model.to_string(),
            input: self
                .input_tokens
                .unwrap_or(0)
                .saturating_sub(cached)
                .saturating_sub(written),
            output: self.output_tokens.unwrap_or(0),
            cache_read: cached,
            cache_write_5m: written,
            ..Default::default()
        }
    }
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
pub(crate) mod tests {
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

    /// A made-up session shaped like a real Codex 0.162 transcript: a turn that failed on
    /// one model, the same prompt again on another, two shell commands, and a stray line.
    pub(crate) const FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codex/rollout-2026-06-01T10-00-00-0b1e4c2a.jsonl"
    );

    /// The same session compressed by the zstd tool at level 3, as Codex compresses.
    pub(crate) const COMPRESSED_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codex/rollout-2026-06-01T10-00-00-0b1e4c2a.jsonl.zst"
    );

    fn read_all(paths: &[PathBuf]) -> (Transcripts, HashSet<PathBuf>) {
        let sessions: Vec<_> = paths
            .iter()
            .map(|path| SessionFile {
                path: path.clone(),
                modified: None,
            })
            .collect();
        read_rollouts(
            &sessions,
            "2026-01-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        )
    }

    fn totals(stats: &Transcripts) -> (usize, u64, u64, u64) {
        let input = stats.usage.iter().map(|u| u.input).sum();
        let cached = stats.usage.iter().map(|u| u.cache_read).sum();
        let output = stats.usage.iter().map(|u| u.output).sum();
        (stats.usage.len(), input, cached, output)
    }

    #[test]
    fn reads_a_transcript() {
        let (stats, read) = read_all(&[PathBuf::from(FIXTURE)]);
        assert_eq!(read.len(), 1);
        assert_eq!(stats.sessions, 1);
        assert_eq!(stats.skipped_lines, 1);
        // Cached input comes out of input: 1,000 + 200 + 100 uncached, 2,200 cached.
        assert_eq!(totals(&stats), (3, 1300, 2200, 100));
        // Every response came after the switch to the second model.
        assert!(stats.usage.iter().all(|u| u.model == "gpt-6-luna"));
        assert_eq!(
            stats.usage[0].at,
            Some("2026-06-01T10:00:25Z".parse().unwrap())
        );
        // Three typed prompts (the context Codex adds isn't one), one a retry.
        let p = stats.prompts;
        assert_eq!((p.prompts, p.please, p.thanks, p.repeats), (3, 2, 1, 1));
        assert_eq!(stats.said.apologies, 1);
        assert_eq!(stats.tools.get("Bash"), Some(&2));
        assert_eq!(stats.shell_commands, 2);
        let mut programs: Vec<_> = stats
            .programs
            .iter()
            .map(|(p, n)| (p.as_str(), *n))
            .collect();
        programs.sort();
        assert_eq!(programs, [("git", 1), ("ls", 1), ("wc", 1)]);
        assert_eq!(
            stats
                .subcommands
                .get(&("git".to_string(), "log".to_string())),
            Some(&1)
        );
        // From the first prompt to the last response; no pause was long enough to leave out.
        assert_eq!(stats.active.as_secs(), 304);
        assert_eq!(stats.first, Some("2026-06-01T10:00:01.1Z".parse().unwrap()));
        assert_eq!(stats.last, Some("2026-06-01T10:05:05.1Z".parse().unwrap()));
    }

    #[test]
    fn reads_compressed_transcripts() {
        let (plain, _) = read_all(&[PathBuf::from(FIXTURE)]);
        let (stats, read) = read_all(&[PathBuf::from(COMPRESSED_FIXTURE)]);
        // Known by its plain name, which is how the index may still list it.
        assert_eq!(read, HashSet::from([PathBuf::from(FIXTURE)]));
        assert_eq!((stats.sessions, stats.skipped_lines), (1, 1));
        assert_eq!(totals(&stats), totals(&plain));
        assert_eq!(stats.prompts.prompts, plain.prompts.prompts);
        assert_eq!(stats.shell_commands, plain.shell_commands);
        assert_eq!(stats.active, plain.active);

        // A file that isn't zstd is skipped.
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("rollout-bad.jsonl.zst");
        fs::copy(FIXTURE, &bad).unwrap();
        let (stats, read) = read_all(&[bad]);
        assert!(read.is_empty());
        assert_eq!(stats.sessions, 0);
    }

    #[test]
    fn names_transcripts() {
        for path in ["s/rollout-a.jsonl", "s/rollout-a.jsonl.zst"] {
            assert!(is_rollout(Path::new(path)), "{path}");
        }
        for path in ["s/rollout-a.zst", "s/notes.jsonl", "s/rollout-a.jsonl.tmp"] {
            assert!(!is_rollout(Path::new(path)), "{path}");
        }
        for path in ["s/rollout-a.jsonl.zst", "s/rollout-a.jsonl"] {
            assert_eq!(plain_path(Path::new(path)), Path::new("s/rollout-a.jsonl"));
        }
    }

    #[test]
    fn falls_back_to_token_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-old.jsonl");
        let text = fs::read_to_string(FIXTURE).unwrap();
        let without: Vec<_> = text
            .lines()
            .filter(|l| !l.contains("\"type\": \"token_usage_record\""))
            .collect();
        assert!(without.len() < text.lines().count());
        fs::write(&path, without.join("\n")).unwrap();
        // The same three responses; the repeated count isn't a fourth.
        let (stats, _) = read_all(&[path]);
        assert_eq!(totals(&stats), (3, 1300, 2200, 100));
    }

    #[test]
    fn copies_count_once() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("rollout-fork.jsonl");
        fs::copy(FIXTURE, &copy).unwrap();
        let (stats, read) = read_all(&[PathBuf::from(FIXTURE), copy]);
        assert_eq!((stats.sessions, read.len()), (2, 2));
        assert_eq!(totals(&stats), (3, 1300, 2200, 100));
        assert_eq!(stats.prompts.prompts, 3);
        assert_eq!(stats.shell_commands, 2);
        assert_eq!(stats.programs.values().sum::<usize>(), 3);
    }

    #[test]
    fn gone_and_old_transcripts_are_skipped() {
        let (stats, read) = read_all(&[PathBuf::from("/nowhere/rollout-gone.jsonl")]);
        assert!(read.is_empty());
        assert_eq!(stats.sessions, 0);
        let old = SessionFile {
            path: PathBuf::from(FIXTURE),
            modified: Some("2025-12-01T00:00:00Z".parse().unwrap()),
        };
        let (stats, read) = read_rollouts(
            &[old],
            "2026-01-01T00:00:00Z".parse().unwrap(),
            "2027-01-01T00:00:00Z".parse().unwrap(),
        );
        assert!(read.is_empty(), "last written before the year: not opened");
        assert_eq!(stats.sessions, 0);
    }

    #[test]
    fn finds_the_script_in_a_command() {
        let argv = |a: &[&'static str]| a.iter().map(|s| Cow::Borrowed(*s)).collect::<Vec<_>>();
        assert_eq!(
            script(&argv(&["/bin/zsh", "-lc", "git status"])),
            "git status"
        );
        assert_eq!(script(&argv(&["bash", "-c", "ls | wc -l"])), "ls | wc -l");
        assert_eq!(script(&argv(&["git", "status"])), "git status");
        assert_eq!(
            script(&argv(&["python3", "-c", "print(1)"])),
            "python3 -c print(1)"
        );
    }
}
