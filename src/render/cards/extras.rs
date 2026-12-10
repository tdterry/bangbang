//! The fun extras: habits, pipes and one-liners, oops, and what's new this year.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::rankings::{Names, ranking};
use super::{Ctx, truncate, wrap};
use crate::render::banner::gradient;
use crate::render::theme::along;
use crate::render::thousands;
use crate::stats::Report;

/// Whether each extras card has anything to show.
pub(super) fn has_habits(report: &Report) -> bool {
    report.time.is_some() || report.extras.editors.len() >= 2 || !report.extras.slowest.is_empty()
}

pub(super) fn has_one_liners(report: &Report) -> bool {
    report.extras.longest.is_some() || report.extras.pipes.is_some()
}

pub(super) fn has_oops(report: &Report) -> bool {
    let e = &report.extras;
    !e.typos.is_empty() || e.rage.is_some() || e.failures.is_some()
}

pub(super) fn has_new_this_year(report: &Report) -> bool {
    !report.extras.newcomers.is_empty() || !report.extras.abandoned.is_empty()
}

fn heading(text: &str, ctx: &Ctx) -> Line<'static> {
    Line::styled(text.to_string(), ctx.strong(ctx.theme.accent2))
}

pub(super) fn habits(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(time) = &report.time {
        let weekend = time.weekend_percent;
        let title = match weekend {
            w if w >= 28.6 => "Weekend Warrior",
            w if w >= 10.0 => "Weekend Tinkerer",
            _ => "Weekends Off",
        };
        lines.push(Line::from(gradient(title, &ctx.theme.title, true)));
        // Weekdays and weekends as two parts of one bar.
        let bar_width = width.saturating_sub(2).min(48);
        let weekend_cells =
            ((weekend / 100.0) as f32 * bar_width as f32 * ctx.eased()).round() as usize;
        let weekday_cells =
            ((bar_width as f32 * ctx.eased()).round() as usize).saturating_sub(weekend_cells);
        let fill = ctx.glyphs.bar.to_string();
        lines.push(Line::from(vec![
            Span::styled(
                fill.repeat(weekday_cells),
                Style::new().fg(along(&ctx.theme.ranks, 0.0)),
            ),
            Span::styled(
                fill.repeat(weekend_cells),
                Style::new().fg(along(&ctx.theme.ranks, 1.0)),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:.0}%", 100.0 - weekend),
                ctx.strong(ctx.theme.ranks[0]),
            ),
            Span::styled(" on weekdays", ctx.text()),
            Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
            Span::styled(format!("{weekend:.0}%"), ctx.strong(ctx.theme.ranks[3])),
            Span::styled(" on weekends", ctx.text()),
        ]));
    }

    let editors = &report.extras.editors;
    if editors.len() >= 2 {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(heading("Editor wars", ctx));
        lines.extend(ranking(editors, width, Names::Programs, ctx));
        let (winner, runner_up) = (&editors[0], &editors[1]);
        lines.push(Line::styled(
            editor_verdict(&winner.name, winner.count, &runner_up.name, runner_up.count),
            ctx.dim(),
        ));
    }

    let slowest = &report.extras.slowest;
    if !slowest.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(heading("Longest waits", ctx));
        let name_width = slowest
            .iter()
            .map(|s| s.command.chars().count())
            .max()
            .unwrap_or(0)
            .min(width.saturating_sub(10));
        for slow in slowest {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(
                        "{:<name_width$}  ",
                        truncate(&slow.command, name_width, ctx.glyphs)
                    ),
                    ctx.bold(),
                ),
                Span::styled(duration(slow.seconds), ctx.strong(ctx.theme.cool)),
            ]));
        }
    }
    lines
}

/// One line on who won the editor wars.
fn editor_verdict(winner: &str, wins: usize, runner_up: &str, runs: usize) -> String {
    let ratio = wins as f64 / runs.max(1) as f64;
    if wins == runs {
        format!("A dead heat between {winner} and {runner_up}.")
    } else if ratio < 1.5 {
        format!("{winner} edges out {runner_up}.")
    } else {
        format!("{winner} wins, {ratio:.0} to 1 over {runner_up}.")
    }
}

/// `42s`, `3m 12s`, `2h 5m`.
fn duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match s {
        0..60 => format!("{seconds:.1}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

pub(super) fn one_liners(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(longest) = &report.extras.longest {
        lines.push(heading("Your longest one-liner", ctx));
        // At most three lines of it, typed out as the card animates.
        let shown =
            (longest.command.chars().count() as f32 * ctx.progress.clamp(0.0, 1.0)).ceil() as usize;
        let command: String = longest.command.chars().take(shown).collect();
        let budget = width.saturating_sub(2) * 3;
        let command = truncate(&command, budget, ctx.glyphs);
        let code = Style::new().fg(color_of(ctx)).add_modifier(Modifier::BOLD);
        for (i, chunk) in chunks(&command, width.saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            let prompt = if i == 0 { "$ " } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(prompt, ctx.dim()),
                Span::styled(chunk, code),
            ]));
        }
        lines.push(Line::styled(
            format!(
                "{} characters, {} pipe{}.",
                thousands(longest.length),
                longest.pipes,
                if longest.pipes == 1 { "" } else { "s" }
            ),
            ctx.dim(),
        ));
    }
    if let Some(pipes) = &report.extras.pipes {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            Span::styled(
                thousands(ctx.tween(pipes.pipelines)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" commands with a pipe", ctx.text()),
            Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
            Span::styled("up to ", ctx.text()),
            Span::styled(pipes.most.to_string(), ctx.strong(ctx.theme.cool)),
            Span::styled(" in one", ctx.text()),
        ]));
        if !pipes.into.is_empty() {
            lines.push(Line::default());
            lines.push(heading("What you pipe into", ctx));
            lines.extend(ranking(&pipes.into, width, Names::Programs, ctx));
        }
    }
    lines
}

fn color_of(ctx: &Ctx) -> ratatui::style::Color {
    along(&ctx.theme.title, 0.5)
}

/// Cuts `text` into pieces of `width` characters.
fn chunks(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(width.max(1))
        .map(|c| c.iter().collect())
        .collect()
}

pub(super) fn oops(report: &Report, _width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let e = &report.extras;
    let mut lines = Vec::new();
    let gap = |lines: &mut Vec<Line<'static>>| {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
    };
    if !e.typos.is_empty() {
        lines.push(heading("Fat fingers", ctx));
        let typed_width = e
            .typos
            .iter()
            .map(|t| t.typed.chars().count())
            .max()
            .unwrap_or(0);
        let meant_width = e
            .typos
            .iter()
            .map(|t| t.meant.chars().count())
            .max()
            .unwrap_or(0);
        for typo in &e.typos {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{:<typed_width$}", typo.typed),
                    ctx.strong(ctx.theme.accent),
                ),
                Span::styled(format!(" {} ", ctx.glyphs.arrow), ctx.dim()),
                Span::styled(format!("{:<meant_width$}", typo.meant), ctx.bold()),
                Span::styled(
                    format!(
                        "  {} time{}",
                        typo.count,
                        if typo.count == 1 { "" } else { "s" }
                    ),
                    ctx.dim(),
                ),
            ]));
        }
    }
    if let Some(rage) = &e.rage {
        gap(&mut lines);
        lines.push(heading("Rage meter", ctx));
        lines.push(Line::from(vec![
            Span::styled("You ran ", ctx.text()),
            Span::styled(rage.longest_command.clone(), ctx.bold()),
            Span::styled(" ", ctx.text()),
            Span::styled(
                format!("{} times", rage.longest_times),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" in a row. It'll work this time.", ctx.text()),
        ]));
        lines.push(Line::styled(
            format!(
                "{} burst{} of the same command within a minute.",
                rage.bursts,
                if rage.bursts == 1 { "" } else { "s" }
            ),
            ctx.dim(),
        ));
    }
    if let Some(failures) = &e.failures {
        gap(&mut lines);
        lines.push(heading("Exit codes", ctx));
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:.1}%", failures.percent),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(
                format!(" of {} commands failed.", thousands(failures.known)),
                ctx.text(),
            ),
        ]));
        if let Some(worst) = failures.most_failed.first() {
            lines.push(Line::styled(
                format!(
                    "Most failures: {} ({}, {:.0}% of its runs).",
                    worst.name, worst.count, worst.percent
                ),
                ctx.dim(),
            ));
        }
    }
    lines
}

pub(super) fn new_this_year(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let e = &report.extras;
    let mut lines = Vec::new();
    if !e.newcomers.is_empty() {
        lines.push(heading("New in your toolbox", ctx));
        let name_width = e
            .newcomers
            .iter()
            .map(|n| n.name.chars().count())
            .max()
            .unwrap_or(0)
            .min(width / 2);
        for (i, new) in e.newcomers.iter().enumerate() {
            let t = i as f32 / e.newcomers.len().max(2).saturating_sub(1) as f32;
            let mut spans = vec![
                Span::styled("+ ", Style::new().fg(along(&ctx.theme.ranks, t))),
                Span::styled(
                    format!(
                        "{:<name_width$}  ",
                        truncate(&new.name, name_width, ctx.glyphs)
                    ),
                    ctx.bold(),
                ),
                Span::styled(
                    format!("{} runs", thousands(ctx.tween(new.count))),
                    ctx.text(),
                ),
            ];
            if let Some(date) = new.first_used {
                spans.push(Span::styled(
                    format!(", since {}", date.strftime("%b %-d")),
                    ctx.dim(),
                ));
            }
            lines.push(Line::from(spans));
        }
    }
    if !e.abandoned.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(heading("Left behind", ctx));
        let names: Vec<String> = e
            .abandoned
            .iter()
            .map(|a| format!("{} ({})", a.name, thousands(a.count)))
            .collect();
        lines.extend(
            wrap(&names.join(", "), width)
                .into_iter()
                .map(|l| Line::styled(l, ctx.text())),
        );
        lines.push(Line::styled(
            format!("Used last year, not once in {}.", report.year),
            ctx.dim(),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_verdicts() {
        assert_eq!(
            editor_verdict("nano", 1, "vim", 1),
            "A dead heat between nano and vim."
        );
        assert_eq!(editor_verdict("vim", 12, "code", 10), "vim edges out code.");
        assert_eq!(
            editor_verdict("vi", 167, "code", 1),
            "vi wins, 167 to 1 over code."
        );
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(4.25), "4.2s");
        assert_eq!(duration(192.0), "3m 12s");
        assert_eq!(duration(7500.0), "2h 5m");
    }

    #[test]
    fn chunks_by_characters() {
        assert_eq!(chunks("abcdefg", 3), ["abc", "def", "g"]);
    }
}
