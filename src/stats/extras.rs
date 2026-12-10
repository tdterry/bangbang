//! The fun extras: one-liners and pipes, typos, rage repeats, failures, slow commands,
//! newcomers and abandoned tools, and editor wars.

use std::collections::{HashMap, HashSet};

use jiff::civil::Date;
use serde::Serialize;

use super::{Counted, Options, Ranked, category_of, percent, rank};
use crate::cmdparse::{self, Dialect, SimpleCommand};
use crate::redact::redact;

#[derive(Debug, Default, Serialize)]
pub struct Extras {
    /// The longest single-line command, with secrets masked.
    pub longest: Option<OneLiner>,
    pub pipes: Option<Pipes>,
    /// Programs typed rarely, one keystroke away from one you use a lot.
    pub typos: Vec<Typo>,
    /// The same command run three or more times within a minute.
    pub rage: Option<Rage>,
    /// Exit codes, when the history records them (atuin, nushell sqlite).
    pub failures: Option<Failures>,
    /// The longest-running commands, leaving out interactive ones like editors and `ssh`.
    pub slowest: Vec<Slow>,
    /// Programs used this year that never appear in earlier history.
    pub newcomers: Vec<Newcomer>,
    /// Programs used often last year and not at all this year.
    pub abandoned: Vec<Ranked>,
    /// Editors head to head; `percent` is of all editor runs.
    pub editors: Vec<Ranked>,
}

#[derive(Debug, Serialize)]
pub struct OneLiner {
    pub command: String,
    pub length: usize,
    pub pipes: usize,
}

#[derive(Debug, Serialize)]
pub struct Pipes {
    /// Commands with at least one pipe.
    pub pipelines: usize,
    /// The most pipes in one command.
    pub most: usize,
    /// What you pipe into most; `percent` is of all piped-into programs.
    pub into: Vec<Ranked>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Typo {
    pub typed: String,
    pub meant: String,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct Rage {
    /// Bursts of three or more identical commands within a minute of each other.
    pub bursts: usize,
    /// The command in the longest burst, as program and subcommand.
    pub longest_command: String,
    pub longest_times: usize,
    /// Commands by number of bursts; `percent` is of all bursts.
    pub top: Vec<Ranked>,
}

#[derive(Debug, Serialize)]
pub struct Failures {
    /// Commands whose exit code is known.
    pub known: usize,
    /// Of those, how many exited non-zero (Ctrl-C excluded).
    pub failed: usize,
    pub percent: f64,
    /// Programs by failures; `percent` is the share of that program's runs that failed.
    pub most_failed: Vec<Ranked>,
}

#[derive(Debug, Serialize)]
pub struct Slow {
    /// Program and subcommand, never the full command line.
    pub command: String,
    pub seconds: f64,
}

#[derive(Debug, Serialize)]
pub struct Newcomer {
    pub name: String,
    pub count: usize,
    /// First use this year, when it was dated.
    pub first_used: Option<Date>,
}

/// Programs seen in history from before the report's year.
#[derive(Default)]
pub(super) struct Prior {
    pub entries: usize,
    pub programs: HashSet<String>,
    pub last_year: HashMap<String, usize>,
}

const MAX_LISTED: usize = 5;
/// Longer lines are pastes, not one-liners.
const MAX_ONE_LINER: usize = 400;
const RAGE_WINDOW: i64 = 60;
const RAGE_MIN: usize = 3;
/// Exit status of a command stopped with Ctrl-C, which isn't a failure.
const INTERRUPTED: i32 = 130;

/// Programs that are fine to repeat, wait on, or that real typos never resemble.
const CALM: &[&str] = &[
    "ls", "ll", "la", "l", "clear", "cd", "pwd", "exit", "history", "date", "echo", "true",
];
/// Interactive programs whose duration is time spent in them, not waiting on them.
const INTERACTIVE: &[&str] = &[
    "ssh",
    "mosh",
    "tmux",
    "screen",
    "less",
    "more",
    "man",
    "top",
    "htop",
    "btop",
    "watch",
    "tail",
    "sleep",
    "ping",
    "zsh",
    "bash",
    "fish",
    "sh",
    "nu",
    "pwsh",
    "python",
    "python3",
    "node",
    "irb",
    "psql",
    "mysql",
    "sqlite3",
    "redis-cli",
    "k9s",
    "lazygit",
    "tig",
    "claude",
    "journalctl",
    "fzf",
    "ranger",
    "nnn",
    "yazi",
    "mc",
    "aider",
];
/// Subcommands that stay attached until you leave them.
const INTERACTIVE_SUBCOMMANDS: &[&str] = &[
    "logs",
    "exec",
    "attach",
    "port-forward",
    "shell",
    "console",
    "repl",
    "watch",
    "serve",
    "dev",
    "start",
    "run",
    "up",
];
/// Shell builtins: never on `PATH`, never typos.
const BUILTINS: &[&str] = &[
    "cd", "echo", "export", "source", "alias", "unalias", "unset", "set", "exit", "history",
    "type", "eval", "read", "test", "true", "false", "jobs", "fg", "bg", "kill", "wait", "ulimit",
    "umask", "pushd", "popd", "dirs", "local", "return", "shift", "trap", "exec", "hash", "rehash",
    "setopt", "unsetopt", "bindkey", "builtin", "command", "let", "declare", "typeset",
];
const EDITORS: &[&str] = &[
    "vim", "nvim", "vi", "nano", "emacs", "code", "hx", "helix", "micro", "subl", "zed", "mate",
    "kak", "cursor", "idea", "pico", "ed",
];

pub(super) fn build(
    counted: &[Counted],
    programs: &HashMap<String, usize>,
    prior: &Prior,
    opts: &Options,
) -> Extras {
    Extras {
        // The one place a whole command line is shown; `--private` hides it.
        longest: longest(counted).filter(|_| !opts.private),
        pipes: pipes(counted),
        typos: typos(programs, opts),
        rage: rage(counted),
        failures: failures(counted),
        slowest: slowest(counted),
        newcomers: newcomers(counted, programs, prior),
        abandoned: abandoned(programs, prior),
        editors: editors(programs),
    }
}

/// `program subcommand`, or just `program`.
fn label(command: &SimpleCommand) -> String {
    match &command.subcommand {
        Some(sub) => format!("{} {sub}", command.program),
        None => command.program.clone(),
    }
}

fn longest(counted: &[Counted]) -> Option<OneLiner> {
    let line = counted
        .iter()
        .map(|c| c.raw.trim())
        .filter(|raw| !raw.contains('\n') && raw.chars().count() <= MAX_ONE_LINER)
        // The first of equally long lines wins, so the result doesn't depend on hash order.
        .fold(None::<&str>, |best, raw| match best {
            Some(b) if b.chars().count() >= raw.chars().count() => Some(b),
            _ => Some(raw),
        })?;
    Some(OneLiner {
        command: redact(line),
        length: line.chars().count(),
        pipes: pipeline(line).len() - 1,
    })
}

/// Splits a command line at its pipes (`|`, not `||`), outside quotes.
fn pipeline(line: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut quote = None;
    let mut start = 0;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'\'' || b == b'"' => quote = Some(b),
            None if b == b'\\' => i += 1,
            None if b == b'|' => {
                if bytes.get(i + 1) == Some(&b'|') {
                    i += 1;
                } else if i > 0 && bytes[i - 1] == b'|' {
                } else {
                    segments.push(&line[start..i]);
                    start = i + 1;
                    // `|&` pipes stderr too.
                    if bytes.get(i + 1) == Some(&b'&') {
                        i += 1;
                        start += 1;
                    }
                }
            }
            None => {}
        }
        i += 1;
    }
    segments.push(&line[start.min(line.len())..]);
    segments
}

fn pipes(counted: &[Counted]) -> Option<Pipes> {
    let mut pipelines = 0;
    let mut most = 0;
    let mut into: HashMap<String, usize> = HashMap::new();
    for c in counted {
        let segments = pipeline(c.raw);
        if segments.len() < 2 {
            continue;
        }
        pipelines += 1;
        most = most.max(segments.len() - 1);
        for segment in &segments[1..] {
            if let Some(command) = cmdparse::parse(segment, Dialect::Posix, &Default::default())
                .into_iter()
                .next()
            {
                *into.entry(command.program).or_default() += 1;
            }
        }
    }
    if pipelines == 0 {
        return None;
    }
    let total = into.values().sum();
    Some(Pipes {
        pipelines,
        most,
        into: rank(
            into.into_iter().map(|(n, c)| (n, c, total)).collect(),
            MAX_LISTED,
        ),
    })
}

/// Edit distance counting a swap of neighbors as one edit (`gti` → `git`).
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn typos(programs: &HashMap<String, usize>, opts: &Options) -> Vec<Typo> {
    let frequent: Vec<(&String, usize)> = programs
        .iter()
        .filter(|(name, count)| **count >= 10 && name.chars().count() >= 2)
        .map(|(n, c)| (n, *c))
        .collect();
    let mut typos: Vec<Typo> = programs
        .iter()
        .filter(|(typed, count)| {
            typed.chars().count() >= 2
                && typed
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
                && !BUILTINS.contains(&typed.as_str())
                && !CALM.contains(&typed.as_str())
                && category_of(typed).is_none()
                && **count < 10
                && !opts.command_exists.is_some_and(|exists| exists(typed))
        })
        .filter_map(|(typed, &count)| {
            let meant = frequent
                .iter()
                .filter(|(meant, meant_count)| {
                    *meant_count >= count * 10 && distance(typed, meant) == 1
                })
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))?;
            Some(Typo {
                typed: typed.clone(),
                meant: meant.0.clone(),
                count,
            })
        })
        .collect();
    typos.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.typed.cmp(&b.typed)));
    typos.truncate(MAX_LISTED);
    typos
}

fn rage(counted: &[Counted]) -> Option<Rage> {
    let mut timed: Vec<_> = counted
        .iter()
        .filter_map(|c| Some((c.at?, c)))
        .filter(|(_, c)| {
            c.commands
                .first()
                .is_some_and(|cmd| !CALM.contains(&cmd.program.as_str()))
        })
        .collect();
    timed.sort_by_key(|(at, _)| *at);

    let mut by_command: HashMap<String, usize> = HashMap::new();
    let mut bursts = 0;
    let mut longest: Option<(String, usize)> = None;
    let mut finish = |run: &[(jiff::Timestamp, &Counted)]| {
        if run.len() < RAGE_MIN {
            return;
        }
        let name = label(&run[0].1.commands[0]);
        bursts += 1;
        *by_command.entry(name.clone()).or_default() += 1;
        if longest.as_ref().is_none_or(|(_, n)| run.len() > *n) {
            longest = Some((name, run.len()));
        }
    };
    let mut start = 0;
    for i in 1..=timed.len() {
        let continues = i < timed.len()
            && timed[i].1.raw.trim() == timed[i - 1].1.raw.trim()
            && timed[i].0.as_second() - timed[i - 1].0.as_second() <= RAGE_WINDOW;
        if !continues {
            finish(&timed[start..i]);
            start = i;
        }
    }
    let (longest_command, longest_times) = longest?;
    Some(Rage {
        bursts,
        longest_command,
        longest_times,
        top: rank(
            by_command
                .into_iter()
                .map(|(n, c)| (n, c, bursts))
                .collect(),
            3,
        ),
    })
}

fn failures(counted: &[Counted]) -> Option<Failures> {
    let mut known = 0;
    let mut failed = 0;
    let mut runs: HashMap<String, (usize, usize)> = HashMap::new();
    for c in counted {
        let (Some(exit), Some(command)) = (c.exit, c.commands.first()) else {
            continue;
        };
        known += 1;
        let entry = runs.entry(command.program.clone()).or_default();
        entry.0 += 1;
        if exit != 0 && exit != INTERRUPTED {
            failed += 1;
            entry.1 += 1;
        }
    }
    if known < 20 {
        return None;
    }
    let mut most_failed: Vec<_> = runs
        .into_iter()
        .filter(|(_, (_, failed))| *failed >= 3)
        .map(|(name, (runs, failed))| Ranked {
            name,
            count: failed,
            percent: percent(failed, runs),
        })
        .collect();
    most_failed.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    most_failed.truncate(3);
    Some(Failures {
        known,
        failed,
        percent: percent(failed, known),
        most_failed,
    })
}

fn slowest(counted: &[Counted]) -> Vec<Slow> {
    let mut slow: Vec<Slow> = counted
        .iter()
        .filter_map(|c| {
            let seconds = c.duration?.as_secs_f64();
            let command = c.commands.first()?;
            let program = command.program.as_str();
            let interactive = INTERACTIVE.contains(&program)
                || EDITORS.contains(&program)
                || category_of(program) == Some("editors")
                || command
                    .subcommand
                    .as_deref()
                    .is_some_and(|s| INTERACTIVE_SUBCOMMANDS.contains(&s))
                || command
                    .args
                    .iter()
                    .any(|a| a == "-f" || a == "--follow" || a == "-w" || a == "--watch");
            (seconds >= 1.0 && !interactive).then(|| Slow {
                command: label(command),
                seconds: (seconds * 10.0).round() / 10.0,
            })
        })
        .collect();
    slow.sort_by(|a, b| {
        b.seconds
            .total_cmp(&a.seconds)
            .then_with(|| a.command.cmp(&b.command))
    });
    // One entry per command, so a single slow build doesn't fill the list.
    let mut seen = HashSet::new();
    slow.retain(|s| seen.insert(s.command.clone()));
    slow.truncate(3);
    slow
}

fn newcomers(
    counted: &[Counted],
    programs: &HashMap<String, usize>,
    prior: &Prior,
) -> Vec<Newcomer> {
    // Too little old history to tell what's new.
    if prior.entries < 100 {
        return Vec::new();
    }
    let mut first_used: HashMap<&str, Date> = HashMap::new();
    for c in counted {
        let Some(when) = c.when else { continue };
        for command in &c.commands {
            first_used
                .entry(command.program.as_str())
                .and_modify(|d| *d = (*d).min(when.date()))
                .or_insert(when.date());
        }
    }
    let mut new: Vec<Newcomer> = programs
        .iter()
        .filter(|(name, count)| {
            **count >= 5 && !prior.programs.contains(*name) && name.chars().any(char::is_alphabetic)
        })
        .map(|(name, &count)| Newcomer {
            name: name.clone(),
            count,
            first_used: first_used.get(name.as_str()).copied(),
        })
        .collect();
    new.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    new.truncate(MAX_LISTED);
    new
}

fn abandoned(programs: &HashMap<String, usize>, prior: &Prior) -> Vec<Ranked> {
    let total: usize = prior.last_year.values().sum();
    rank(
        prior
            .last_year
            .iter()
            .filter(|(name, count)| **count >= 10 && !programs.contains_key(*name))
            .map(|(name, &count)| (name.clone(), count, total))
            .collect(),
        MAX_LISTED,
    )
}

fn editors(programs: &HashMap<String, usize>) -> Vec<Ranked> {
    let used: Vec<(String, usize)> = programs
        .iter()
        .filter(|(name, _)| EDITORS.contains(&name.as_str()))
        .map(|(n, c)| (n.clone(), *c))
        .collect();
    let total = used.iter().map(|(_, c)| c).sum();
    rank(
        used.into_iter().map(|(n, c)| (n, c, total)).collect(),
        MAX_LISTED,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_pipelines_outside_quotes() {
        assert_eq!(pipeline("ls"), ["ls"]);
        assert_eq!(pipeline("a | b |& c"), ["a ", " b ", " c"]);
        assert_eq!(pipeline("a || b"), ["a || b"]);
        assert_eq!(pipeline("grep 'a|b' x | wc"), ["grep 'a|b' x ", " wc"]);
        assert_eq!(pipeline(r"echo \| x"), [r"echo \| x"]);
    }

    #[test]
    fn edit_distance_counts_swaps_once() {
        assert_eq!(distance("gti", "git"), 1);
        assert_eq!(distance("gitt", "git"), 1);
        assert_eq!(distance("dokcer", "docker"), 1);
        assert_eq!(distance("kubectl", "kubectl"), 0);
        assert_eq!(distance("go", "git"), 2);
    }

    fn opts(exists: Option<fn(&str) -> bool>) -> Options {
        Options {
            year: 2026,
            tz: jiff::tz::TimeZone::UTC,
            top: 10,
            home: None,
            private: false,
            command_exists: exists,
        }
    }

    #[test]
    fn finds_typos_of_frequent_programs() {
        let programs: HashMap<String, usize> = [
            ("git", 200),
            ("gti", 4),
            ("docker", 50),
            ("dokcer", 2),
            ("gh", 30),
            ("cd", 100),
            ("ls", 80),
            ("sl", 1),
            ("rare", 1),
        ]
        .into_iter()
        .map(|(n, c)| (n.to_string(), c))
        .collect();
        let typos = typos(&programs, &opts(None));
        let pairs: Vec<_> = typos
            .iter()
            .map(|t| (t.typed.as_str(), t.meant.as_str(), t.count))
            .collect();
        // `gh` is frequent itself; `sl` is a joke program that some people have installed,
        // but here it isn't, so it counts.
        assert_eq!(
            pairs,
            [("gti", "git", 4), ("dokcer", "docker", 2), ("sl", "ls", 1)]
        );

        // Installed programs are never typos.
        let typos = super::typos(&programs, &opts(Some(|name| name == "sl")));
        assert!(typos.iter().all(|t| t.typed != "sl"));
    }
}
