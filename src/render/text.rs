//! The static report: every section printed at once, for `--static` and piped output.

use jiff::tz::TimeZone;

use super::{CYAN, Color, ORANGE, PINK, Painter, VIOLET, along, banner, thousands};
use crate::stats::{Directories, Personality, Ranked, Report, TimeStats};

const INDENT: &str = "  ";
const BAR_WIDTH: usize = 24;
const NAME_WIDTH: usize = 22;
const PATH_WIDTH: usize = 32;

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Cold to hot, for heatmaps and charts.
const HEAT: [Color; 3] = [VIOLET, PINK, ORANGE];

/// How a ranking's names are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    Programs,
    /// `git status`: percentages are of the program (`57% of git`).
    Subcommands,
    /// Long paths are cut from the left so the end stays visible.
    Paths,
}

/// Renders the whole report as text that fits in `columns`.
pub fn render(report: &Report, painter: &Painter, tz: &TimeZone, columns: usize) -> String {
    let mut out = banner::render(painter, report.year, columns);

    if report.totals.commands == 0 {
        out.push('\n');
        out.push_str(&format!(
            "{INDENT}No commands found for {}. Try another year with --year.\n",
            report.year
        ));
        out.push_str(&notes(report, painter));
        return out;
    }

    out.push_str(&heading(painter, &format!("{} at a glance", report.year)));
    let commands = thousands(report.totals.commands);
    let distinct = thousands(report.totals.distinct_programs);
    let num_width = commands.len().max(distinct.len());
    out.push_str(&format!(
        "{INDENT}{}  commands\n",
        painter.bold_fg(&format!("{commands:>num_width$}"), PINK)
    ));
    out.push_str(&format!(
        "{INDENT}{}  different programs\n",
        painter.bold_fg(&format!("{distinct:>num_width$}"), CYAN)
    ));
    if let (Some(first), Some(last)) = (report.first_command, report.last_command) {
        let day = |t: jiff::Timestamp| {
            t.to_zoned_datetime(tz.clone())
                .strftime("%b %-d")
                .to_string()
        };
        out.push_str(&format!(
            "{INDENT}{}\n",
            painter.dim(&format!("{} → {}", day(first), day(last)))
        ));
    }
    let used: Vec<_> = report.sources.iter().filter(|s| s.commands > 0).collect();
    let shell_width = used.iter().map(|s| s.shell.name().len()).max().unwrap_or(0);
    for source in used {
        out.push_str(&format!(
            "{INDENT}{}\n",
            painter.dim(&format!(
                "{:<shell_width$}  {}  {} commands",
                source.shell.name(),
                source.path,
                thousands(source.commands)
            ))
        ));
    }

    if !report.top_programs.is_empty() {
        out.push_str(&heading(painter, "Top commands"));
        out.push_str(&ranking(
            painter,
            &report.top_programs,
            columns,
            Names::Programs,
        ));
    }
    if !report.top_subcommands.is_empty() {
        out.push_str(&heading(painter, "Top subcommands"));
        out.push_str(&ranking(
            painter,
            &report.top_subcommands,
            columns,
            Names::Subcommands,
        ));
    }
    if let Some(time) = &report.time {
        out.push_str(&when_you_type(painter, time));
        out.push_str(&your_year(painter, time));
    }
    out.push_str(&directories(painter, &report.directories, columns));
    if let Some(personality) = &report.personality {
        out.push_str(&personality_section(painter, personality));
    }
    out.push_str(&notes(report, painter));
    out
}

fn heading(painter: &Painter, title: &str) -> String {
    format!(
        "\n{INDENT}{} {}\n",
        painter.bold_fg("!!", PINK),
        painter.bold(&title.to_uppercase())
    )
}

/// A ranked list with bars scaled to the top entry.
fn ranking(painter: &Painter, items: &[Ranked], columns: usize, names: Names) -> String {
    let Some(max) = items.iter().map(|r| r.count).max() else {
        return String::new();
    };
    let name_width = items
        .iter()
        .map(|r| r.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(if names == Names::Paths {
            PATH_WIDTH
        } else {
            NAME_WIDTH
        });
    let count_width = items
        .iter()
        .map(|r| thousands(r.count).len())
        .max()
        .unwrap_or(1);
    let rank_width = items.len().to_string().len();
    // Shrink the bars on narrow terminals: rank, name, count, and percent need ~25 columns more.
    let fixed = INDENT.len() + rank_width + 2 + name_width + 2 + 2 + count_width + 9;
    let bar_width = columns.saturating_sub(fixed).clamp(4, BAR_WIDTH);

    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        let t = if items.len() > 1 {
            i as f32 / (items.len() - 1) as f32
        } else {
            0.0
        };
        let color = along(&[PINK, ORANGE, CYAN, VIOLET], t);
        let name = if names == Names::Paths {
            truncate_left(&item.name, name_width)
        } else {
            truncate(&item.name, name_width)
        };
        let of = match item.name.split_once(' ') {
            Some((program, _)) if names == Names::Subcommands => format!(" of {program}"),
            _ => String::new(),
        };
        let line = format!(
            "{INDENT}{} {}  {}  {} {}",
            painter.dim(&format!("{:>rank_width$}", i + 1)),
            painter.bold(&format!("{name:<name_width$}")),
            painter.fg(
                &format!("{:<bar_width$}", bar(item.count, max, bar_width)),
                color
            ),
            format_args!("{:>count_width$}", thousands(item.count)),
            painter.dim(&format!("{:>5.1}%{of}", item.percent)),
        );
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// A horizontal bar `width` cells long at `max`, using eighth blocks for a smooth end.
fn bar(count: usize, max: usize, width: usize) -> String {
    const PARTIAL: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    if max == 0 {
        return String::new();
    }
    let eighths = (count * width * 8).div_ceil(max).max(1);
    let mut s = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        s.push(PARTIAL[eighths % 8]);
    }
    s
}

fn truncate(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        return s.to_string();
    }
    let mut out: String = s.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// How to start recording timestamps, for each source that can lack them.
const TIMESTAMP_TIPS: &[(&str, &str)] = &[
    (
        "zsh",
        "To date future zsh history, add `setopt EXTENDED_HISTORY` to ~/.zshrc.",
    ),
    (
        "bash",
        "To date future bash history, add `export HISTTIMEFORMAT='%F %T '` to ~/.bashrc.",
    ),
    (
        "pwsh",
        "PowerShell never records when commands ran; atuin can, and bangbang reads it.",
    ),
    (
        "nushell",
        "To date future nushell history, set `$env.config.history.file_format = \"sqlite\"`.",
    ),
];

/// The weekday × hour heatmap and your rhythm.
fn when_you_type(painter: &Painter, time: &TimeStats) -> String {
    const SHADES: [char; 4] = ['░', '▒', '▓', '█'];
    let max = time
        .heatmap
        .iter()
        .flatten()
        .copied()
        .max()
        .unwrap_or(0)
        .max(1);

    let mut out = heading(painter, "When you type");
    // Hour labels every 6 hours; each hour is two columns wide.
    let mut axis = String::new();
    for hour in (0..24).step_by(6) {
        axis.push_str(&format!("{:<12}", hour_label(hour)));
    }
    out.push_str(&format!("{INDENT}    {}\n", painter.dim(axis.trim_end())));
    for (day, hours) in time.heatmap.iter().enumerate() {
        let mut row = String::new();
        for &count in hours {
            if count == 0 {
                row.push_str(&painter.dim("· "));
                continue;
            }
            let level = (count * SHADES.len()).div_ceil(max).clamp(1, SHADES.len());
            let cell: String = [SHADES[level - 1]; 2].iter().collect();
            let heat = along(&HEAT, (level - 1) as f32 / (SHADES.len() - 1) as f32);
            row.push_str(&painter.fg(&cell, heat));
        }
        out.push_str(&format!(
            "{INDENT}{} {}\n",
            painter.dim(WEEKDAYS[day]),
            row.trim_end()
        ));
    }
    out.push('\n');
    out.push_str(&format!(
        "{INDENT}{}  {}\n",
        painter.bold_fg(time.rhythm.title, PINK),
        painter.dim(&format!(
            "{:.1}% after midnight · {:.1}% before 9am",
            time.rhythm.night_percent, time.rhythm.morning_percent
        ))
    ));
    out.push_str(&format!(
        "{INDENT}Busiest hour {}, busiest day {}.\n",
        painter.bold(&hour_label(time.peak_hour)),
        painter.bold(WEEKDAY_NAMES[time.peak_weekday as usize])
    ));
    out
}

/// Months as a column chart, then the busiest day and longest streak.
fn your_year(painter: &Painter, time: &TimeStats) -> String {
    const LEVELS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    const ROWS: usize = 4;
    let max = time.by_month.iter().copied().max().unwrap_or(0).max(1);

    let mut out = heading(painter, "Your year");
    for row in (0..ROWS).rev() {
        let mut line = String::new();
        for (month, &count) in time.by_month.iter().enumerate() {
            let eighths = (count * ROWS * 8).div_ceil(max);
            let fill = eighths.saturating_sub(row * 8).min(8);
            let cell: String = [LEVELS[fill]; 3].iter().collect();
            let color = along(&[VIOLET, CYAN, PINK], month as f32 / 11.0);
            line.push_str(&painter.fg(&cell, color));
            line.push(' ');
        }
        out.push_str(&format!("{INDENT}{}\n", line.trim_end()));
    }
    out.push_str(&format!("{INDENT}{}\n", painter.dim(&MONTHS.join(" "))));
    let peak = time.peak_month as usize - 1;
    out.push('\n');
    out.push_str(&format!(
        "{INDENT}Peak month: {}, {} commands.\n",
        painter.bold(MONTH_NAMES[peak]),
        thousands(time.by_month[peak])
    ));

    let busiest = &time.busiest_day;
    let programs: Vec<_> = busiest
        .top_programs
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    out.push_str(&format!(
        "{INDENT}Busiest day: {}, {} commands{}.\n",
        painter.bold_fg(&busiest.date.strftime("%a, %b %-d").to_string(), ORANGE),
        thousands(busiest.commands),
        if programs.is_empty() {
            String::new()
        } else {
            format!(" ({})", programs.join(", "))
        }
    ));
    let streak = &time.longest_streak;
    let streak_text = if streak.days == 1 {
        "1 day".to_string()
    } else {
        format!(
            "{} days ({} → {})",
            streak.days,
            streak.start.strftime("%b %-d"),
            streak.end.strftime("%b %-d")
        )
    };
    out.push_str(&format!(
        "{INDENT}Longest streak: {}. Active on {} days.\n",
        painter.bold_fg(&streak_text, CYAN),
        thousands(time.active_days)
    ));
    out
}

fn directories(painter: &Painter, dirs: &Directories, columns: usize) -> String {
    let mut out = String::new();
    if !dirs.worked_in.is_empty() {
        out.push_str(&heading(painter, "Where you worked"));
        out.push_str(&ranking(painter, &dirs.worked_in, columns, Names::Paths));
    } else if !dirs.cd_targets.is_empty() {
        out.push_str(&heading(painter, "Where you cd'd"));
        out.push_str(&ranking(painter, &dirs.cd_targets, columns, Names::Paths));
    } else {
        return out;
    }
    if dirs.parent_jumps > 0 {
        out.push_str(&format!(
            "{INDENT}{}\n",
            painter.dim(&format!(
                "{} `cd`s in all, {} of them back up with `cd ..`.",
                thousands(dirs.cd_count),
                thousands(dirs.parent_jumps)
            ))
        ));
    }
    out
}

fn personality_section(painter: &Painter, personality: &Personality) -> String {
    let mut out = heading(painter, "Your shell personality");
    out.push_str(&format!(
        "{INDENT}{}\n",
        painter.gradient(&personality.title, &[CYAN, VIOLET, PINK])
    ));
    out.push_str(&format!("{INDENT}{}\n", personality.blurb));
    let mix: Vec<_> = personality
        .breakdown
        .iter()
        .take(4)
        .map(|r| format!("{} {:.0}%", r.name, r.percent))
        .collect();
    out.push_str(&format!("{INDENT}{}\n", painter.dim(&mix.join(" · "))));
    out
}

/// `0` → `midnight`, `9` → `9am`, `12` → `noon`, `15` → `3pm`.
fn hour_label(hour: u8) -> String {
    match hour {
        0 => "midnight".to_string(),
        12 => "noon".to_string(),
        1..=11 => format!("{hour}am"),
        _ => format!("{}pm", hour - 12),
    }
}

/// Explains anything that was left out or estimated.
fn notes(report: &Report, painter: &Painter) -> String {
    let q = &report.data_quality;
    let mut lines = Vec::new();
    if q.undated_included > 0 {
        let shells: Vec<_> = report
            .sources
            .iter()
            .filter(|s| !s.has_timestamps)
            .map(|s| s.shell.name())
            .collect();
        lines.push(format!(
            "{} no timestamps, so {} toward {}.",
            count(q.undated_included, "command has", "commands have"),
            if q.undated_included == 1 {
                "it counts"
            } else {
                "they all count"
            },
            report.year
        ));
        lines.extend(
            TIMESTAMP_TIPS
                .iter()
                .filter(|(shell, _)| shells.contains(shell))
                .map(|(_, tip)| tip.to_string()),
        );
    }
    if q.duplicates > 0 {
        lines.push(format!(
            "{} recorded by more than one history (like zsh's and atuin's) and counted once.",
            count(q.duplicates, "command was", "commands were")
        ));
    }
    if q.undated_skipped > 0 {
        lines.push(format!(
            "{} no timestamp and {} left out.",
            count(
                q.undated_skipped,
                "older command has",
                "older commands have"
            ),
            if q.undated_skipped == 1 {
                "was"
            } else {
                "were"
            }
        ));
    }
    if q.inferred > 0 {
        lines.push(format!(
            "{} no timestamp and took the time of the command before.",
            count(q.inferred, "command had", "commands had")
        ));
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = heading(painter, "Notes");
    for line in lines {
        out.push_str(&format!("{INDENT}{}\n", painter.dim(&format!("· {line}"))));
    }
    out
}

/// Keeps the end of a path: `~/work/clients/acme/app` → `…/acme/app`.
fn truncate_left(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len <= width {
        return s.to_string();
    }
    let tail: String = s.chars().skip(len - width.saturating_sub(1)).collect();
    // Start at a path separator rather than partway through a folder name.
    let tail = match tail.find(['/', '\\']) {
        Some(i) if i > 0 => &tail[i..],
        _ => &tail[..],
    };
    format!("…{tail}")
}

/// `3, "file", "files"` → `3 files`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_scale_to_the_maximum() {
        assert_eq!(bar(10, 10, 4), "████");
        assert_eq!(bar(5, 10, 4), "██");
        assert_eq!(bar(1, 100, 4), "▏");
        assert_eq!(bar(9, 16, 4), "██▎");
    }

    #[test]
    fn labels_hours() {
        assert_eq!(hour_label(0), "midnight");
        assert_eq!(hour_label(9), "9am");
        assert_eq!(hour_label(12), "noon");
        assert_eq!(hour_label(23), "11pm");
    }

    #[test]
    fn truncates_paths_from_the_left() {
        assert_eq!(truncate_left("~/work/app", 20), "~/work/app");
        assert_eq!(truncate_left("~/work/clients/acme/app", 12), "…/acme/app");
    }

    #[test]
    fn truncates_long_names() {
        assert_eq!(truncate("kubectl", 10), "kubectl");
        assert_eq!(truncate("docker compose up", 10), "docker co…");
    }
}
