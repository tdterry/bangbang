//! Coding-agent logs: where each agent keeps them, and what they add up to.
//!
//! Claude Code's transcripts are read for token usage, cost at list prices, and counts
//! from the prompts you typed (see `claude`). Codex logs are found and counted, not yet
//! read. Nothing read from a log reaches the report except numbers, dates, and the names
//! of known models.

pub mod claude;
pub mod codex;
pub mod pricing;
pub mod prompts;
pub mod uprising;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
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
    /// A database indexing the sessions, read instead of them where there is one: Codex's
    /// `state_<n>.sqlite`.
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

    // Codex: `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl`, indexed in `<home>/state_<n>.sqlite`.
    // The index outlives deleted transcripts, so its sessions are listed too.
    if let Some(home) = dir("CODEX_HOME", ".codex") {
        let root = home.join("sessions");
        let mut sessions = Vec::new();
        collect_jsonl(&root, 4, &mut sessions);
        let index = codex::find_index(&home);
        let indexed = index
            .as_deref()
            .and_then(codex::threads)
            .unwrap_or_default();
        for thread in indexed {
            if !sessions.iter().any(|s| s.path == thread.rollout) {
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
    /// Set when an agent deletes its logs sooner than a year, so the recap is partial.
    pub retention: Option<Retention>,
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
        retention: None,
    };
    let mut usage = Vec::new();
    let mut codex_tokens: Vec<(String, u64)> = Vec::new();
    let mut tools: HashMap<&'static str, usize> = HashMap::new();
    let hours = |d: jiff::SignedDuration| d.as_secs_f64() / 3600.0;
    for log in logs {
        let sessions = match (log.agent, span) {
            (Agent::ClaudeCode, Some((start, end))) => {
                let stats = claude::read(&log.sessions, start, end);
                report.subagents += stats.subagents;
                report.first = report.first.into_iter().chain(stats.first).min();
                report.last = report.last.into_iter().chain(stats.last).max();
                if let (Some(first), Some(last)) = (stats.first, stats.last) {
                    report.transcript_span = Some(match report.transcript_span {
                        Some((f, l)) => (f.min(first), l.max(last)),
                        None => (first, last),
                    });
                    report.transcripts_from.push(Agent::ClaudeCode);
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
                report.retention = claude_retention(log, start, stats.earliest, opts);
                usage.extend(stats.usage);
                stats.sessions
            }
            (Agent::ClaudeCode, None) => 0,
            // The index has each session's model and tokens.
            (Agent::Codex, Some((start, end)))
                if let Some(threads) = log.index.as_deref().and_then(codex::threads) =>
            {
                let stats = codex::read(&threads, start, end);
                report.first = report.first.into_iter().chain(stats.first).min();
                report.last = report.last.into_iter().chain(stats.last).max();
                codex_tokens.extend(stats.models);
                stats.sessions
            }
            // Transcripts aren't read yet: count sessions by when they were last written.
            (Agent::Codex, _) => log
                .sessions
                .iter()
                .filter(|s| {
                    s.modified
                        .is_none_or(|m| m.to_zoned_datetime(opts.tz.clone()).year() == opts.year)
                })
                .count(),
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
    for u in &usage {
        report.tokens.add(u);
        if let Some(at) = u.at {
            let local = at.to_zoned_datetime(opts.tz.clone());
            let day = local.weekday().to_monday_zero_offset() as usize;
            report.heatmap[day][local.hour() as usize] += 1;
        }
        let price = opts.pricing.find(&u.model);
        let name = price.map_or("Other models", |p| p.name.as_str());
        let i = match models.iter().position(|m| m.name == name) {
            Some(i) => i,
            None => {
                models.push(ModelUsage {
                    name: name.to_string(),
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
    report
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
    fn counts_codex_sessions_by_file_time() {
        let at = |s: &str| Some(s.parse::<Timestamp>().unwrap());
        let log = AgentLog {
            agent: Agent::Codex,
            root: PathBuf::from("/h/.codex/sessions"),
            sessions: [at("2025-12-31T12:00:00Z"), at("2026-01-02T00:00:00Z"), None]
                .into_iter()
                .enumerate()
                .map(|(i, modified)| SessionFile {
                    path: PathBuf::from(format!("{i}.jsonl")),
                    modified,
                })
                .collect(),
            index: None,
        };
        let pricing = Pricing::embedded();
        let report = build(&[&log], &options(&pricing, "2026-12-10T00:00:00Z"));
        assert_eq!(report.sources[0].sessions, 2);
        assert_eq!(report.sessions, 2);
        assert_eq!(
            report.sources[0].path.replace('\\', "/"),
            "~/.codex/sessions"
        );
        assert_eq!(report.tokens.total(), 0);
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
        let retention = build(&[&log], &opts).retention.unwrap();
        assert_eq!((retention.keep_days, retention.configured), (30, false));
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
        let retention = build(&[&log], &opts).retention.unwrap();
        assert_eq!((retention.keep_days, retention.configured), (90, true));

        // Kept long enough: no warning, whatever's left.
        let (_home, log) = claude_home(&lines, Some(r#"{"cleanupPeriodDays": 400}"#));
        assert!(build(&[&log], &opts).retention.is_none());

        // Logs from before the year are still there, so nothing in it was deleted.
        let (_home, log) = claude_home(
            &[
                line("z", "2025-12-30T10:00:00Z", "claude-opus-5-5", 1, 1),
                lines[0].clone(),
            ],
            None,
        );
        assert!(build(&[&log], &opts).retention.is_none());
    }
}
