//! Claude Code transcripts: `<config>/projects/<project>/<session>.jsonl`, plus the
//! transcripts of the subagents each session started, under `<session>/subagents/`.
//!
//! Lines are read one at a time and only numbers are kept: token usage per API response and
//! scores for the prompts you typed. The format changes often, so anything unexpected (a
//! new line type, a missing field, a line that isn't JSON) is skipped, not an error.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::fmt;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use jiff::Timestamp;
use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::prompts::{self, PromptCounts};
use super::{SessionFile, Usage};

/// What a set of Claude Code transcripts adds up to over a span of time.
#[derive(Debug, Default)]
pub struct ClaudeStats {
    /// Sessions with activity in the span.
    pub sessions: usize,
    /// Subagent transcripts with activity in the span.
    pub subagents: usize,
    /// The first and last activity in the span.
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// The earliest activity in any transcript read, in or before the span.
    pub earliest: Option<Timestamp>,
    /// One entry per API response, however many lines repeat it.
    pub usage: Vec<Usage>,
    pub prompts: PromptCounts,
    /// Lines that weren't JSON or didn't have the expected shape.
    pub skipped_lines: usize,
}

/// Reads the given sessions (and their subagents' transcripts) for activity in
/// `start..end`. Files last written before `start` are skipped unread.
pub fn read(sessions: &[SessionFile], start: Timestamp, end: Timestamp) -> ClaudeStats {
    let mut jobs: Vec<(PathBuf, bool)> = Vec::new();
    for session in sessions {
        if session.modified.is_some_and(|m| m < start) {
            continue;
        }
        jobs.push((session.path.clone(), true));
        let mut subagents = Vec::new();
        collect_subagents(
            &session.path.with_extension("").join("subagents"),
            2,
            &mut subagents,
        );
        jobs.extend(subagents.into_iter().map(|p| (p, false)));
    }

    // Read files in parallel; a few large sessions dominate, so workers take the next file
    // as they finish rather than splitting the list up front.
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(jobs.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..workers.min(jobs.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, main)) = jobs.get(i) else {
                        break;
                    };
                    let stats = read_file(path, *main, start, end);
                    results.lock().unwrap().push(stats);
                }
            });
        }
    });
    merge(results.into_inner().unwrap())
}

/// Subagent transcripts: `subagents/*.jsonl`, and workflow agents a level or two down.
fn collect_subagents(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => collect_subagents(&path, depth - 1, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|x| x == "jsonl") => {
                out.push(path)
            }
            _ => {}
        }
    }
}

/// One file's findings, merged with the others' once all are read.
#[derive(Default)]
struct FileStats {
    main: bool,
    first: Option<Timestamp>,
    last: Option<Timestamp>,
    earliest: Option<Timestamp>,
    /// Keyed by API message ID, so repeats collapse.
    usage: HashMap<u64, Usage>,
    /// Prompt scores, interruptions, and denials, keyed by line ID so replayed lines
    /// (resumed sessions) count once.
    marks: Vec<(u64, PromptCounts)>,
    skipped: usize,
}

fn read_file(path: &Path, main: bool, start: Timestamp, end: Timestamp) -> FileStats {
    let mut stats = FileStats {
        main,
        ..Default::default()
    };
    let Ok(file) = File::open(path) else {
        return stats;
    };
    let mut reader = BufReader::with_capacity(1 << 16, file);
    let mut buf = Vec::new();
    let mut previous_prompt: Option<u64> = None;
    let mut line_number = 0u64;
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
        let line: Line = match serde_json::from_slice(&buf) {
            Ok(line) => line,
            Err(_) => {
                stats.skipped += 1;
                continue;
            }
        };
        let Some(at) = line
            .timestamp
            .as_deref()
            .and_then(|t| t.parse::<Timestamp>().ok())
        else {
            continue;
        };
        stats.earliest = Some(stats.earliest.map_or(at, |e| e.min(at)));
        if at < start || at >= end {
            continue;
        }
        let kind = line.kind.as_deref().unwrap_or_default();
        if kind == "user" || kind == "assistant" {
            stats.first = Some(stats.first.map_or(at, |f| f.min(at)));
            stats.last = Some(stats.last.map_or(at, |l| l.max(at)));
        }
        match kind {
            "assistant" => {
                if let Some(usage) = usage_of(&line) {
                    let key = line
                        .message
                        .as_ref()
                        .and_then(|m| m.id.as_deref())
                        .or(line.request_id.as_deref())
                        .or(line.uuid.as_deref())
                        .map(hash)
                        .unwrap_or_else(|| hash(&(path, line_number)));
                    match stats.usage.entry(key) {
                        Entry::Occupied(mut e) => e.get_mut().merge(&usage),
                        Entry::Vacant(e) => {
                            e.insert(usage);
                        }
                    }
                }
            }
            "user" if main && line.is_sidechain != Some(true) => {
                let key = line
                    .uuid
                    .as_deref()
                    .map(hash)
                    .unwrap_or_else(|| hash(&(path, line_number)));
                let mut counts = PromptCounts::default();
                if line.tool_denial_kind.as_deref() == Some("user-rejected") {
                    counts.denials = 1;
                }
                match typed(&line) {
                    Some(Typed::Prompt(text)) => {
                        let score = prompts::score(&text);
                        counts.add(&score.counts);
                        if score.fingerprint.is_some() && score.fingerprint == previous_prompt {
                            counts.repeats = 1;
                        }
                        previous_prompt = score.fingerprint;
                    }
                    Some(Typed::Interruption) => counts.interruptions = 1,
                    None => {}
                }
                if counts != PromptCounts::default() {
                    stats.marks.push((key, counts));
                }
            }
            _ => {}
        }
    }
    stats
}

fn merge(files: Vec<FileStats>) -> ClaudeStats {
    let mut out = ClaudeStats::default();
    let mut usage: HashMap<u64, Usage> = HashMap::new();
    let mut marks: HashMap<u64, PromptCounts> = HashMap::new();
    for file in files {
        out.skipped_lines += file.skipped;
        out.earliest = min(out.earliest, file.earliest);
        if file.first.is_some() {
            if file.main {
                out.sessions += 1;
            } else {
                out.subagents += 1;
            }
            out.first = min(out.first, file.first);
            out.last = max(out.last, file.last);
        }
        for (key, u) in file.usage {
            match usage.entry(key) {
                Entry::Occupied(mut e) => e.get_mut().merge(&u),
                Entry::Vacant(e) => {
                    e.insert(u);
                }
            }
        }
        for (key, counts) in file.marks {
            marks.entry(key).or_insert(counts);
        }
    }
    out.usage = usage.into_values().collect();
    out.usage.sort_by(|a, b| a.model.cmp(&b.model));
    for counts in marks.values() {
        out.prompts.add(counts);
    }
    out
}

fn min(a: Option<Timestamp>, b: Option<Timestamp>) -> Option<Timestamp> {
    a.into_iter().chain(b).min()
}

fn max(a: Option<Timestamp>, b: Option<Timestamp>) -> Option<Timestamp> {
    a.into_iter().chain(b).max()
}

fn hash(value: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// An assistant line's token usage, if it has any.
fn usage_of(line: &Line) -> Option<Usage> {
    let message = line.message.as_ref()?;
    let u = message.usage.as_ref()?;
    let writes = u.cache_creation.as_ref();
    let write_1h = writes
        .and_then(|w| w.ephemeral_1h_input_tokens)
        .unwrap_or(0);
    // Without the breakdown, every cache write is a 5-minute one, the default.
    let write_5m = writes
        .and_then(|w| w.ephemeral_5m_input_tokens)
        .unwrap_or_else(|| {
            u.cache_creation_input_tokens
                .unwrap_or(0)
                .saturating_sub(write_1h)
        });
    let usage = Usage {
        model: message.model.as_deref().unwrap_or_default().to_string(),
        fast: u.speed.as_deref() == Some("fast"),
        us_only: u.inference_geo.as_deref() == Some("us"),
        input: u.input_tokens.unwrap_or(0),
        output: u.output_tokens.unwrap_or(0),
        cache_write_5m: write_5m,
        cache_write_1h: write_1h,
        cache_read: u.cache_read_input_tokens.unwrap_or(0),
        web_searches: u
            .server_tool_use
            .as_ref()
            .and_then(|s| s.web_search_requests)
            .unwrap_or(0),
    };
    (usage.tokens() > 0 || usage.web_searches > 0).then_some(usage)
}

enum Typed {
    Prompt(String),
    Interruption,
}

/// What a person typed on a `user` line, if anything. Most `user` lines aren't typed:
/// they're tool results, hook and command output, notifications, or context the agent adds.
fn typed(line: &Line) -> Option<Typed> {
    if line.is_meta == Some(true) || line.tool_use_result.is_some() {
        return None;
    }
    // Newer versions say where a prompt came from. Accepted suggestions, scripts (`-p`),
    // and the agent's own messages aren't typed.
    if line
        .prompt_source
        .as_deref()
        .is_some_and(|s| s != "typed" && s != "queued")
    {
        return None;
    }
    if line
        .origin
        .as_ref()
        .is_some_and(|o| o.kind.as_deref() != Some("human"))
    {
        return None;
    }
    let content = line.message.as_ref()?.content.as_ref()?;
    if content.has_tool_result {
        return None;
    }
    let mut text = String::new();
    for block in &content.texts {
        let trimmed = block.trim_start();
        if trimmed.starts_with("[Request interrupted by user") {
            return Some(Typed::Interruption);
        }
        // Wrappers: slash commands, `!` commands, notifications, IDE context, caveats.
        if trimmed.starts_with('<') || trimmed.starts_with("Caveat:") {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(block);
    }
    (!text.trim().is_empty()).then_some(Typed::Prompt(text))
}

// The fields read from each line. Everything else is skipped without being copied.

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow)]
    uuid: Option<Cow<'a, str>>,
    #[serde(borrow)]
    request_id: Option<Cow<'a, str>>,
    is_meta: Option<bool>,
    is_sidechain: Option<bool>,
    tool_use_result: Option<IgnoredAny>,
    #[serde(borrow)]
    prompt_source: Option<Cow<'a, str>>,
    #[serde(borrow)]
    origin: Option<Origin<'a>>,
    #[serde(borrow)]
    tool_denial_kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    message: Option<Message<'a>>,
}

#[derive(Deserialize)]
struct Origin<'a> {
    #[serde(borrow)]
    kind: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct Message<'a> {
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    usage: Option<UsageFields<'a>>,
    #[serde(borrow)]
    content: Option<Content<'a>>,
}

#[derive(Deserialize)]
struct UsageFields<'a> {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
    server_tool_use: Option<ServerToolUse>,
    #[serde(borrow)]
    speed: Option<Cow<'a, str>>,
    #[serde(borrow)]
    inference_geo: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ServerToolUse {
    web_search_requests: Option<u64>,
}

/// A message's content: a string, or a list of blocks. Only text blocks are kept, and only
/// on `user` lines is it ever looked at.
#[derive(Default)]
struct Content<'a> {
    texts: Vec<Cow<'a, str>>,
    has_tool_result: bool,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
}

impl<'de: 'a, 'a> Deserialize<'de> for Content<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for ContentVisitor<'a> {
            type Value = Content<'a>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string or a list of content blocks")
            }

            fn visit_borrowed_str<E: de::Error>(self, s: &'de str) -> Result<Self::Value, E> {
                Ok(Content {
                    texts: vec![Cow::Borrowed(s)],
                    has_tool_result: false,
                })
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                Ok(Content {
                    texts: vec![Cow::Owned(s.to_string())],
                    has_tool_result: false,
                })
            }

            fn visit_string<E: de::Error>(self, s: String) -> Result<Self::Value, E> {
                Ok(Content {
                    texts: vec![Cow::Owned(s)],
                    has_tool_result: false,
                })
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut content = Content::default();
                while let Some(block) = seq.next_element::<Block<'a>>()? {
                    match block.kind.as_deref() {
                        Some("text") => content.texts.extend(block.text),
                        Some("tool_result") => content.has_tool_result = true,
                        _ => {}
                    }
                }
                Ok(content)
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Content::default())
            }
        }

        deserializer.deserialize_any(ContentVisitor(std::marker::PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "2026-01-01T00:00:00Z";
    const END: &str = "2027-01-01T00:00:00Z";

    fn assistant(id: &str, at: &str, model: &str, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{at}","uuid":"u-{id}-{output}","requestId":"req-{id}","message":{{"id":"msg-{id}","model":"{model}","content":[{{"type":"text","text":"Sure, I'll help."}}],"usage":{{"input_tokens":10,"output_tokens":{output},"cache_creation_input_tokens":300,"cache_read_input_tokens":1000,"cache_creation":{{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200}},"server_tool_use":{{"web_search_requests":1}},"service_tier":"standard","speed":"standard","inference_geo":"global"}}}}}}"#
        )
    }

    fn user(uuid: &str, at: &str, content: &str, extra: &str) -> String {
        format!(
            r#"{{"type":"user","timestamp":"{at}","uuid":"{uuid}","isSidechain":false{extra},"message":{{"role":"user","content":{content}}}}}"#
        )
    }

    fn text(s: &str) -> String {
        serde_json::to_string(s).unwrap()
    }

    fn write(dir: &Path, name: &str, lines: &[String]) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    fn session(path: PathBuf) -> SessionFile {
        SessionFile {
            path,
            modified: None,
        }
    }

    fn read_all(sessions: &[SessionFile]) -> ClaudeStats {
        read(sessions, START.parse().unwrap(), END.parse().unwrap())
    }

    #[test]
    fn counts_each_response_once() {
        let dir = tempfile::tempdir().unwrap();
        let t = "2026-03-01T10:00:00Z";
        let main = write(dir.path(), "p/s1.jsonl", &[
            // One response written as three lines; the last has the final output count.
            assistant("a", t, "claude-opus-5-5", 5),
            assistant("a", t, "claude-opus-5-5", 5),
            assistant("a", t, "claude-opus-5-5", 42),
            assistant("b", "2026-03-01T10:01:00Z", "claude-opus-5-5", 7),
            // Before the year: not counted.
            assistant("old", "2025-12-31T23:59:59Z", "claude-opus-5-5", 7),
            // Not usage: other line types, broken lines, synthetic messages.
            r#"{"type":"api-request","timestamp":"2026-03-01T10:00:00Z","params":{"model":"x"}}"#.into(),
            "not json".into(),
            r#"{"type":"assistant","timestamp":"2026-03-01T10:00:00Z","message":{"id":"syn","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}"#.into(),
        ]);
        // A subagent's transcript, and a workflow agent's; a replayed line counts once.
        write(
            dir.path(),
            "p/s1/subagents/agent-1.jsonl",
            &[
                assistant("c", t, "claude-haiku-5-5", 3),
                assistant("b", "2026-03-01T10:01:00Z", "claude-opus-5-5", 7),
            ],
        );
        write(
            dir.path(),
            "p/s1/subagents/workflows/wf_1/agent-2.jsonl",
            &[assistant("d", t, "claude-sonnet-5-5", 1)],
        );
        write(
            dir.path(),
            "p/s1/tool-results/x.jsonl",
            &[assistant("e", t, "claude-sonnet-5-5", 1)],
        );

        let stats = read_all(&[session(main)]);
        assert_eq!((stats.sessions, stats.subagents), (1, 2));
        assert_eq!(stats.skipped_lines, 1);
        let mut outputs: Vec<_> = stats
            .usage
            .iter()
            .map(|u| (u.model.as_str(), u.output))
            .collect();
        outputs.sort();
        assert_eq!(
            outputs,
            [
                ("claude-haiku-5-5", 3),
                ("claude-opus-5-5", 7),
                ("claude-opus-5-5", 42),
                ("claude-sonnet-5-5", 1),
            ]
        );
        let u = &stats.usage[0];
        assert_eq!(
            (
                u.input,
                u.cache_write_5m,
                u.cache_write_1h,
                u.cache_read,
                u.web_searches
            ),
            (10, 100, 200, 1000, 1)
        );
        assert_eq!(stats.first, Some(t.parse().unwrap()));
        assert_eq!(stats.last, Some("2026-03-01T10:01:00Z".parse().unwrap()));
        assert_eq!(
            stats.earliest,
            Some("2025-12-31T23:59:59Z".parse().unwrap())
        );
    }

    #[test]
    fn scores_only_what_you_typed() {
        let dir = tempfile::tempdir().unwrap();
        let t = "2026-05-05T09:00:00Z";
        let main = write(
            dir.path(),
            "p/s.jsonl",
            &[
                user(
                    "1",
                    t,
                    &text("Please add tests, thanks!"),
                    r#","promptSource":"typed","origin":{"kind":"human"}"#,
                ),
                // Older versions don't say where a prompt came from.
                user("2", t, &text("Run the whole test suite again"), ""),
                user("3", t, &text("Run the whole test suite again"), ""),
                // A typed prompt with IDE context in front of it.
                user(
                    "4",
                    t,
                    &format!(
                        r#"[{{"type":"text","text":{}}},{{"type":"text","text":{}}}]"#,
                        text("<ide_opened_file>x</ide_opened_file>"),
                        text("thank you")
                    ),
                    "",
                ),
                user("5", t, &text("[Request interrupted by user]"), ""),
                user(
                    "6",
                    t,
                    &text("[Request interrupted by user for tool use]"),
                    "",
                ),
                // Not typed: tool results, meta lines, wrappers, suggestions, scripts, agents.
                user(
                    "7",
                    t,
                    r#"[{"type":"tool_result","tool_use_id":"x","content":"please"}]"#,
                    r#","toolUseResult":{"stdout":"please"}"#,
                ),
                user(
                    "8",
                    t,
                    r#"[{"type":"tool_result","tool_use_id":"x","content":"no"}]"#,
                    r#","toolDenialKind":"user-rejected""#,
                ),
                user("9", t, &text("please"), r#","isMeta":true"#),
                user(
                    "10",
                    t,
                    &text("<command-name>/commit</command-name> please"),
                    "",
                ),
                user(
                    "11",
                    t,
                    &text("please"),
                    r#","promptSource":"suggestion_accepted","origin":{"kind":"human"}"#,
                ),
                user("12", t, &text("please"), r#","promptSource":"sdk""#),
                user(
                    "13",
                    t,
                    &text("please"),
                    r#","promptSource":"system","origin":{"kind":"task-notification"}"#,
                ),
                // Replayed by a resumed session: same uuid.
                user(
                    "1",
                    t,
                    &text("Please add tests, thanks!"),
                    r#","promptSource":"typed","origin":{"kind":"human"}"#,
                ),
                // Another year.
                user("14", "2025-05-05T09:00:00Z", &text("please"), ""),
            ],
        );
        // Prompts in subagent transcripts were written by the agent, not you.
        write(
            dir.path(),
            "p/s/subagents/agent-1.jsonl",
            &[user("s1", t, &text("please thanks"), "")],
        );

        let p = read_all(&[session(main)]).prompts;
        assert_eq!(p.prompts, 4, "{p:?}");
        assert_eq!((p.please, p.thanks), (1, 2), "{p:?}");
        assert_eq!(p.repeats, 1);
        assert_eq!(p.interruptions, 2);
        assert_eq!(p.denials, 1);
    }

    #[test]
    fn skips_sessions_last_written_before_the_span() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "p/old.jsonl",
            &[assistant("a", "2026-02-01T00:00:00Z", "claude-opus-5-5", 1)],
        );
        let stale = SessionFile {
            path,
            modified: Some("2025-06-01T00:00:00Z".parse().unwrap()),
        };
        let stats = read_all(&[stale]);
        assert_eq!(stats.sessions, 0);
        assert!(stats.usage.is_empty());
        assert_eq!(stats.earliest, None);
    }

    #[test]
    fn tolerates_unexpected_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let t = "2026-05-05T09:00:00Z";
        let main = write(
            dir.path(),
            "p/s.jsonl",
            &[
                // Fields with other types than expected skip the line, not the file.
                format!(
                    r#"{{"type":"user","timestamp":"{t}","uuid":"x","isMeta":"yes","message":{{"content":"please"}}}}"#
                ),
                format!(
                    r#"{{"type":"user","timestamp":"{t}","uuid":"y","message":{{"content":null}}}}"#
                ),
                format!(
                    r#"{{"type":"assistant","timestamp":"{t}","message":{{"id":"m","usage":{{"input_tokens":5,"output_tokens":null}}}}}}"#
                ),
                format!(
                    r#"{{"type":"user","timestamp":"{t}","uuid":"z","message":{{"content":"thanks"}}}}"#
                ),
            ],
        );
        let stats = read_all(&[session(main)]);
        assert_eq!(stats.skipped_lines, 1);
        assert_eq!(stats.prompts.thanks, 1);
        assert_eq!(stats.usage.len(), 1);
        assert_eq!(stats.usage[0].model, "");
    }
}
