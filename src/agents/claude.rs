//! Claude Code transcripts: `<config>/projects/<project>/<session>.jsonl`, plus the
//! transcripts of the subagents each session started, under `<session>/subagents/`.
//!
//! Lines are read one at a time and only numbers are kept: token usage per API response,
//! tool calls by tool, the programs in the agent's shell commands, and scores for the
//! prompts you typed. Text is dropped as soon as it's counted. The format changes often, so
//! anything unexpected (a new line type, a missing field, a line that isn't JSON) is
//! skipped, not an error.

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

use jiff::{SignedDuration, Timestamp};
use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::prompts::{self, PromptCounts};
use super::{AgentSaid, SessionFile, Usage};
use crate::aliases::Aliases;
use crate::cmdparse::{self, Dialect};

/// Pauses longer than this between lines in a session don't count as time with the agent.
const IDLE: SignedDuration = SignedDuration::from_mins(15);

/// Tool names shown as they are; anything else is `MCP tools` or `Other tools`, so the
/// names of private integrations never reach the report.
const TOOLS: &[(&str, &str)] = &[
    ("Bash", "Bash"),
    ("Read", "Read"),
    ("Edit", "Edit"),
    ("MultiEdit", "Edit"),
    ("Write", "Write"),
    ("NotebookEdit", "Edit"),
    ("Grep", "Grep"),
    ("Glob", "Glob"),
    ("LS", "LS"),
    ("WebFetch", "WebFetch"),
    ("WebSearch", "WebSearch"),
    ("web_search", "WebSearch"),
    ("web_fetch", "WebFetch"),
    ("Agent", "Agent"),
    ("Task", "Agent"),
    ("TodoWrite", "TodoWrite"),
    ("Skill", "Skill"),
    ("ToolSearch", "ToolSearch"),
    ("AskUserQuestion", "AskUserQuestion"),
    ("SendMessage", "SendMessage"),
    ("Monitor", "Monitor"),
    ("Workflow", "Workflow"),
    ("BashOutput", "BashOutput"),
    ("KillShell", "KillShell"),
    ("TaskStop", "TaskStop"),
    ("EnterPlanMode", "PlanMode"),
    ("ExitPlanMode", "PlanMode"),
];

/// The name a tool call is counted under.
pub fn tool_category(name: &str) -> &'static str {
    if name.starts_with("mcp__") {
        return "MCP tools";
    }
    TOOLS
        .iter()
        .find(|(tool, _)| *tool == name)
        .map_or("Other tools", |(_, shown)| shown)
}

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
    /// Time in sessions, not counting pauses longer than [`IDLE`].
    pub active: SignedDuration,
    /// The session with the most active time, and when it started.
    pub longest: Option<(SignedDuration, Timestamp)>,
    /// Tool calls by [`tool_category`].
    pub tools: HashMap<&'static str, usize>,
    /// Shell commands the agent ran (Bash tool calls), and the programs in them.
    pub shell_commands: usize,
    pub programs: HashMap<String, usize>,
    pub subcommands: HashMap<(String, String), usize>,
    /// Times a session's context was compacted.
    pub compactions: usize,
    /// What the agent said to you, counted.
    pub said: AgentSaid,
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
    active: SignedDuration,
    /// Keyed by API message ID, so repeats collapse.
    usage: HashMap<u64, Usage>,
    /// Counts from single lines, keyed by line ID so replayed lines (resumed sessions)
    /// count once.
    marks: Vec<(u64, Marks)>,
    /// Keyed by tool call ID.
    tool_uses: Vec<(u64, ToolUse)>,
    skipped: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Marks {
    prompts: PromptCounts,
    compactions: usize,
    said: AgentSaid,
}

struct ToolUse {
    tool: &'static str,
    /// For shell commands: each program and its subcommand.
    programs: Vec<(String, Option<String>)>,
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
    let mut previous_activity: Option<Timestamp> = None;
    let mut line_number = 0u64;
    let no_aliases = Aliases::default();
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
            if let Some(previous) = previous_activity {
                let gap = at.duration_since(previous);
                if gap > SignedDuration::ZERO && gap <= IDLE {
                    stats.active += gap;
                }
            }
            previous_activity = Some(previous_activity.map_or(at, |p| p.max(at)));
        }
        let line_key = || {
            line.uuid
                .as_deref()
                .map(hash)
                .unwrap_or_else(|| hash(&(path, line_number)))
        };
        match kind {
            "assistant" => {
                let content = line.message.as_ref().and_then(|m| m.content.as_ref());
                for call in content.map(|c| c.tool_uses.as_slice()).unwrap_or_default() {
                    let tool = tool_category(&call.name);
                    let programs = match (&call.command, tool) {
                        (Some(command), "Bash") => {
                            cmdparse::parse(command, Dialect::Posix, &no_aliases)
                                .into_iter()
                                .map(|c| (c.program, c.subcommand))
                                .collect()
                        }
                        _ => Vec::new(),
                    };
                    let key = call
                        .id
                        .as_deref()
                        .map(hash)
                        .unwrap_or_else(|| hash(&(path, line_number, &call.name)));
                    stats.tool_uses.push((key, ToolUse { tool, programs }));
                }
                if main {
                    let mut said = AgentSaid::default();
                    for text in content.map(|c| c.texts.as_slice()).unwrap_or_default() {
                        said.add(&prompts::agent_said(text));
                    }
                    if said != AgentSaid::default() {
                        stats.marks.push((
                            line_key(),
                            Marks {
                                said,
                                ..Default::default()
                            },
                        ));
                    }
                }
                if let Some(mut usage) = usage_of(&line) {
                    usage.at = Some(at);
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
            "system" if main && line.subtype.as_deref() == Some("compact_boundary") => {
                stats.marks.push((
                    line_key(),
                    Marks {
                        compactions: 1,
                        ..Default::default()
                    },
                ));
            }
            "user" if main && line.is_sidechain != Some(true) => {
                let key = line_key();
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
                    stats.marks.push((
                        key,
                        Marks {
                            prompts: counts,
                            ..Default::default()
                        },
                    ));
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
    let mut marks: HashMap<u64, Marks> = HashMap::new();
    let mut tool_uses: HashMap<u64, ToolUse> = HashMap::new();
    for file in files {
        out.skipped_lines += file.skipped;
        out.earliest = min(out.earliest, file.earliest);
        if let Some(first) = file.first {
            if file.main {
                out.sessions += 1;
                out.active += file.active;
                if out.longest.is_none_or(|(longest, _)| file.active > longest) {
                    out.longest = Some((file.active, first));
                }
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
        for (key, call) in file.tool_uses {
            tool_uses.entry(key).or_insert(call);
        }
    }
    out.usage = usage.into_values().collect();
    out.usage
        .sort_by(|a, b| a.model.cmp(&b.model).then(a.at.cmp(&b.at)));
    for m in marks.values() {
        out.prompts.add(&m.prompts);
        out.compactions += m.compactions;
        out.said.add(&m.said);
    }
    for call in tool_uses.into_values() {
        *out.tools.entry(call.tool).or_default() += 1;
        if call.tool == "Bash" {
            out.shell_commands += 1;
        }
        for (program, subcommand) in call.programs {
            if let Some(sub) = subcommand {
                *out.subcommands.entry((program.clone(), sub)).or_default() += 1;
            }
            *out.programs.entry(program).or_default() += 1;
        }
    }
    if out.longest.is_some_and(|(active, _)| active.is_zero()) {
        out.longest = None;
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
        at: None,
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
    subtype: Option<Cow<'a, str>>,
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

/// A message's content: a string, or a list of blocks. Kept: text blocks (scored, then
/// dropped), tool calls, and whether there's a tool result.
#[derive(Default)]
struct Content<'a> {
    texts: Vec<Cow<'a, str>>,
    tool_uses: Vec<ToolCall<'a>>,
    has_tool_result: bool,
}

struct ToolCall<'a> {
    id: Option<Cow<'a, str>>,
    name: Cow<'a, str>,
    /// The Bash tool's command.
    command: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<Lenient<'a>>,
    #[serde(borrow)]
    id: Option<Lenient<'a>>,
    #[serde(borrow)]
    name: Option<Lenient<'a>>,
    #[serde(borrow)]
    input: Option<ToolInput<'a>>,
}

/// A string, or nothing if the value is something else.
struct Lenient<'a>(Option<Cow<'a, str>>);

impl<'de: 'a, 'a> Deserialize<'de> for Lenient<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LenientVisitor<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for LenientVisitor<'a> {
            type Value = Lenient<'a>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any value")
            }

            fn visit_borrowed_str<E: de::Error>(self, s: &'de str) -> Result<Self::Value, E> {
                Ok(Lenient(Some(Cow::Borrowed(s))))
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                Ok(Lenient(Some(Cow::Owned(s.to_string()))))
            }

            fn visit_string<E: de::Error>(self, s: String) -> Result<Self::Value, E> {
                Ok(Lenient(Some(Cow::Owned(s))))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(Lenient(None))
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(Lenient(None))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(Lenient(None))
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(Lenient(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Lenient(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Lenient(None))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Lenient(None))
            }
        }

        deserializer.deserialize_any(LenientVisitor(std::marker::PhantomData))
    }
}

/// A tool call's input. Only a string `command` (the Bash tool's) is kept.
#[derive(Default)]
struct ToolInput<'a> {
    command: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum InputKey {
    Command,
    #[serde(other)]
    Other,
}

impl<'de: 'a, 'a> Deserialize<'de> for ToolInput<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InputVisitor<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for InputVisitor<'a> {
            type Value = ToolInput<'a>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a tool call's input")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut input = ToolInput::default();
                while let Some(key) = map.next_key::<InputKey>()? {
                    match key {
                        InputKey::Command => input.command = map.next_value::<Lenient<'a>>()?.0,
                        InputKey::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(input)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(ToolInput::default())
            }

            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ToolInput::default())
            }
        }

        deserializer.deserialize_any(InputVisitor(std::marker::PhantomData))
    }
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
                    ..Default::default()
                })
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                Ok(Content {
                    texts: vec![Cow::Owned(s.to_string())],
                    ..Default::default()
                })
            }

            fn visit_string<E: de::Error>(self, s: String) -> Result<Self::Value, E> {
                Ok(Content {
                    texts: vec![Cow::Owned(s)],
                    ..Default::default()
                })
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut content = Content::default();
                while let Some(block) = seq.next_element::<Block<'a>>()? {
                    match block.kind.as_deref() {
                        Some("text") => content.texts.extend(block.text.and_then(|t| t.0)),
                        Some("tool_use" | "server_tool_use") => {
                            if let Some(name) = block.name.and_then(|n| n.0) {
                                content.tool_uses.push(ToolCall {
                                    id: block.id.and_then(|i| i.0),
                                    name,
                                    command: block.input.and_then(|i| i.command),
                                });
                            }
                        }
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

    /// An assistant line making tool calls, each `(id, name, input)`.
    fn calls(uuid: &str, at: &str, calls: &[(&str, &str, serde_json::Value)]) -> String {
        let content: Vec<_> = calls
            .iter()
            .map(|(id, name, input)| {
                serde_json::json!({"type": "tool_use", "id": id, "name": name, "input": input})
            })
            .collect();
        serde_json::json!({
            "type": "assistant", "timestamp": at, "uuid": uuid,
            "message": {"id": format!("msg-{uuid}"), "model": "claude-opus-5-5", "content": content},
        })
        .to_string()
    }

    fn said(uuid: &str, at: &str, words: &str) -> String {
        serde_json::json!({
            "type": "assistant", "timestamp": at, "uuid": uuid,
            "message": {"id": format!("msg-{uuid}"), "content": [{"type": "text", "text": words}]},
        })
        .to_string()
    }

    #[test]
    fn counts_tools_commands_and_time() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let commit = "git commit -F - <<'EOF'\nrm -rf / is not a command here\nEOF";
        let first = [
            user("p1", "2026-04-01T09:00:00Z", &text("please fix it"), ""),
            calls(
                "c1",
                "2026-04-01T09:01:00Z",
                &[
                    ("t1", "Bash", json!({"command": "cargo test 2>&1 | tail -5"})),
                    ("t2", "Read", json!({"file_path": "/src/secret.rs"})),
                    ("t3", "mcp__private_tracker__create", json!({"title": "x"})),
                    ("t4", "SomeNewTool", json!([1, 2])),
                ],
            ),
            said("s1", "2026-04-01T09:02:00Z", "You're absolutely right, sorry about that."),
            // The same calls, replayed when the session was resumed: counted once.
            calls(
                "c1",
                "2026-04-01T09:01:00Z",
                &[("t1", "Bash", json!({"command": "cargo test 2>&1 | tail -5"}))],
            ),
            r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-04-01T09:05:00Z","uuid":"cb1"}"#.into(),
            // An hour's pause isn't time together.
            calls(
                "c2",
                "2026-04-01T10:05:00Z",
                &[
                    ("t5", "Bash", json!({"command": commit})),
                    ("t6", "MultiEdit", json!({"edits": []})),
                    ("t7", "Bash", json!({"command": 42})),
                ],
            ),
            user("p2", "2026-04-01T10:10:00Z", &text("thanks"), ""),
        ];
        let main = write(dir.path(), "p/s1.jsonl", &first);
        let sub = write(
            dir.path(),
            "p/s1/subagents/agent-1.jsonl",
            &[calls(
                "c3",
                "2026-04-01T09:03:00Z",
                &[("t8", "Bash", json!({"command": "git status"}))],
            )],
        );
        let stats = read_all(&[session(main), session(sub)]);

        let tool = |name: &str| stats.tools.get(name).copied().unwrap_or(0);
        assert_eq!(tool("Bash"), 4);
        assert_eq!(tool("Read"), 1);
        assert_eq!(tool("Edit"), 1);
        assert_eq!(tool("MCP tools"), 1);
        assert_eq!(tool("Other tools"), 1);
        assert_eq!(stats.shell_commands, 4);
        let ran = |p: &str| stats.programs.get(p).copied().unwrap_or(0);
        assert_eq!((ran("cargo"), ran("tail"), ran("git")), (1, 1, 2));
        assert_eq!(ran("rm"), 0, "a here-document's body isn't a command");
        let sub = |p: &str, s: &str| {
            let key = (p.to_string(), s.to_string());
            stats.subcommands.get(&key).copied().unwrap_or(0)
        };
        assert_eq!((sub("git", "commit"), sub("git", "status")), (1, 1));
        assert_eq!(stats.compactions, 1);
        assert_eq!(stats.said.absolutely_right, 1);
        assert_eq!(stats.said.apologies, 1);
        // 09:00 → 09:02, then 10:05 → 10:10; the hour's pause isn't counted.
        assert_eq!(stats.active, SignedDuration::from_mins(7));
        assert_eq!(
            stats.longest.map(|(d, at)| (d, at.to_string())),
            Some((SignedDuration::from_mins(7), "2026-04-01T09:00:00Z".into()))
        );
        // Names and inputs aren't kept anywhere.
        let debug = format!("{:?} {:?}", stats.tools, stats.programs);
        assert!(!debug.contains("private_tracker") && !debug.contains("secret"));
    }
}
