//! Coding-agent logs: where each agent keeps them, and what they add up to.
//!
//! Claude Code's and Codex's transcripts and opencode's database are read for token usage,
//! cost at list prices, tool calls, the programs in the agent's shell commands, and counts
//! from the prompts you typed (see `claude`, `codex`, and `opencode`). Codex's index fills
//! in sessions whose transcripts are gone. Nothing read from a log reaches the report
//! except numbers, dates, and the names of known models, tools, and programs.

pub mod claude;
pub mod codex;
pub mod opencode;
pub mod pricing;
pub mod prompts;
pub mod uprising;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::sources::{Locations, display_path};
use crate::stats::{Ranked, rank};
use pricing::Pricing;
use prompts::PromptCounts;

/// A coding agent whose logs bangbang can find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Agent {
    ClaudeCode,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::OpenCode => "opencode",
        }
    }

    /// A stable identifier for config files: `claude-code`, `codex`, `opencode`.
    pub fn key(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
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
    /// A database of sessions: Codex's index, `state_<n>.sqlite`, read for sessions whose
    /// transcripts are gone, or opencode's `opencode.db`, which holds the sessions.
    pub index: Option<PathBuf>,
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
            index: None,
        });
    }

    // Codex: `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl`, and archived ones in
    // `<home>/archived_sessions/`, either maybe compressed to `.jsonl.zst`; indexed in
    // `<home>/state_<n>.sqlite`. The index outlives deleted transcripts, so its sessions are
    // listed too.
    if let Some(home) = dir("CODEX_HOME", ".codex") {
        let root = home.join("sessions");
        let mut sessions = Vec::new();
        collect_rollouts(&root, 4, &mut sessions);
        collect_rollouts(&home.join("archived_sessions"), 0, &mut sessions);
        // A session being resumed is decompressed; until the old copy is removed, the plain
        // one is current.
        let plain: HashSet<PathBuf> = sessions
            .iter()
            .filter(|s| codex::plain_path(&s.path) == s.path)
            .map(|s| s.path.clone())
            .collect();
        sessions.retain(|s| {
            let path = codex::plain_path(&s.path);
            path == s.path || !plain.contains(&path)
        });
        let index = codex::find_index(&home);
        let indexed = index
            .as_deref()
            .and_then(codex::threads)
            .unwrap_or_default();
        for thread in indexed {
            let rollout = codex::plain_path(&thread.rollout);
            if !sessions
                .iter()
                .any(|s| codex::plain_path(&s.path) == rollout)
            {
                sessions.push(SessionFile {
                    path: thread.rollout,
                    modified: Some(thread.updated),
                });
            }
        }
        logs.push(AgentLog {
            agent: Agent::Codex,
            root,
            sessions,
            index,
        });
    }

    // opencode: one database under `$XDG_DATA_HOME/opencode`, `~/.local/share` by default on
    // every system.
    let data = var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")));
    if let Some(root) = data.map(|d| d.join("opencode")) {
        let db = opencode::database(&root);
        if db.is_file() {
            logs.push(AgentLog {
                agent: Agent::OpenCode,
                root,
                sessions: opencode::sessions(&db).unwrap_or_default(),
                index: Some(db),
            });
        }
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
    files(dir, |path| path.extension().is_some_and(|x| x == "jsonl"))
}

/// The files directly inside `dir` that `keep` picks.
fn files(dir: &Path, keep: impl Fn(&Path) -> bool) -> Vec<SessionFile> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| keep(&e.path()))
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

/// Codex transcripts in `dir` and its subfolders, down to `depth` levels.
fn collect_rollouts(dir: &Path, depth: usize, out: &mut Vec<SessionFile>) {
    out.extend(files(dir, codex::is_rollout));
    if depth > 0 {
        for sub in subdirs(dir) {
            collect_rollouts(&sub, depth - 1, out);
        }
    }
}

/// Pauses longer than this between lines in a session don't count as time with the agent.
pub(crate) const IDLE: SignedDuration = SignedDuration::from_mins(15);

/// Tool names shown as they are, each under Claude Code's name for that kind of tool;
/// anything else is `MCP tools` or `Other tools`, so the names of private integrations
/// never reach the report.
///
/// Seen in real logs: Claude Code's, Codex's `exec`, and opencode's `shell` and `glob`.
/// The other Codex and opencode names are their built-in tools as documented.
const TOOLS: &[(&str, &str)] = &[
    // Claude Code.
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
    // Codex; `shell` is opencode's too.
    ("exec", "Bash"),
    ("exec_command", "Bash"),
    ("shell", "Bash"),
    ("local_shell", "Bash"),
    ("apply_patch", "Edit"),
    ("update_plan", "TodoWrite"),
    ("view_image", "Read"),
    // opencode.
    ("bash", "Bash"),
    ("read", "Read"),
    ("edit", "Edit"),
    ("multiedit", "Edit"),
    ("patch", "Edit"),
    ("write", "Write"),
    ("grep", "Grep"),
    ("glob", "Glob"),
    ("list", "LS"),
    ("webfetch", "WebFetch"),
    ("task", "Agent"),
    ("todowrite", "TodoWrite"),
    ("todoread", "TodoWrite"),
];

/// The tool category that runs shell commands.
pub(crate) const SHELL_TOOL: &str = "Bash";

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

/// What one agent's transcripts add up to over a span of time.
#[derive(Debug, Default)]
pub struct Transcripts {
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
    /// Shell commands the agent ran, and the programs in them.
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

impl Transcripts {
    /// Counts a tool call, and for shell commands, the programs in it.
    pub(crate) fn add_tool_call(&mut self, tool: &'static str) {
        *self.tools.entry(tool).or_default() += 1;
        if tool == SHELL_TOOL {
            self.shell_commands += 1;
        }
    }

    /// Counts the programs, and their subcommands, in a command the agent ran.
    pub(crate) fn add_programs(&mut self, programs: Programs) {
        for (program, subcommand) in programs {
            if let Some(sub) = subcommand {
                *self.subcommands.entry((program.clone(), sub)).or_default() += 1;
            }
            *self.programs.entry(program).or_default() += 1;
        }
    }

    /// Counts a session whose activity in the span started at `first`.
    pub(crate) fn add_session(
        &mut self,
        first: Timestamp,
        last: Timestamp,
        active: SignedDuration,
    ) {
        self.sessions += 1;
        self.active += active;
        if self.longest.is_none_or(|(longest, _)| active > longest) {
            self.longest = Some((active, first));
        }
        self.first = Some(self.first.map_or(first, |f| f.min(first)));
        self.last = Some(self.last.map_or(last, |l| l.max(last)));
    }
}

/// The programs in a shell command, each with its subcommand if it has one.
pub(crate) type Programs = Vec<(String, Option<String>)>;

/// The programs and subcommands in a shell command an agent ran.
pub(crate) fn programs_in(command: &str) -> Programs {
    crate::cmdparse::parse(
        command,
        crate::cmdparse::Dialect::Posix,
        &crate::aliases::Aliases::default(),
    )
    .into_iter()
    .map(|c| (c.program, c.subcommand))
    .collect()
}

/// Active time from a session's activity times, in order: gaps up to [`IDLE`] count.
pub(crate) fn active_time(times: &[Timestamp]) -> SignedDuration {
    times
        .windows(2)
        .map(|w| w[1].duration_since(w[0]))
        .filter(|gap| *gap > SignedDuration::ZERO && *gap <= IDLE)
        .fold(SignedDuration::ZERO, |total, gap| total + gap)
}

/// One API response's token usage, as an agent logged it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// When the response came back.
    pub at: Option<Timestamp>,
    /// The model ID as logged. Used to look up prices; never reported.
    pub model: String,
    /// Ran in fast mode.
    pub fast: bool,
    /// Ran with US-only inference.
    pub us_only: bool,
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub web_searches: u64,
}

impl Usage {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    /// Combines two copies of the same response: logs write a response's usage more than
    /// once, sometimes before the output count is final.
    pub fn merge(&mut self, other: &Usage) {
        self.input = self.input.max(other.input);
        self.output = self.output.max(other.output);
        self.cache_write_5m = self.cache_write_5m.max(other.cache_write_5m);
        self.cache_write_1h = self.cache_write_1h.max(other.cache_write_1h);
        self.cache_read = self.cache_read.max(other.cache_read);
        self.web_searches = self.web_searches.max(other.web_searches);
        self.fast |= other.fast;
        self.us_only |= other.us_only;
        self.at = self.at.into_iter().chain(other.at).min();
    }
}

/// Things the agent said to you, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AgentSaid {
    /// "You're absolutely right."
    pub absolutely_right: usize,
    /// "Sorry", "I apologize", "my mistake".
    pub apologies: usize,
}

impl AgentSaid {
    pub fn add(&mut self, other: &AgentSaid) {
        self.absolutely_right += other.absolutely_right;
        self.apologies += other.apologies;
    }
}

/// Tokens by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    /// Tokens whose kind the log doesn't record: Codex's index keeps one total a session.
    pub not_itemized: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input
            + self.output
            + self.cache_write_5m
            + self.cache_write_1h
            + self.cache_read
            + self.not_itemized
    }

    fn add(&mut self, u: &Usage) {
        self.input += u.input;
        self.output += u.output;
        self.cache_write_5m += u.cache_write_5m;
        self.cache_write_1h += u.cache_write_1h;
        self.cache_read += u.cache_read;
    }
}

/// What the recap says about your coding agents.
#[derive(Debug, Clone, Serialize)]
pub struct AgentReport {
    pub sources: Vec<AgentSource>,
    /// Sessions with activity in the year, all agents.
    pub sessions: usize,
    /// Subagents those sessions started.
    pub subagents: usize,
    /// The first and last agent activity in the year.
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// The span covered by transcripts that were read in full: tool calls, shell commands,
    /// and the heatmap come from these. The crossover cards compare you over this span.
    #[serde(skip)]
    pub transcript_span: Option<(Timestamp, Timestamp)>,
    /// The agents whose transcripts were read in full.
    #[serde(skip)]
    pub transcripts_from: Vec<Agent>,
    /// Hours in sessions, not counting pauses of more than 15 minutes.
    pub active_hours: f64,
    pub longest_session: Option<LongestSession>,
    /// API responses by weekday (Monday first) and hour of the day, local time.
    pub heatmap: [[usize; 24]; 7],
    pub tokens: Tokens,
    /// Tokens and cost by model, costliest first.
    pub models: Vec<ModelUsage>,
    pub cost: Cost,
    /// Counts from the prompts you typed.
    pub prompts: PromptCounts,
    /// Your place in line when the machines take over, from the prompt counts.
    pub uprising: Option<uprising::Uprising>,
    /// What the agent said back, counted.
    pub said: AgentSaid,
    pub tool_calls: usize,
    /// Tool calls by tool, most used first. Integrations' tools are grouped.
    pub tools: Vec<Ranked>,
    /// Times a session's context was compacted.
    pub compactions: usize,
    /// Shell commands the agent ran, and the programs and subcommands in them.
    pub shell_commands: usize,
    pub top_programs: Vec<Ranked>,
    pub top_subcommands: Vec<Ranked>,
    /// Every program the agent ran, for comparing with your shell history.
    #[serde(skip)]
    pub programs: HashMap<String, usize>,
    #[serde(skip)]
    pub subcommands: HashMap<(String, String), usize>,
    /// Agents that delete their logs too soon to reach back to the start of the year, so
    /// their part of the recap is partial.
    pub retention: Vec<Retention>,
    /// Sessions and prompts from the agents with priced responses, for averages: tokens
    /// from an index, or from models without a listed price, cost nothing here.
    #[serde(skip)]
    pub priced_sessions: usize,
    #[serde(skip)]
    pub priced_prompts: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct LongestSession {
    pub hours: f64,
    pub start: Timestamp,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSource {
    pub agent: Agent,
    pub path: String,
    /// Sessions active during the year.
    pub sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUsage {
    /// The model's name from the price list, or `Other models` for models it lacks.
    pub name: String,
    /// API responses.
    pub responses: usize,
    pub tokens: Tokens,
    /// At list prices; `None` for models without a listed price.
    pub usd: Option<f64>,
}

/// What it would all have cost at public API list prices.
#[derive(Debug, Clone, Serialize)]
pub struct Cost {
    /// Dollars, for the models with listed prices.
    pub usd: f64,
    /// When the prices were copied.
    pub as_of: String,
    /// Responses from models with no listed price: tokens counted, dollars not.
    pub unpriced_responses: usize,
    /// Fast-mode responses from models with no listed fast price, priced at standard.
    pub standard_speed_responses: usize,
}

/// An agent that keeps its logs for less than the year being recapped.
#[derive(Debug, Clone, Serialize)]
pub struct Retention {
    pub agent: Agent,
    /// How many days the agent keeps logs.
    pub keep_days: u32,
    /// Whether that's from the agent's settings (otherwise it's the default).
    pub configured: bool,
    /// The settings file that sets it.
    pub settings: String,
    /// The setting, as written in that file, that keeps a whole year.
    pub keep_a_year: &'static str,
    /// The earliest activity in the logs that are left.
    pub earliest: Option<Timestamp>,
}

/// Claude Code's default for `cleanupPeriodDays`.
const CLAUDE_CODE_KEEP_DAYS: u32 = 30;

pub struct Options<'a> {
    pub year: i16,
    pub tz: TimeZone,
    pub home: Option<&'a Path>,
    pub pricing: &'a Pricing,
    /// The current time, for working out what's been deleted.
    pub now: Timestamp,
    /// How many entries each top list keeps.
    pub top: usize,
}

/// Builds the agent side of the recap from the logs chosen for it.
pub fn build(logs: &[&AgentLog], opts: &Options) -> AgentReport {
    let span = year_span(opts.year, &opts.tz);
    let mut report = AgentReport {
        sources: Vec::new(),
        sessions: 0,
        subagents: 0,
        first: None,
        last: None,
        transcript_span: None,
        transcripts_from: Vec::new(),
        active_hours: 0.0,
        longest_session: None,
        heatmap: [[0; 24]; 7],
        tokens: Tokens::default(),
        models: Vec::new(),
        cost: Cost {
            usd: 0.0,
            as_of: opts.pricing.as_of.clone(),
            unpriced_responses: 0,
            standard_speed_responses: 0,
        },
        prompts: PromptCounts::default(),
        uprising: None,
        said: AgentSaid::default(),
        tool_calls: 0,
        tools: Vec::new(),
        compactions: 0,
        shell_commands: 0,
        top_programs: Vec::new(),
        top_subcommands: Vec::new(),
        programs: HashMap::new(),
        subcommands: HashMap::new(),
        retention: Vec::new(),
        priced_sessions: 0,
        priced_prompts: 0,
    };
    let mut usage: Vec<(Agent, Usage)> = Vec::new();
    let mut codex_tokens: Vec<(String, u64)> = Vec::new();
    let mut tools: HashMap<&'static str, usize> = HashMap::new();
    // Sessions and prompts from each agent's transcripts, for averages over priced work.
    let mut read_from: Vec<(Agent, usize, usize)> = Vec::new();
    for log in logs {
        let sessions = match span {
            None => 0,
            Some((start, end)) => match log.agent {
                Agent::ClaudeCode => {
                    let stats = claude::read(&log.sessions, start, end);
                    report
                        .retention
                        .extend(claude_retention(log, start, stats.earliest, opts));
                    add_transcripts(
                        &mut report,
                        &mut tools,
                        &mut usage,
                        &mut read_from,
                        log.agent,
                        stats,
                    )
                }
                Agent::Codex => {
                    let (stats, read) = codex::read_rollouts(&log.sessions, start, end);
                    let mut sessions = add_transcripts(
                        &mut report,
                        &mut tools,
                        &mut usage,
                        &mut read_from,
                        log.agent,
                        stats,
                    );
                    // Sessions whose transcripts are gone: the index has each one's model and
                    // tokens.
                    if let Some(threads) = log.index.as_deref().and_then(codex::threads) {
                        let gone: Vec<_> = threads
                            .into_iter()
                            .filter(|t| !read.contains(&codex::plain_path(&t.rollout)))
                            .collect();
                        let stats = codex::read(&gone, start, end);
                        report.first = report.first.into_iter().chain(stats.first).min();
                        report.last = report.last.into_iter().chain(stats.last).max();
                        codex_tokens.extend(stats.models);
                        sessions += stats.sessions;
                    }
                    sessions
                }
                Agent::OpenCode => {
                    match log
                        .index
                        .as_deref()
                        .and_then(|db| opencode::read(db, start, end))
                    {
                        Some(stats) => add_transcripts(
                            &mut report,
                            &mut tools,
                            &mut usage,
                            &mut read_from,
                            log.agent,
                            stats,
                        ),
                        None => 0,
                    }
                }
            },
        };
        report.sessions += sessions;
        report.sources.push(AgentSource {
            agent: log.agent,
            path: display_path(&log.root, opts.home),
            sessions,
        });
    }

    report.uprising = uprising::judge(&report.prompts);
    report.tool_calls = tools.values().sum();
    report.tools = rank(
        tools
            .into_iter()
            .map(|(tool, n)| (tool.to_string(), n, report.tool_calls))
            .collect(),
        opts.top,
    );
    let programs_run = report.programs.values().sum();
    report.top_programs = rank(
        report
            .programs
            .iter()
            .map(|(p, &n)| (p.clone(), n, programs_run))
            .collect(),
        opts.top,
    );
    report.top_subcommands = rank(
        report
            .subcommands
            .iter()
            .map(|((p, s), &n)| (format!("{p} {s}"), n, report.programs[p]))
            .collect(),
        opts.top,
    );

    let mut models: Vec<ModelUsage> = Vec::new();
    let mut priced_agents: Vec<Agent> = Vec::new();
    for (agent, u) in &usage {
        report.tokens.add(u);
        if let Some(at) = u.at {
            let local = at.to_zoned_datetime(opts.tz.clone());
            let day = local.weekday().to_monday_zero_offset() as usize;
            report.heatmap[day][local.hour() as usize] += 1;
        }
        let price = opts.pricing.find(&u.model);
        let name = match price {
            Some(p) => p.name.clone(),
            None => codex::model_name(&u.model).unwrap_or_else(|| "Other models".into()),
        };
        let i = match models.iter().position(|m| m.name == name) {
            Some(i) => i,
            None => {
                models.push(ModelUsage {
                    name,
                    responses: 0,
                    tokens: Tokens::default(),
                    usd: price.map(|_| 0.0),
                });
                models.len() - 1
            }
        };
        let model = &mut models[i];
        model.responses += 1;
        model.tokens.add(u);
        match price {
            Some(price) => {
                if !priced_agents.contains(agent) {
                    priced_agents.push(*agent);
                }
                let priced = opts.pricing.cost(price, u);
                *model.usd.get_or_insert(0.0) += priced.usd;
                report.cost.usd += priced.usd;
                report.cost.standard_speed_responses += usize::from(priced.standard_speed);
            }
            None => report.cost.unpriced_responses += 1,
        }
    }
    // Codex keeps one total a session, and price depends on the kind of token, so these are
    // counted and not priced.
    for (id, tokens) in codex_tokens {
        report.tokens.not_itemized += tokens;
        let name = codex::model_name(&id).unwrap_or_else(|| "Other models".into());
        let i = match models.iter().position(|m| m.name == name) {
            Some(i) => i,
            None => {
                models.push(ModelUsage {
                    name,
                    responses: 0,
                    tokens: Tokens::default(),
                    usd: None,
                });
                models.len() - 1
            }
        };
        models[i].tokens.not_itemized += tokens;
    }
    for model in &mut models {
        model.usd = model.usd.map(cents);
    }
    models.sort_by(|a, b| {
        b.usd
            .unwrap_or(-1.0)
            .total_cmp(&a.usd.unwrap_or(-1.0))
            .then(b.tokens.total().cmp(&a.tokens.total()))
    });
    report.models = models;
    report.cost.usd = cents(report.cost.usd);
    for (agent, sessions, prompts) in read_from {
        if priced_agents.contains(&agent) {
            report.priced_sessions += sessions;
            report.priced_prompts += prompts;
        }
    }
    report
}

/// Adds one agent's transcripts to the report. Returns its sessions.
fn add_transcripts(
    report: &mut AgentReport,
    tools: &mut HashMap<&'static str, usize>,
    usage: &mut Vec<(Agent, Usage)>,
    read_from: &mut Vec<(Agent, usize, usize)>,
    agent: Agent,
    stats: Transcripts,
) -> usize {
    let hours = |d: SignedDuration| d.as_secs_f64() / 3600.0;
    report.subagents += stats.subagents;
    report.first = report.first.into_iter().chain(stats.first).min();
    report.last = report.last.into_iter().chain(stats.last).max();
    if let (Some(first), Some(last)) = (stats.first, stats.last) {
        report.transcript_span = Some(match report.transcript_span {
            Some((f, l)) => (f.min(first), l.max(last)),
            None => (first, last),
        });
        report.transcripts_from.push(agent);
    }
    report.prompts.add(&stats.prompts);
    report.said.add(&stats.said);
    report.active_hours += hours(stats.active);
    if let Some((active, start)) = stats.longest
        && report
            .longest_session
            .as_ref()
            .is_none_or(|l| hours(active) > l.hours)
    {
        report.longest_session = Some(LongestSession {
            hours: hours(active),
            start,
        });
    }
    report.compactions += stats.compactions;
    report.shell_commands += stats.shell_commands;
    for (tool, n) in stats.tools {
        *tools.entry(tool).or_default() += n;
    }
    for (program, n) in stats.programs {
        *report.programs.entry(program).or_default() += n;
    }
    for (key, n) in stats.subcommands {
        *report.subcommands.entry(key).or_default() += n;
    }
    usage.extend(stats.usage.into_iter().map(|u| (agent, u)));
    read_from.push((agent, stats.sessions, stats.prompts.prompts));
    stats.sessions
}

fn cents(usd: f64) -> f64 {
    (usd * 100.0).round() / 100.0
}

/// The start of `year` and of the year after, in `tz`.
fn year_span(year: i16, tz: &TimeZone) -> Option<(Timestamp, Timestamp)> {
    let start = |y: i16| {
        Date::new(y, 1, 1)
            .ok()?
            .to_zoned_datetime(tz.clone())
            .ok()
            .map(|z| z.timestamp())
    };
    Some((start(year)?, start(year.checked_add(1)?)?))
}

/// Claude Code deletes transcripts after `cleanupPeriodDays` (30 by default). Returns the
/// setting when it's too short to cover the year so far and the year's start is gone.
fn claude_retention(
    log: &AgentLog,
    year_start: Timestamp,
    earliest: Option<Timestamp>,
    opts: &Options,
) -> Option<Retention> {
    let settings = log.root.parent()?.join("settings.json");
    let configured = fs::read_to_string(&settings)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| v.get("cleanupPeriodDays")?.as_u64())
        .map(|days| days.min(u64::from(u32::MAX)) as u32);
    let keep_days = configured.unwrap_or(CLAUDE_CODE_KEEP_DAYS);
    let kept_since = opts
        .now
        .checked_sub(jiff::SignedDuration::from_hours(24 * i64::from(keep_days)))
        .ok()?;
    let missing = year_start < kept_since
        && year_start <= opts.now
        && earliest.is_none_or(|e| e > year_start);
    missing.then(|| Retention {
        agent: Agent::ClaudeCode,
        keep_days,
        configured: configured.is_some(),
        settings: display_path(&settings, opts.home),
        keep_a_year: "\"cleanupPeriodDays\": 400",
        earliest,
    })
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

    fn options<'a>(pricing: &'a Pricing, now: &str) -> Options<'a> {
        Options {
            year: 2026,
            tz: TimeZone::UTC,
            home: Some(Path::new("/h")),
            pricing,
            now: now.parse().unwrap(),
            top: 10,
        }
    }

    #[test]
    fn reads_codex_transcripts_and_the_index_for_the_rest() {
        let home = tempfile::tempdir().unwrap();
        let codex_home = home.path().join(".codex");
        let rollout = codex_home.join("sessions/2026/06/01/rollout-a.jsonl");
        fs::create_dir_all(rollout.parent().unwrap()).unwrap();
        fs::copy(codex::tests::FIXTURE, &rollout).unwrap();
        // The index lists that transcript too, along with sessions whose transcripts are gone.
        let index = codex::sample_index(&codex_home);
        rusqlite::Connection::open(&index)
            .unwrap()
            .execute(
                "UPDATE threads SET rollout_path = ?1 WHERE id = 'a'",
                [rollout.to_str().unwrap()],
            )
            .unwrap();
        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        let logs = discover(&locations, |_| None);
        assert_eq!(logs[0].agent, Agent::Codex);
        assert_eq!(logs[0].sessions.len(), 3, "one transcript, two gone");

        let pricing = Pricing::embedded();
        let report = build(&[&logs[0]], &options(&pricing, "2026-12-10T00:00:00Z"));
        // The transcript, plus the one gone session from the year; the index's total for the
        // transcript isn't counted again.
        assert_eq!(report.sessions, 2);
        assert_eq!(report.tokens.not_itemized, 1_000);
        assert_eq!(report.tokens.total(), 1_000 + 3_600);
        assert_eq!(report.transcripts_from, [Agent::Codex]);
        assert_eq!(report.prompts.prompts, 3);
        assert_eq!(report.shell_commands, 2);
        let models: Vec<_> = report
            .models
            .iter()
            .map(|m| (m.name.as_str(), m.responses, m.usd))
            .collect();
        assert_eq!(models, [("GPT-6-Luna", 3, None), ("GPT-5.4", 0, None)]);
        assert_eq!(report.cost.unpriced_responses, 3);
        // Nothing was priced, so there's nothing to average.
        assert_eq!((report.priced_sessions, report.priced_prompts), (0, 0));
        let json = serde_json::to_string(&report).unwrap();
        for private in ["ecret", "recent commits", "Listing", "/home/me", "main.rs"] {
            assert!(!json.contains(private), "{private}");
        }
    }

    #[test]
    fn finds_archived_and_compressed_codex_transcripts() {
        let home = tempfile::tempdir().unwrap();
        let codex_home = home.path().join(".codex");
        let day = codex_home.join("sessions/2026/06/01");
        let archived = codex_home.join("archived_sessions");
        for dir in [&day, &archived] {
            fs::create_dir_all(dir).unwrap();
        }
        let (plain, compressed) = (codex::tests::FIXTURE, codex::tests::COMPRESSED_FIXTURE);
        // Compressed, while the index still names the plain file.
        fs::copy(compressed, day.join("rollout-x.jsonl.zst")).unwrap();
        let index = codex::sample_index(&codex_home);
        rusqlite::Connection::open(&index)
            .unwrap()
            .execute(
                "UPDATE threads SET rollout_path = ?1 WHERE id = 'a'",
                [day.join("rollout-x.jsonl").to_str().unwrap()],
            )
            .unwrap();
        // Being resumed: both copies, and the plain one is current.
        fs::copy(plain, day.join("rollout-y.jsonl")).unwrap();
        fs::copy(compressed, day.join("rollout-y.jsonl.zst")).unwrap();
        // Archived, then compressed.
        fs::copy(compressed, archived.join("rollout-z.jsonl.zst")).unwrap();
        // Not transcripts.
        fs::write(archived.join("notes.txt"), "").unwrap();
        fs::write(day.join("rollout-w.jsonl.zst.tmp"), "").unwrap();

        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        let logs = discover(&locations, |_| None);
        let mut found: Vec<_> = logs[0]
            .sessions
            .iter()
            .filter(|s| s.path.exists())
            .map(|s| s.path.strip_prefix(&codex_home).unwrap().to_path_buf())
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                Path::new("archived_sessions/rollout-z.jsonl.zst"),
                Path::new("sessions/2026/06/01/rollout-x.jsonl.zst"),
                Path::new("sessions/2026/06/01/rollout-y.jsonl"),
            ]
        );
        assert_eq!(logs[0].sessions.len(), 5, "three transcripts, two gone");

        let pricing = Pricing::embedded();
        let report = build(&[&logs[0]], &options(&pricing, "2026-12-10T00:00:00Z"));
        // Three copies of one session (its tokens counted once), plus the gone one from the
        // year. The index's total for the compressed transcript isn't counted again.
        assert_eq!(report.sessions, 4);
        assert_eq!(report.tokens.not_itemized, 1_000);
        assert_eq!(report.tokens.total(), 1_000 + 3_600);
        assert_eq!(report.prompts.prompts, 3);
    }

    #[test]
    fn finds_and_reads_opencode() {
        let home = tempfile::tempdir().unwrap();
        opencode::sample_db(&home.path().join(".local/share/opencode"));
        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        let logs = discover(&locations, |_| None);
        assert_eq!(logs.len(), 1);
        assert_eq!(
            (logs[0].agent, logs[0].sessions.len()),
            (Agent::OpenCode, 1)
        );

        // `XDG_DATA_HOME` moves it.
        let elsewhere = tempfile::tempdir().unwrap();
        opencode::sample_db(&elsewhere.path().join("opencode"));
        let moved = elsewhere.path().as_os_str().to_owned();
        let moved_logs = discover(&locations, |key| {
            (key == "XDG_DATA_HOME").then(|| moved.clone())
        });
        assert_eq!(moved_logs[0].root, elsewhere.path().join("opencode"));

        let pricing = Pricing::embedded();
        let report = build(&[&logs[0]], &options(&pricing, "2026-12-10T00:00:00Z"));
        assert_eq!((report.sessions, report.subagents), (1, 1));
        assert_eq!(report.transcripts_from, [Agent::OpenCode]);
        let models: Vec<_> = report
            .models
            .iter()
            .map(|m| (m.name.as_str(), m.responses, m.usd.is_some()))
            .collect();
        assert_eq!(
            models,
            [("Claude Sonnet 4.5", 1, true), ("Other models", 2, false)]
        );
        // One response was priced, so the session and its prompts count toward averages.
        assert_eq!((report.priced_sessions, report.priced_prompts), (1, 2));
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains(r#""agent":"opencode""#));
        for private in ["ecret", "failing build", "big-pickle", "acme"] {
            assert!(!json.contains(private), "{private}");
        }
    }

    #[test]
    fn reads_codex_sessions_from_its_index() {
        let (home, claude) = claude_home(
            &[line(
                "a",
                "2026-11-20T10:00:00Z",
                "claude-opus-5-5",
                1_000_000,
                0,
            )],
            None,
        );
        // Codex's transcripts are gone, but its index remembers the sessions.
        let codex_home = home.path().join(".codex");
        fs::create_dir_all(codex_home.join("sessions")).unwrap();
        codex::sample_index(&codex_home);
        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        let logs = discover(&locations, |_| None);
        let codex = logs.iter().find(|l| l.agent == Agent::Codex).unwrap();
        assert_eq!(codex.sessions.len(), 3, "sessions that used tokens");
        assert!(codex.index.is_some());

        let pricing = Pricing::embedded();
        let report = build(
            &[&claude, codex],
            &options(&pricing, "2026-12-10T00:00:00Z"),
        );
        assert_eq!(report.sessions, 3);
        assert_eq!(report.tokens.not_itemized, 349_742);
        assert_eq!(report.tokens.total(), 1_349_742);
        let gpt = report.models.iter().find(|m| m.name == "GPT-5.4").unwrap();
        assert_eq!((gpt.tokens.total(), gpt.usd), (349_742, None));
        // Codex widens the year's activity, but not the span its commands are known for.
        assert_eq!(report.first.unwrap().to_string(), "2026-03-27T14:24:02Z");
        let (from, _) = report.transcript_span.unwrap();
        assert_eq!(from.to_string(), "2026-11-20T10:00:00Z");
        assert_eq!(report.transcripts_from, [Agent::ClaudeCode]);
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("ecret") && !json.contains("rollout"));
    }

    fn line(id: &str, at: &str, model: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{at}","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#
        )
    }

    fn claude_home(lines: &[String], settings: Option<&str>) -> (tempfile::TempDir, AgentLog) {
        let home = tempfile::tempdir().unwrap();
        let session = home.path().join(".claude/projects/p/s.jsonl");
        fs::create_dir_all(session.parent().unwrap()).unwrap();
        fs::write(&session, lines.join("\n")).unwrap();
        if let Some(settings) = settings {
            fs::write(home.path().join(".claude/settings.json"), settings).unwrap();
        }
        let locations = Locations {
            home: Some(home.path().to_path_buf()),
            ..Default::default()
        };
        let log = discover(&locations, |_| None).remove(0);
        (home, log)
    }

    #[test]
    fn prices_tokens_by_model() {
        let (_home, log) = claude_home(
            &[
                line("a", "2026-11-20T10:00:00Z", "claude-opus-5-5", 1_000_000, 0),
                line("b", "2026-11-20T11:00:00Z", "claude-opus-5-5", 0, 1_000_000),
                line(
                    "c",
                    "2026-11-21T10:00:00Z",
                    "claude-haiku-4-5-20251001",
                    1_000_000,
                    0,
                ),
                line(
                    "d",
                    "2026-11-22T10:00:00Z",
                    "some-proxy-model",
                    5_000_000,
                    5,
                ),
            ],
            None,
        );
        let pricing = Pricing::embedded();
        let report = build(&[&log], &options(&pricing, "2026-11-25T00:00:00Z"));
        assert_eq!(report.sessions, 1);
        assert_eq!(report.tokens.input, 7_000_000);
        assert_eq!(report.cost.usd, 25.0); // 4 + 20 + 1
        assert_eq!(report.cost.unpriced_responses, 1);
        let models: Vec<_> = report
            .models
            .iter()
            .map(|m| (m.name.as_str(), m.responses, m.usd))
            .collect();
        assert_eq!(
            models,
            [
                ("Claude Opus 5.5", 2, Some(24.0)),
                ("Claude Haiku 4.5", 1, Some(1.0)),
                ("Other models", 1, None),
            ]
        );
        assert_eq!(report.first, Some("2026-11-20T10:00:00Z".parse().unwrap()));
    }

    #[test]
    fn warns_when_transcripts_are_deleted_too_soon() {
        let lines = [line("a", "2026-11-20T10:00:00Z", "claude-opus-5-5", 1, 1)];
        let pricing = Pricing::embedded();
        let opts = options(&pricing, "2026-12-10T00:00:00Z");

        let (_home, log) = claude_home(&lines, None);
        let retention = build(&[&log], &opts).retention.remove(0);
        assert_eq!((retention.keep_days, retention.configured), (30, false));
        assert_eq!(retention.keep_a_year, r#""cleanupPeriodDays": 400"#);
        assert!(
            retention
                .settings
                .replace('\\', "/")
                .ends_with("/.claude/settings.json")
        );
        assert_eq!(
            retention.earliest,
            Some("2026-11-20T10:00:00Z".parse().unwrap())
        );

        let (_home, log) = claude_home(&lines, Some(r#"{"cleanupPeriodDays": 90}"#));
        let retention = build(&[&log], &opts).retention.remove(0);
        assert_eq!((retention.keep_days, retention.configured), (90, true));

        // Kept long enough: no warning, whatever's left.
        let (_home, log) = claude_home(&lines, Some(r#"{"cleanupPeriodDays": 400}"#));
        assert!(build(&[&log], &opts).retention.is_empty());

        // Logs from before the year are still there, so nothing in it was deleted.
        let (_home, log) = claude_home(
            &[
                line("z", "2025-12-30T10:00:00Z", "claude-opus-5-5", 1, 1),
                lines[0].clone(),
            ],
            None,
        );
        assert!(build(&[&log], &opts).retention.is_empty());
    }
}
