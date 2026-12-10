//! Cards that rank things: your #1 command, top commands and subcommands, directories.

use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use super::{Ctx, bar, truncate, truncate_left};
use crate::render::banner::{figlet, gradient};
use crate::render::theme::along;
use crate::render::thousands;
use crate::stats::{Ranked, Report, category_of};

const BAR_WIDTH: usize = 24;
const NAME_WIDTH: usize = 22;
const PATH_WIDTH: usize = 32;

/// How a ranking's names are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Names {
    Programs,
    /// `git status`: percentages are of the program (`57% of git`).
    Subcommands,
    /// Long paths are cut from the left so the end stays visible.
    Paths,
}

/// A ranked list with bars scaled to the top entry.
pub(super) fn ranking(
    items: &[Ranked],
    width: usize,
    names: Names,
    ctx: &Ctx,
) -> Vec<Line<'static>> {
    let Some(max) = items.iter().map(|r| r.count).max() else {
        return Vec::new();
    };
    let name_cap = if names == Names::Paths {
        PATH_WIDTH
    } else {
        NAME_WIDTH
    };
    let name_width = items
        .iter()
        .map(|r| ctx.glyphs.clean(&r.name).chars().count())
        .max()
        .unwrap_or(0)
        .min(name_cap);
    let count_width = items
        .iter()
        .map(|r| thousands(r.count).len())
        .max()
        .unwrap_or(1);
    let rank_width = items.len().to_string().len();
    // Rank, name, count, and percent take the rest; bars shrink on narrow cards.
    let fixed = rank_width + 1 + name_width + 2 + 2 + count_width + 8;
    let bar_width = width.saturating_sub(fixed).clamp(4, BAR_WIDTH);

    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let t = if items.len() > 1 {
                i as f32 / (items.len() - 1) as f32
            } else {
                0.0
            };
            let name = match names {
                Names::Paths => truncate_left(&item.name, name_width, ctx.glyphs),
                _ => truncate(&item.name, name_width, ctx.glyphs),
            };
            let of = match item.name.split_once(' ') {
                Some((program, _)) if names == Names::Subcommands => format!(" of {program}"),
                _ => String::new(),
            };
            let fraction = item.count as f32 / max as f32 * ctx.eased();
            Line::from(vec![
                Span::styled(format!("{:>rank_width$} ", i + 1), ctx.dim()),
                Span::styled(format!("{name:<name_width$}  "), ctx.bold()),
                Span::styled(
                    format!("{:<bar_width$}  ", bar(fraction, bar_width, ctx.glyphs)),
                    ratatui::style::Style::new().fg(along(&ctx.theme.ranks, t)),
                ),
                Span::styled(
                    format!("{:>count_width$} ", thousands(ctx.tween(item.count))),
                    ctx.text(),
                ),
                Span::styled(format!("{:>5.1}%{of}", item.percent), ctx.dim()),
            ])
        })
        .collect()
}

pub(super) fn top_commands(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    ranking(&report.top_programs, width, Names::Programs, ctx)
}

pub(super) fn top_subcommands(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    ranking(&report.top_subcommands, width, Names::Subcommands, ctx)
}

pub(super) fn directories(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let dirs = &report.directories;
    let items = if dirs.worked_in.is_empty() {
        &dirs.cd_targets
    } else {
        &dirs.worked_in
    };
    let mut lines = ranking(items, width, Names::Paths, ctx);
    if dirs.parent_jumps > 0 {
        lines.push(Line::default());
        lines.push(Line::styled(
            format!(
                "{} `cd`s in all, {} of them back up with `cd ..`.",
                thousands(dirs.cd_count),
                thousands(dirs.parent_jumps)
            ),
            ctx.dim(),
        ));
    }
    lines
}

/// One-liners for the #1 command card: by program, then by category.
const JOKES: &[(&str, &str)] = &[
    ("git", "Commit to the bit."),
    (
        "kubectl",
        "You and the control plane are on a first-name basis.",
    ),
    (
        "docker",
        "It worked on your machine, so you shipped the machine.",
    ),
    ("cd", "You really get around."),
    ("ls", "Just looking, thanks."),
    ("vim", "And every time, you found the way out."),
    ("nvim", "And every time, you found the way out."),
    ("cargo", "The borrow checker sends its regards."),
    ("npm", "node_modules grew another inch."),
    ("yarn", "node_modules grew another inch."),
    ("pnpm", "node_modules grew another inch, efficiently."),
    ("make", "Some things never go out of style."),
    ("python", "Batteries included, opinions extra."),
    ("python3", "Batteries included, opinions extra."),
    ("go", "go build, go test, go home."),
    ("ssh", "Home is wherever your keys are."),
    ("curl", "You speak fluent HTTP."),
    ("grep", "If it's in there, you found it."),
    ("terraform", "Infrastructure as code, drift as a lifestyle."),
    ("brew", "Freshly brewed, every time."),
    ("clear", "A clean slate, again and again."),
    ("exit", "You always knew when to leave."),
];

const CATEGORY_JOKES: &[(&str, &str)] = &[
    (
        "containers",
        "You and the control plane are on a first-name basis.",
    ),
    ("version control", "Commit to the bit."),
    ("cloud & infra", "Somewhere, a data center knows your name."),
    (
        "editors",
        "Your editor is your home, and your home is the terminal.",
    ),
    ("network", "You speak fluent HTTP."),
    ("text & search", "If it's in there, you found it."),
];

fn joke(program: &str) -> &'static str {
    JOKES
        .iter()
        .find(|(p, _)| *p == program)
        .or_else(|| {
            let category = category_of(program)?;
            CATEGORY_JOKES.iter().find(|(c, _)| *c == category)
        })
        .map_or("Muscle memory, perfected.", |(_, j)| j)
}

pub(super) fn number_one(report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let Some(top) = report.top_programs.first() else {
        return Vec::new();
    };
    let mut lines = vec![
        Line::styled("Your #1 command was", ctx.dim()).centered(),
        Line::default(),
    ];
    let name = ctx.glyphs.clean(&top.name);
    match figlet(&name, width) {
        Some(art) => {
            let art_width = art.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            // Pad every row to the same width so the art stays aligned when centered.
            lines.extend(art.iter().map(|row| {
                Line::from(gradient(
                    &format!("{row:<art_width$}"),
                    &ctx.theme.title,
                    true,
                ))
                .centered()
            }));
        }
        None => lines.push(
            Line::from(gradient(
                &truncate(&name, width, ctx.glyphs),
                &ctx.theme.title,
                true,
            ))
            .centered(),
        ),
    }
    lines.push(Line::default());

    // Phrases joined by separators when they fit on one line, else one per line.
    let mut phrases = vec![
        vec![
            Span::styled(
                thousands(ctx.tween(top.count)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" runs", ctx.text()),
        ],
        vec![
            Span::styled(
                format!("{:.1}%", top.percent),
                ctx.strong(ctx.theme.accent2),
            ),
            Span::styled(" of everything you ran", ctx.text()),
        ],
    ];
    if let Some(time) = &report.time
        && time.active_days > 0
    {
        let per_day = top.count as f32 / time.active_days as f32;
        phrases.push(vec![Span::styled(
            format!("{per_day:.1} a day"),
            ctx.strong(ctx.theme.cool),
        )]);
    }
    let mut joined = Vec::new();
    for (i, phrase) in phrases.iter().enumerate() {
        if i > 0 {
            joined.push(Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()));
        }
        joined.extend(phrase.iter().cloned());
    }
    let joined = Line::from(joined);
    if joined.width() <= width {
        lines.push(joined.centered());
    } else {
        lines.extend(phrases.into_iter().map(|p| Line::from(p).centered()));
    }
    lines.push(Line::default());
    // Typed out as the card animates, padded so the centered line doesn't shift.
    let joke = joke(&top.name);
    let length = joke.chars().count();
    let typed = (length as f32 * ctx.progress.clamp(0.0, 1.0)).ceil() as usize;
    let joke: String = joke.chars().take(typed).collect();
    lines.push(
        Line::styled(
            format!("{joke:<length$}"),
            ctx.text().add_modifier(Modifier::ITALIC),
        )
        .centered(),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jokes_fall_back_by_category_then_default() {
        assert_eq!(joke("git"), "Commit to the bit.");
        assert_eq!(
            joke("kubecontrol"),
            "You and the control plane are on a first-name basis."
        );
        assert_eq!(joke("mystery-tool"), "Muscle memory, perfected.");
    }
}
