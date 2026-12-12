//! Turns parsed history into the numbers shown in the recap.
//!
//! Nothing here knows how the report is drawn, and nothing reads the clock: the year and time
//! zone come in through [`Options`], so the same input always gives the same report.

use std::collections::HashMap;
use std::path::PathBuf;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use serde::Serialize;

use crate::agents::AgentReport;
use crate::aliases::Aliases;
use crate::cmdparse::{self, SimpleCommand};
use crate::sources::{History, Shell, display_path};

pub mod crossover;
mod extras;
mod personality;
mod time;

pub use extras::{Extras, Failures, Newcomer, Pipes, Rage, Slow, Typo};
pub use personality::{Personality, category_of};
pub use time::{BusiestDay, Rhythm, Streak, TimeStats};

pub struct Options {
    /// The calendar year to report on, in `tz`.
    pub year: i16,
    pub tz: TimeZone,
    /// How many entries each ranking keeps.
    pub top: usize,
    /// Used to shorten paths to `~/…` in the report.
    pub home: Option<PathBuf>,
    /// Whether a program is installed, so it isn't mistaken for a typo. `None` skips the
    /// check, which keeps tests independent of the machine.
    pub command_exists: Option<fn(&str) -> bool>,
    /// A span to count separately, for comparing with your coding agents over the time
    /// their logs cover.
    pub window: Option<(Timestamp, Timestamp)>,
}

/// The whole recap: your shell history and your coding agents. Either side can be left out,
/// by choice (`--only`, `bangbang setup`) or because nothing was found.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub year: i16,
    pub shell: Option<ShellReport>,
    pub agents: Option<AgentReport>,
    /// You and your agents side by side; needs both.
    pub crossover: Option<crossover::Crossover>,
}

/// What your shell history says about the year.
#[derive(Debug, Clone, Serialize)]
pub struct ShellReport {
    pub sources: Vec<Source>,
    pub totals: Totals,
    pub first_command: Option<Timestamp>,
    pub last_command: Option<Timestamp>,
    pub top_programs: Vec<Ranked>,
    /// `percent` here is the share of that program's runs, e.g. `git status` vs all `git`.
    pub top_subcommands: Vec<Ranked>,
    /// When you typed. `None` when no counted command has its own timestamp.
    pub time: Option<TimeStats>,
    /// `None` when none of your programs fit a category.
    pub personality: Option<Personality>,
    pub extras: Extras,
    pub data_quality: DataQuality,
    /// Counts within [`Options::window`]. Feeds the crossover cards; not reported itself.
    #[serde(skip)]
    pub window: Option<Window>,
}

/// What you typed within a span of time.
#[derive(Debug, Clone, Default)]
pub struct Window {
    pub commands: usize,
    pub programs: HashMap<String, usize>,
    pub subcommands: HashMap<(String, String), usize>,
    /// Commands by weekday (Monday first) and hour.
    pub heatmap: [[usize; 24]; 7],
}

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub shell: Shell,
    pub path: String,
    /// Commands from this file counted in the report's year.
    pub commands: usize,
    pub has_timestamps: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Totals {
    /// Command lines entered.
    pub commands: usize,
    /// Programs run; `git pull && make` is one command but two programs.
    pub programs_run: usize,
    pub distinct_programs: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Ranked {
    pub name: String,
    pub count: usize,
    pub percent: f64,
}

/// How much of the history could be placed in time.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DataQuality {
    /// Counted, with their own timestamp.
    pub dated: usize,
    /// Counted, dated from the entry before them.
    pub inferred: usize,
    /// Counted although they have no date, because their file has no timestamps at all.
    pub undated_included: usize,
    /// Left out: undated entries older than the first timestamp in their file, or in a file
    /// last written before the year began.
    pub undated_skipped: usize,
    /// Left out: dated in another year.
    pub other_years: usize,
    /// Left out: already counted from another source (e.g. both zsh's file and atuin).
    pub duplicates: usize,
}

/// A command line that counts toward the report, parsed once and shared by every card.
#[derive(Default)]
struct Counted<'a> {
    raw: &'a str,
    /// Local date and time, only when the entry has its own timestamp. Inferred times are too
    /// rough for time-of-day stats.
    when: Option<DateTime>,
    /// The entry's own timestamp, like `when`.
    at: Option<Timestamp>,
    duration: Option<jiff::SignedDuration>,
    exit: Option<i32>,
    commands: Vec<SimpleCommand>,
}

/// Builds the report. Call [`crate::sources::mark_duplicates`] on `histories` first so commands
/// recorded by two sources count once.
pub fn build(histories: &[History], aliases: &Aliases, opts: &Options) -> ShellReport {
    let mut quality = DataQuality::default();
    let mut counted: Vec<Counted> = Vec::new();
    let mut first_command: Option<Timestamp> = None;
    let mut last_command: Option<Timestamp> = None;
    let mut sources = Vec::new();
    let mut prior = extras::Prior::default();
    // Programs in an older entry, for newcomers and abandoned tools.
    let mut note_prior = |raw: &str, year: Option<i16>, dialect| {
        prior.entries += 1;
        for command in cmdparse::parse(raw, dialect, aliases) {
            if year == Some(opts.year - 1) {
                *prior.last_year.entry(command.program.clone()).or_default() += 1;
            }
            prior.programs.insert(command.program);
        }
    };

    for history in histories {
        let has_timestamps = history.has_timestamps();
        // A file last written before the year began can't hold commands from that year.
        let written_before_year = history
            .modified
            .is_some_and(|m| m.to_zoned_datetime(opts.tz.clone()).year() < opts.year);
        let dialect = history.shell.dialect();
        let mut from_source = 0;
        for entry in &history.entries {
            if entry.duplicate {
                quality.duplicates += 1;
                continue;
            }
            let mut when = None;
            match entry.time {
                Some(time) => {
                    let local = time.to_zoned_datetime(opts.tz.clone()).datetime();
                    if local.year() != opts.year {
                        quality.other_years += 1;
                        if local.year() < opts.year {
                            note_prior(&entry.raw, Some(local.year()), dialect);
                        }
                        continue;
                    }
                    if entry.time_inferred {
                        quality.inferred += 1;
                    } else {
                        quality.dated += 1;
                        when = Some(local);
                    }
                    first_command = Some(first_command.map_or(time, |t| t.min(time)));
                    last_command = Some(last_command.map_or(time, |t| t.max(time)));
                }
                None if has_timestamps || written_before_year => {
                    quality.undated_skipped += 1;
                    note_prior(&entry.raw, None, dialect);
                    continue;
                }
                None => quality.undated_included += 1,
            }
            from_source += 1;
            counted.push(Counted {
                raw: &entry.raw,
                when,
                at: when.and(entry.time),
                duration: entry.duration,
                exit: entry.exit_code,
                commands: cmdparse::parse(&entry.raw, dialect, aliases),
            });
        }
        sources.push(Source {
            shell: history.shell,
            path: display_path(&history.path, opts.home.as_deref()),
            commands: from_source,
            has_timestamps,
        });
    }

    let window = opts.window.map(|(from, to)| {
        let mut window = Window::default();
        for c in &counted {
            let (Some(at), Some(when)) = (c.at, c.when) else {
                continue;
            };
            if at < from || at > to {
                continue;
            }
            window.commands += 1;
            let day = when.weekday().to_monday_zero_offset() as usize;
            window.heatmap[day][when.hour() as usize] += 1;
            for command in &c.commands {
                if let Some(sub) = &command.subcommand {
                    *window
                        .subcommands
                        .entry((command.program.clone(), sub.clone()))
                        .or_default() += 1;
                }
                *window.programs.entry(command.program.clone()).or_default() += 1;
            }
        }
        window
    });

    let mut programs: HashMap<String, usize> = HashMap::new();
    let mut subcommands: HashMap<(String, String), usize> = HashMap::new();
    let mut programs_run = 0;
    for command in counted.iter().flat_map(|c| &c.commands) {
        programs_run += 1;
        if let Some(sub) = &command.subcommand {
            *subcommands
                .entry((command.program.clone(), sub.clone()))
                .or_default() += 1;
        }
        *programs.entry(command.program.clone()).or_default() += 1;
    }

    let top_subcommands = rank(
        subcommands
            .into_iter()
            .map(|((program, sub), count)| {
                let of = programs.get(&program).copied().unwrap_or(count);
                (format!("{program} {sub}"), count, of)
            })
            .collect(),
        opts.top,
    );
    let distinct_programs = programs.len();
    let personality = personality::build(&programs);
    let extras = extras::build(&counted, &programs, &prior, opts);
    let top_programs = rank(
        programs
            .into_iter()
            .map(|(name, count)| (name, count, programs_run))
            .collect(),
        opts.top,
    );

    ShellReport {
        sources,
        totals: Totals {
            commands: counted.len(),
            programs_run,
            distinct_programs,
        },
        first_command,
        last_command,
        top_programs,
        top_subcommands,
        time: time::build(&counted),
        personality,
        extras,
        data_quality: quality,
        window,
    }
}

/// Sorts `(name, count, out_of)` by count, then name, and keeps the first `top`.
pub fn rank(mut items: Vec<(String, usize, usize)>, top: usize) -> Vec<Ranked> {
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items.truncate(top);
    items
        .into_iter()
        .map(|(name, count, out_of)| Ranked {
            name,
            count,
            percent: percent(count, out_of),
        })
        .collect()
}

/// A percentage rounded to one decimal place.
fn percent(count: usize, out_of: usize) -> f64 {
    if out_of == 0 {
        return 0.0;
    }
    (count as f64 * 1000.0 / out_of as f64).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{self, Shell};

    fn history(shell: Shell, text: &str) -> History {
        History {
            shell,
            path: PathBuf::from("/h/hist"),
            modified: None,
            entries: sources::parse(shell, text.as_bytes()).unwrap(),
        }
    }

    fn opts(year: i16) -> Options {
        Options {
            year,
            tz: TimeZone::UTC,
            top: 10,
            home: None,
            command_exists: None,
            window: None,
        }
    }

    // 2025-12-31T23:59:00Z, 2026-01-01T00:00:00Z, 2026-06-01T00:00:00Z
    const LATE_2025: i64 = 1767225540;
    const JAN_2026: i64 = 1767225600;
    const JUN_2026: i64 = 1780272000;

    #[test]
    fn counts_only_the_requested_year() {
        let h = history(
            Shell::Zsh,
            &format!(
                "old undated\n: {LATE_2025}:0;git log\n: {JAN_2026}:0;git status && make\n: {JUN_2026}:0;git status\ninferred\n"
            ),
        );
        let report = build(&[h], &Aliases::default(), &opts(2026));
        assert_eq!(report.totals.commands, 3);
        assert_eq!(report.totals.programs_run, 4);
        assert_eq!(report.data_quality.dated, 2);
        assert_eq!(report.data_quality.inferred, 1);
        assert_eq!(report.data_quality.other_years, 1);
        assert_eq!(report.data_quality.undated_skipped, 1);
        assert_eq!(report.first_command, Timestamp::from_second(JAN_2026).ok());
        assert_eq!(report.last_command, Timestamp::from_second(JUN_2026).ok());
        assert_eq!(
            report.top_programs[0],
            Ranked {
                name: "git".into(),
                count: 2,
                percent: 50.0
            }
        );
        assert_eq!(
            report.top_subcommands[0],
            Ranked {
                name: "git status".into(),
                count: 2,
                percent: 100.0
            }
        );
    }

    #[test]
    fn counts_everything_from_files_without_timestamps() {
        let h = history(Shell::Bash, "ls\nls\ncd /tmp\n");
        let report = build(&[h], &Aliases::default(), &opts(2026));
        assert_eq!(report.totals.commands, 3);
        assert_eq!(report.data_quality.undated_included, 3);
        assert!(!report.sources[0].has_timestamps);
        assert_eq!(report.top_programs[0].name, "ls");
    }

    #[test]
    fn skips_undated_files_last_written_before_the_year() {
        let mut h = history(Shell::Bash, "ls\nls\n");
        h.modified = Timestamp::from_second(LATE_2025).ok();
        let report = build(&[h], &Aliases::default(), &opts(2026));
        assert_eq!(report.totals.commands, 0);
        assert_eq!(report.data_quality.undated_skipped, 2);
    }

    #[test]
    fn skips_duplicates_and_parses_each_dialect() {
        let mut zsh = history(Shell::Zsh, &format!(": {JAN_2026}:0;git status\n"));
        zsh.entries.push(sources::Entry {
            duplicate: true,
            ..zsh.entries[0].clone()
        });
        let pwsh = history(Shell::Pwsh, "Get-ChildItem | % { $_.Name }\n");
        let report = build(&[zsh, pwsh], &Aliases::default(), &opts(2026));
        assert_eq!(report.data_quality.duplicates, 1);
        let names: Vec<_> = report
            .top_programs
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["foreach-object", "get-childitem", "git"]);
    }

    #[test]
    fn ties_rank_alphabetically() {
        let h = history(Shell::Bash, "b\na\nc\nc\n");
        let report = build(&[h], &Aliases::default(), &opts(2026));
        let names: Vec<_> = report
            .top_programs
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["c", "a", "b"]);
    }
}
