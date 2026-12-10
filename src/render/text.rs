//! The static report: every section printed at once, for `--static` and piped output.

use jiff::tz::TimeZone;

use super::{CYAN, ORANGE, PINK, Painter, VIOLET, banner, thousands};
use crate::stats::{Ranked, Report};

const INDENT: &str = "  ";
const BAR_WIDTH: usize = 24;
const NAME_WIDTH: usize = 22;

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
        out.push_str(&ranking(painter, &report.top_programs, columns, false));
    }
    if !report.top_subcommands.is_empty() {
        out.push_str(&heading(painter, "Top subcommands"));
        out.push_str(&ranking(painter, &report.top_subcommands, columns, true));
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

/// A ranked list with bars scaled to the top entry. Subcommand percentages are of their program.
fn ranking(painter: &Painter, items: &[Ranked], columns: usize, subcommands: bool) -> String {
    let Some(max) = items.iter().map(|r| r.count).max() else {
        return String::new();
    };
    let name_width = items
        .iter()
        .map(|r| r.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(NAME_WIDTH);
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
        let color = super::along(&[PINK, ORANGE, CYAN, VIOLET], t);
        let name = truncate(&item.name, name_width);
        let of = match item.name.split_once(' ') {
            Some((program, _)) if subcommands => format!(" of {program}"),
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
    fn truncates_long_names() {
        assert_eq!(truncate("kubectl", 10), "kubectl");
        assert_eq!(truncate("docker compose up", 10), "docker co…");
    }
}
