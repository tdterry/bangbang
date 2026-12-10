//! Cards that frame the recap: the intro, your personality, the outro, and notes.

use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use super::{Ctx, truncate, wrap};
use crate::render::banner::{self, gradient};
use crate::render::thousands;
use crate::stats::{Report, ShellReport};

pub(super) fn intro(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = banner::lines(report.year, width, ctx);
    lines.push(Line::default());
    // One row per source: name, where it lives, how much it held.
    let mut rows: Vec<(String, String, String)> = Vec::new();

    if let Some(shell) = &report.shell {
        if shell.totals.commands == 0 {
            lines.push(Line::styled(
                format!(
                    "No shell commands found for {}. Try another year with --year.",
                    report.year
                ),
                ctx.text(),
            ));
        } else {
            lines.extend(shell_totals(shell, ctx));
        }
        rows.extend(shell.sources.iter().filter(|s| s.commands > 0).map(|s| {
            (
                s.shell.name().to_string(),
                s.path.clone(),
                format!("{} commands", thousands(s.commands)),
            )
        }));
    }

    if let Some(agents) = &report.agents {
        let sessions: usize = agents.sources.iter().map(|s| s.sessions).sum();
        if report.shell.is_some() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            Span::styled(
                thousands(ctx.tween(sessions)),
                ctx.strong(ctx.theme.accent2),
            ),
            Span::styled(
                format!(
                    " coding-agent session{}",
                    if sessions == 1 { "" } else { "s" }
                ),
                ctx.text(),
            ),
        ]));
        rows.extend(agents.sources.iter().map(|s| {
            (
                s.agent.name().to_string(),
                s.path.clone(),
                format!(
                    "{} session{}",
                    thousands(s.sessions),
                    if s.sessions == 1 { "" } else { "s" }
                ),
            )
        }));
    }

    let name_width = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
    for (name, path, amount) in rows {
        let text = format!("{name:<name_width$}  {path}  {amount}");
        lines.push(Line::styled(truncate(&text, width, ctx.glyphs), ctx.dim()));
    }
    lines
}

/// Commands, programs, and the span of dates they cover.
fn shell_totals(report: &ShellReport, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled(
            thousands(ctx.tween(report.totals.commands)),
            ctx.strong(ctx.theme.accent),
        ),
        Span::styled(" commands", ctx.text()),
        Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
        Span::styled(
            thousands(ctx.tween(report.totals.distinct_programs)),
            ctx.strong(ctx.theme.cool),
        ),
        Span::styled(" different programs", ctx.text()),
    ])];
    if let (Some(first), Some(last)) = (report.first_command, report.last_command) {
        let day = |t: jiff::Timestamp| {
            t.to_zoned_datetime(ctx.tz.clone())
                .strftime("%b %-d")
                .to_string()
        };
        lines.push(Line::styled(
            format!("{} {} {}", day(first), ctx.glyphs.arrow, day(last)),
            ctx.dim(),
        ));
    }
    lines
}

pub(super) fn personality(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let Some(p) = &report.personality else {
        return Vec::new();
    };
    let mut lines = vec![
        Line::styled("Your shell personality is", ctx.dim()),
        Line::default(),
    ];
    match banner::figlet_wrapped(&p.title, width) {
        Some(art) => lines.extend(
            art.iter()
                .map(|row| Line::from(gradient(row, &ctx.theme.title, true))),
        ),
        None => lines.push(Line::from(gradient(&p.title, &ctx.theme.title, true))),
    }
    lines.push(Line::default());
    lines.extend(
        wrap(&p.blurb, width)
            .into_iter()
            .map(|l| Line::styled(l, ctx.text().add_modifier(Modifier::ITALIC))),
    );
    lines.push(Line::default());
    let mut mix = Vec::new();
    for (i, r) in p.breakdown.iter().take(4).enumerate() {
        if i > 0 {
            mix.push(Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()));
        }
        mix.push(Span::styled(r.name.clone(), ctx.text()));
        mix.push(Span::styled(
            format!(" {:.0}%", r.percent),
            ctx.strong(ctx.theme.ranks[i.min(3)]),
        ));
    }
    let mix = Line::from(mix);
    if mix.width() <= width {
        lines.push(mix);
    } else {
        lines.extend(
            p.breakdown
                .iter()
                .take(4)
                .map(|r| Line::styled(format!("{} {:.0}%", r.name, r.percent), ctx.text())),
        );
    }
    lines
}

pub(super) fn outro(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut rows: Vec<(&str, String)> = vec![(
        "Commands",
        format!(
            "{} ({} programs)",
            thousands(report.totals.commands),
            thousands(report.totals.distinct_programs)
        ),
    )];
    if let Some(top) = report.top_programs.first() {
        rows.push((
            "#1 command",
            format!("{} ({})", top.name, thousands(top.count)),
        ));
    }
    if let Some(p) = &report.personality {
        rows.push(("Personality", p.title.clone()));
    }
    if let Some(time) = &report.time {
        rows.push(("Rhythm", time.rhythm.title.to_string()));
        rows.push((
            "Peak month",
            jiff::civil::date(ctx.year, time.peak_month as i8, 1)
                .strftime("%B")
                .to_string(),
        ));
        rows.push((
            "Longest streak",
            format!(
                "{} day{}",
                time.longest_streak.days,
                if time.longest_streak.days == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        ));
    }

    let mut lines = vec![
        Line::from(gradient(
            &format!("That was your {} in the shell.", ctx.year),
            &ctx.theme.title,
            true,
        )),
        Line::default(),
    ];
    let label_width = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0);
    // Rows appear one after another as the card animates.
    let shown = (rows.len() as f32 * ctx.eased()).ceil() as usize;
    for (label, value) in rows.into_iter().take(shown) {
        let value = truncate(&value, width.saturating_sub(label_width + 2), ctx.glyphs);
        lines.push(Line::from(vec![
            Span::styled(format!("{label:<label_width$}  "), ctx.dim()),
            Span::styled(value, ctx.bold()),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("$ ", ctx.dim()),
        Span::styled("!!", ctx.strong(ctx.theme.accent)),
        Span::styled("   same time next year?", ctx.dim()),
    ]));
    lines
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

/// `3, "file", "files"` → `3 files`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

/// Explanations of anything that was left out or estimated.
pub fn notes(report: &ShellReport, year: i16) -> Vec<String> {
    let q = &report.data_quality;
    let mut notes = Vec::new();
    if q.undated_included > 0 {
        let shells: Vec<_> = report
            .sources
            .iter()
            .filter(|s| !s.has_timestamps && s.commands > 0)
            .map(|s| s.shell.name())
            .collect();
        notes.push(format!(
            "{} no timestamps, so {} toward {}.",
            count(q.undated_included, "command has", "commands have"),
            if q.undated_included == 1 {
                "it counts"
            } else {
                "they all count"
            },
            year
        ));
        notes.extend(
            TIMESTAMP_TIPS
                .iter()
                .filter(|(shell, _)| shells.contains(shell))
                .map(|(_, tip)| tip.to_string()),
        );
    }
    if q.duplicates > 0 {
        notes.push(format!(
            "{} recorded by more than one history (like zsh's and atuin's) and counted once.",
            count(q.duplicates, "command was", "commands were")
        ));
    }
    if q.inferred > 0 {
        notes.push(format!(
            "{} no timestamp and took the time of the command before.",
            count(q.inferred, "command had", "commands had")
        ));
    }
    notes
}

pub(super) fn notes_card(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let bullet = if ctx.glyphs.ascii { "- " } else { "· " };
    notes(report, ctx.year)
        .iter()
        .flat_map(|note| {
            wrap(note, width.saturating_sub(2))
                .into_iter()
                .enumerate()
                .map(|(i, l)| {
                    let prefix = if i == 0 { bullet } else { "  " };
                    Line::styled(format!("{prefix}{l}"), ctx.dim())
                })
                .collect::<Vec<_>>()
        })
        .collect()
}
