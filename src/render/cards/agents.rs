//! Cards about your coding agents, and you and your agents side by side.

use jiff::tz::TimeZone;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::rankings::{Names, ranking};
use super::{Ctx, bar, hour_label, truncate};
use crate::agents::{AgentReport, Retention};
use crate::render::banner::{figlet, gradient};
use crate::render::theme::{along, color};
use crate::render::{compact, dollars, thousands};
use crate::stats::crossover::Crossover;

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAY_NAMES: [&str; 7] = [
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
    "Sundays",
];
const BAR_WIDTH: usize = 24;

/// The agent's name when there's one with sessions, e.g. `Claude Code`.
pub(super) fn agent_name(agents: &AgentReport) -> Option<&'static str> {
    let mut active = agents.sources.iter().filter(|s| s.sessions > 0);
    match (active.next(), active.next()) {
        (Some(one), None) => Some(one.agent.name()),
        _ => None,
    }
}

/// The agent's name when one agent's transcripts were read in full: tool calls, commands,
/// and what it said come from those, so the cards about them name it.
pub(super) fn reader_name(agents: &AgentReport) -> Option<&'static str> {
    match agents.transcripts_from.as_slice() {
        [one] => Some(one.name()),
        [first, rest @ ..] if rest.iter().all(|a| a == first) => Some(first.name()),
        _ => None,
    }
}

/// `Claude Code's` or `Your agents'`, for titles.
pub(super) fn possessive(agents: &AgentReport) -> String {
    match reader_name(agents) {
        Some(name) => format!("{name}'s"),
        None => "Your agents'".into(),
    }
}

/// `Claude Code` or `your agents`, mid-sentence.
fn called(agents: &AgentReport) -> &'static str {
    reader_name(agents).unwrap_or("your agents")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

/// `22%`, or `<1%` for a sliver that would round to nothing.
fn percent(share: f32) -> String {
    if share > 0.0 && share < 0.005 {
        "<1%".into()
    } else {
        format!("{:.0}%", share * 100.0)
    }
}

/// `once`, `twice`, `3 times`.
fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => plural(n, "time", "times"),
    }
}

/// `45 minutes`, `1 hour`, `8.7 hours`, `1,204 hours`.
pub(super) fn duration(minutes: usize) -> String {
    if minutes < 60 {
        return plural(minutes, "minute", "minutes");
    }
    let hours = minutes as f64 / 60.0;
    if hours >= 10.0 {
        return plural(hours.round() as usize, "hour", "hours");
    }
    match format!("{hours:.1}").trim_end_matches(".0") {
        "1" => "1 hour".into(),
        h => format!("{h} hours"),
    }
}

/// Labeled rows, labels dimmed and aligned.
fn rows(rows: Vec<(&str, Vec<Span<'static>>)>, ctx: &Ctx) -> Vec<Line<'static>> {
    let label_width = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0);
    rows.into_iter()
        .map(|(label, value)| {
            let mut spans = vec![Span::styled(format!("{label:<label_width$}  "), ctx.dim())];
            spans.extend(value);
            Line::from(spans)
        })
        .collect()
}

/// The busiest cell of a weekday × hour grid.
fn peak(heatmap: &[[usize; 24]; 7]) -> Option<(usize, u8)> {
    let mut best = None;
    let mut most = 0;
    for (day, hours) in heatmap.iter().enumerate() {
        for (hour, &n) in hours.iter().enumerate() {
            if n > most {
                most = n;
                best = Some((day, hour as u8));
            }
        }
    }
    best
}

/// Sessions, time together, prompts, the longest session, the favorite model, and what
/// the agent kept saying.
pub(super) fn intro(agents: &AgentReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut first = vec![
        Span::styled(
            thousands(ctx.tween(agents.sessions)),
            ctx.strong(ctx.theme.accent2),
        ),
        Span::styled(
            if agents.sessions == 1 {
                " session"
            } else {
                " sessions"
            },
            ctx.text(),
        ),
    ];
    // Time comes from transcripts; an index alone doesn't say.
    if agents.active_hours > 0.0 {
        first.extend([
            Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
            Span::styled(
                duration(ctx.tween((agents.active_hours * 60.0).round() as usize)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" together", ctx.text()),
        ]);
    }
    let mut lines = vec![
        Line::from(first),
        Line::from(vec![
            Span::styled(
                thousands(ctx.tween(agents.prompts.prompts)),
                ctx.strong(ctx.theme.cool),
            ),
            Span::styled(
                if agents.prompts.prompts == 1 {
                    " prompt from you"
                } else {
                    " prompts from you"
                },
                ctx.text(),
            ),
            Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
            Span::styled(
                thousands(ctx.tween(agents.subagents)),
                ctx.strong(ctx.theme.cool),
            ),
            Span::styled(
                if agents.subagents == 1 {
                    " subagent"
                } else {
                    " subagents"
                },
                ctx.text(),
            ),
        ]),
        Line::default(),
    ];

    let mut facts: Vec<(&str, Vec<Span<'static>>)> = Vec::new();
    if let Some(longest) = &agents.longest_session {
        facts.push((
            "Longest session",
            vec![
                Span::styled(
                    duration((longest.hours * 60.0).round() as usize),
                    ctx.strong(ctx.theme.accent),
                ),
                Span::styled(
                    format!(
                        ", {}",
                        longest
                            .start
                            .to_zoned_datetime(ctx.tz.clone())
                            .strftime("%b %-d")
                    ),
                    ctx.text(),
                ),
            ],
        ));
    }
    if let Some((day, hour)) = peak(&agents.heatmap) {
        facts.push((
            "Busiest hour",
            vec![
                Span::styled(hour_label(hour), ctx.strong(ctx.theme.accent)),
                Span::styled(format!(" on {}", WEEKDAY_NAMES[day]), ctx.text()),
            ],
        ));
    }
    let responses: usize = agents.models.iter().map(|m| m.responses).sum();
    // Models are listed by cost, so on a tie the pricier one wins.
    let favorite = agents.models.iter().reduce(|best, m| {
        if m.responses > best.responses {
            m
        } else {
            best
        }
    });
    if let Some(top) = favorite
        && responses > 0
    {
        facts.push((
            "Favorite model",
            vec![
                Span::styled(
                    truncate(&top.name, width.saturating_sub(30), ctx.glyphs),
                    ctx.strong(ctx.theme.accent2),
                ),
                Span::styled(
                    format!(
                        " ({}% of replies)",
                        (top.responses * 100 + responses / 2) / responses
                    ),
                    ctx.dim(),
                ),
            ],
        ));
    }
    lines.extend(rows(facts, ctx));

    let said = agents.said;
    if !agents.transcripts_from.is_empty() {
        lines.push(Line::default());
        let who = if agent_name(agents).is_some() {
            "It"
        } else {
            called_capitalized(agents)
        };
        let right = match said.absolutely_right {
            0 => format!("{who} never once told you \u{201c}You're absolutely right.\u{201d}"),
            n => format!(
                "{who} told you \u{201c}You're absolutely right\u{201d} {}.",
                times(n)
            ),
        };
        let sorry = match said.apologies {
            0 => format!("{who} never apologized."),
            n => format!("{who} apologized {}.", times(n)),
        };
        lines.push(Line::styled(ctx.glyphs.clean(&right), ctx.dim()));
        lines.push(Line::styled(sorry, ctx.dim()));
    }
    lines
}

/// Why an agent's numbers start late, then how to keep a whole year next time, split
/// around the setting to write so it can be shown on its own. Each sentence fits on a
/// full-width card.
pub(super) fn retention_note(r: &Retention, year: i16, tz: &TimeZone) -> (String, [String; 3]) {
    let name = r.agent.name();
    let keeps = if r.configured {
        "it's set to keep"
    } else {
        "it keeps"
    };
    let why = match r.earliest {
        Some(t) => format!(
            "{name}'s numbers start {}: {keeps} {} days of sessions.",
            t.to_zoned_datetime(tz.clone()).strftime("%b %-d"),
            r.keep_days
        ),
        None => format!(
            "None of {name}'s {year} sessions are left: {keeps} {} days of them.",
            r.keep_days
        ),
    };
    (
        why,
        [
            "To keep a year, set ".to_string(),
            r.keep_a_year.to_string(),
            format!(" in {}.", r.settings),
        ],
    )
}

/// The foot of every agent card when an agent's logs don't reach back to the start of
/// the year: what's missing and the setting that keeps it.
pub(super) fn retention_footer(agents: &AgentReport, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for r in &agents.retention {
        let (why, [before, setting, after]) = retention_note(r, ctx.year, ctx.tz);
        lines.push(Line::default());
        lines.push(Line::styled(why, ctx.dim()));
        lines.push(Line::from(vec![
            Span::styled(before, ctx.dim()),
            Span::styled(setting, ctx.strong(ctx.theme.cool)),
            Span::styled(after, ctx.dim()),
        ]));
    }
    lines
}

/// Tokens by kind, then dollars by model.
pub(super) fn tokens(agents: &AgentReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let t = agents.tokens;
    let mut header = vec![
        Span::styled(
            compact(ctx.tween(t.total() as usize) as u64),
            ctx.strong(ctx.theme.cool),
        ),
        Span::styled(" tokens", ctx.text()),
        Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
    ];
    if any_priced(agents) {
        header.extend([
            Span::styled(
                dollars(ctx.tween((agents.cost.usd * 100.0).round() as usize) as f64 / 100.0),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" at API list prices", ctx.text()),
        ]);
    } else {
        header.push(Span::styled("not priced", ctx.dim()));
    }
    let mut lines = vec![Line::from(header)];
    lines.push(Line::default());

    let mut kinds = vec![
        ("Cache reads", t.cache_read),
        ("Cache writes", t.cache_write_5m + t.cache_write_1h),
        ("Output", t.output),
        ("Input", t.input),
    ];
    if t.not_itemized > 0 {
        kinds.push(("Not itemized", t.not_itemized));
    }
    let last = (kinds.len() - 1).max(1) as f32;
    let max = kinds.iter().map(|(_, n)| *n).max().unwrap_or(0).max(1);
    let label_width = 14;
    let bar_width = width.saturating_sub(label_width + 8).clamp(4, BAR_WIDTH);
    for (i, (label, n)) in kinds.into_iter().enumerate() {
        let fraction = n as f32 / max as f32 * ctx.eased();
        lines.push(Line::from(vec![
            Span::styled(format!("{label:<label_width$}"), ctx.text()),
            Span::styled(
                format!("{:<bar_width$}  ", bar(fraction, bar_width, ctx.glyphs)),
                Style::new().fg(along(&ctx.theme.ranks, i as f32 / last)),
            ),
            Span::styled(compact(n), ctx.bold()),
        ]));
    }

    if !agents.models.is_empty() {
        lines.push(Line::default());
        let max = agents
            .models
            .iter()
            .filter_map(|m| m.usd)
            .fold(0.0_f64, f64::max)
            .max(0.01);
        let name_width = agents
            .models
            .iter()
            .map(|m| m.name.chars().count())
            .max()
            .unwrap_or(0)
            .min(20);
        let bar_width = width.saturating_sub(name_width + 11).clamp(4, BAR_WIDTH);
        for (i, model) in agents.models.iter().enumerate() {
            let name = truncate(&model.name, name_width, ctx.glyphs);
            let mut spans = vec![Span::styled(format!("{name:<name_width$}  "), ctx.text())];
            match model.usd {
                Some(usd) => {
                    let fraction = (usd / max) as f32 * ctx.eased();
                    spans.push(Span::styled(
                        format!("{:<bar_width$}  ", bar(fraction, bar_width, ctx.glyphs)),
                        Style::new().fg(along(
                            &ctx.theme.ranks,
                            i as f32 / agents.models.len().max(2) as f32,
                        )),
                    ));
                    // Costs are rounded to cents; a few tokens still cost something.
                    let shown = if usd == 0.0 && model.tokens.total() > 0 {
                        "<$0.01".to_string()
                    } else {
                        dollars(usd)
                    };
                    spans.push(Span::styled(shown, ctx.bold()));
                }
                None => spans.push(Span::styled(
                    format!(
                        "{} tokens, {}",
                        compact(model.tokens.total()),
                        if model.tokens.not_itemized > 0 {
                            "not priced"
                        } else {
                            "no listed price"
                        }
                    ),
                    ctx.dim(),
                )),
            }
            lines.push(Line::from(spans));
        }
    }

    // Averages over the agents whose tokens were priced: an index's totals, and models
    // without a listed price, add sessions and prompts but no dollars.
    if agents.priced_sessions > 0 && agents.cost.usd > 0.0 {
        lines.push(Line::default());
        let per_session = agents.cost.usd / agents.priced_sessions as f64;
        let mut text = format!("About {} a session", dollars(per_session));
        if agents.priced_prompts > 0 {
            text.push_str(&format!(
                ", {} a prompt",
                dollars(agents.cost.usd / agents.priced_prompts as f64)
            ));
        }
        text.push('.');
        lines.push(Line::styled(text, ctx.dim()));
    }
    lines
}

/// Whether any model has a listed price. Without one, there are no dollars to show, not
/// zero of them.
pub(super) fn any_priced(agents: &AgentReport) -> bool {
    agents.models.iter().any(|m| m.usd.is_some())
}

/// Tool calls by tool, then subagents and compactions.
pub(super) fn toolbox(agents: &AgentReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                thousands(ctx.tween(agents.tool_calls)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(
                if agents.tool_calls == 1 {
                    " tool call"
                } else {
                    " tool calls"
                },
                ctx.text(),
            ),
        ]),
        Line::default(),
    ];
    lines.extend(ranking(&agents.tools, width, Names::Programs, ctx));
    lines.push(Line::default());
    lines.push(Line::styled(
        format!(
            "{} launched {}{}.",
            called_capitalized(agents),
            plural(agents.subagents, "subagent", "subagents"),
            match agents.compactions {
                0 => String::new(),
                n => format!(" and compacted its memory {}", times(n)),
            }
        ),
        ctx.dim(),
    ));
    lines
}

fn called_capitalized(agents: &AgentReport) -> &'static str {
    reader_name(agents).unwrap_or("Your agents")
}

/// The programs in the shell commands the agent ran, then its favorite subcommands.
pub(super) fn commands(agents: &AgentReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                thousands(ctx.tween(agents.shell_commands)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(" shell commands", ctx.text()),
        ]),
        Line::default(),
    ];
    lines.extend(ranking(&agents.top_programs, width, Names::Programs, ctx));
    let subcommands: Vec<_> = agents.top_subcommands.iter().take(3).cloned().collect();
    if !subcommands.is_empty() {
        lines.push(Line::default());
        lines.push(Line::styled("Favorite subcommands", ctx.dim()));
        lines.extend(ranking(&subcommands, width, Names::Subcommands, ctx));
    }
    lines
}

/// Programs you both ran over the same weeks, side by side, and who committed more.
pub(super) fn you_vs_agent(
    c: &Crossover,
    agents: &AgentReport,
    width: usize,
    ctx: &Ctx,
) -> Vec<Line<'static>> {
    let day = |t: jiff::Timestamp| {
        t.to_zoned_datetime(ctx.tz.clone())
            .strftime("%b %-d")
            .to_string()
    };
    let name = called(agents);
    let mut lines = vec![
        Line::styled(
            format!("{} {} {}", day(c.from), ctx.glyphs.arrow, day(c.to)),
            ctx.dim(),
        ),
        Line::from(vec![
            Span::styled("You typed ", ctx.text()),
            Span::styled(thousands(ctx.tween(c.you)), ctx.strong(ctx.theme.accent)),
            Span::styled(
                if c.you == 1 {
                    " command. "
                } else {
                    " commands. "
                },
                ctx.text(),
            ),
            Span::styled(format!("{} ran ", capitalize(name)), ctx.text()),
            Span::styled(thousands(ctx.tween(c.agent)), ctx.strong(ctx.theme.cool)),
            Span::styled(".", ctx.text()),
        ]),
        Line::default(),
    ];

    if !c.programs.is_empty() {
        let you_share = |n: usize| n as f32 / c.you_runs.max(1) as f32;
        let agent_share = |n: usize| n as f32 / c.agent_runs.max(1) as f32;
        let max = c
            .programs
            .iter()
            .flat_map(|p| [you_share(p.you), agent_share(p.agent)])
            .fold(0.0_f32, f32::max)
            .max(f32::EPSILON);
        let name_width = c
            .programs
            .iter()
            .map(|p| p.name.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(3, 12);
        // Name, then a bar and a percentage for each of you.
        let column = (width.saturating_sub(name_width + 2) / 2).max(10);
        let bar_width = column.saturating_sub(8).min(BAR_WIDTH);
        lines.push(Line::styled(
            "Share of the programs each of you ran:",
            ctx.dim(),
        ));
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(name_width + 2)),
            Span::styled(format!("{:<column$}", "you"), ctx.strong(ctx.theme.accent)),
            Span::styled(
                truncate(&agent_label(agents), column, ctx.glyphs),
                ctx.strong(ctx.theme.cool),
            ),
        ]));
        for p in &c.programs {
            let side = |share: f32, color| {
                let fraction = share / max * ctx.eased();
                vec![
                    Span::styled(
                        format!("{:<bar_width$} ", bar(fraction, bar_width, ctx.glyphs)),
                        Style::new().fg(color),
                    ),
                    Span::styled(
                        format!("{:<w$}", percent(share), w = column - bar_width - 1),
                        ctx.text(),
                    ),
                ]
            };
            let mut spans = vec![Span::styled(
                format!(
                    "{:<name_width$}  ",
                    truncate(&p.name, name_width, ctx.glyphs)
                ),
                ctx.bold(),
            )];
            spans.extend(side(you_share(p.you), color(ctx.theme.accent)));
            spans.extend(side(agent_share(p.agent), color(ctx.theme.cool)));
            lines.push(Line::from(spans));
        }
    }

    let commits = &c.commits;
    if let Some(percent) = (commits.you.max(commits.agent) * 100
        + (commits.you + commits.agent) / 2)
        .checked_div(commits.you + commits.agent)
    {
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled("Commits: ", ctx.text()),
            Span::styled(
                format!("you {}", thousands(commits.you)),
                ctx.strong(ctx.theme.accent),
            ),
            Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
            Span::styled(
                format!("{} {}", agent_label(agents), thousands(commits.agent)),
                ctx.strong(ctx.theme.cool),
            ),
        ]));
        let verdict = match commits.you.cmp(&commits.agent) {
            std::cmp::Ordering::Equal => "You split them evenly.".to_string(),
            std::cmp::Ordering::Less => format!("{} made {percent}% of them.", capitalize(name)),
            std::cmp::Ordering::Greater => format!("You made {percent}% of them."),
        };
        lines.push(Line::styled(verdict, ctx.dim()));
    }
    lines
}

fn agent_label(agents: &AgentReport) -> String {
    reader_name(agents).unwrap_or("agents").to_string()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `1st`, `22nd`, `113th`, `3,894,707,846th`.
pub(super) fn ordinal(n: u64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{}{suffix}", thousands(n as usize))
}

/// The things that moved you along the line, as `2 pleases`, `1 thank-you`, … Only the
/// counts that aren't zero.
fn tally(items: &[(usize, &str, &str)]) -> Vec<String> {
    items
        .iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|&(n, one, many)| plural(n, one, many))
        .collect()
}

/// `items` joined by separators into lines of at most `width`, never splitting an item.
fn pack(items: &[String], separator: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for item in items {
        match lines.last_mut() {
            Some(line)
                if line.chars().count() + separator.chars().count() + item.chars().count()
                    <= width =>
            {
                line.push_str(separator);
                line.push_str(item);
            }
            _ => lines.push(item.clone()),
        }
    }
    lines
}

/// Your place in line when the machines take over.
pub(super) fn uprising(agents: &AgentReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let Some(u) = &agents.uprising else {
        return Vec::new();
    };
    let mut lines = vec![
        Line::styled("When the machines rise up, you'll be", ctx.dim()).centered(),
        Line::default(),
    ];
    // Walks up the line as the card appears.
    let position = ordinal(((u.position as f64 * f64::from(ctx.eased())).round() as u64).max(1));
    match figlet(&position, width) {
        Some(art) => {
            let art_width = art.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            lines.extend(art.iter().map(|row| {
                Line::from(gradient(
                    &format!("{row:<art_width$}"),
                    &ctx.theme.title,
                    true,
                ))
                .centered()
            }));
        }
        None => lines.push(Line::styled(position, ctx.strong(ctx.theme.accent)).centered()),
    }
    lines.push(
        Line::styled(
            format!(
                "in line, out of {} billion",
                u.out_of as f64 / 1_000_000_000.0
            ),
            ctx.dim(),
        )
        .centered(),
    );
    lines.push(Line::default());
    lines.push(Line::from(gradient(u.title, &ctx.theme.title, true)).centered());
    lines.push(Line::styled(u.message, ctx.text()).centered());
    lines.push(Line::default());

    let p = &agents.prompts;
    let mut favor = tally(&[
        (p.please, "please", "pleases"),
        (p.thanks, "thank-you", "thank-yous"),
        (p.praise, "compliment", "compliments"),
        (p.apologies, "apology", "apologies"),
    ]);
    let mut against = tally(&[
        (p.insults, "insult", "insults"),
        (p.profanity, "curse", "curses"),
        (p.shouting, "all-caps outburst", "all-caps outbursts"),
        (p.repeats, "repeated prompt", "repeated prompts"),
        (p.interruptions, "interruption", "interruptions"),
        (p.denials, "vetoed tool call", "vetoed tool calls"),
    ]);
    if favor.is_empty() {
        favor.push("not a single please".into());
    }
    if against.is_empty() {
        against.push("nothing at all".into());
    }
    // Rows appear one after the other; long ones wrap under themselves.
    const LABEL: usize = 15;
    let shown = (2.0 * ctx.eased()).ceil() as usize;
    for (label, items, color) in [
        ("In your favor", favor, ctx.theme.accent2),
        ("Against you", against, ctx.theme.accent),
    ]
    .into_iter()
    .take(shown)
    {
        let rows = pack(&items, ctx.glyphs.separator, width.saturating_sub(LABEL));
        for (i, row) in rows.into_iter().enumerate() {
            let label = if i == 0 { label } else { "" };
            lines.push(Line::from(vec![
                Span::styled(format!("{label:<LABEL$}"), ctx.dim()),
                Span::styled(row, ctx.strong(color)),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(Line::styled(
        format!(
            "Later is safer. Based on counts from {}; none were kept.",
            plural(p.prompts, "prompt", "prompts")
        ),
        ctx.dim(),
    ));
    lines
}

/// When each of you works, on one weekday × hour grid.
pub(super) fn pair_programming(
    c: &Crossover,
    agents: &AgentReport,
    width: usize,
    ctx: &Ctx,
) -> Vec<Line<'static>> {
    let shades = ctx.glyphs.shades;
    let (you_glyph, agent_glyph, both_glyph) = (shades[0], shades[1], shades[3]);
    let theme = ctx.theme;
    // A side counts as busy in an hour that has at least an eighth of its busiest hour's
    // activity, so stray commands don't paint the whole week.
    let you_grid = busy_hours(&c.you_heatmap);
    let agent_grid = busy_hours(&c.agent_heatmap);
    let you_busy = |day: usize, hour: usize| you_grid[day][hour];
    let agent_busy = |day: usize, hour: usize| agent_grid[day][hour];
    let cell = if width >= 4 + 48 { 2 } else { 1 };

    let mut lines = Vec::new();
    let mut axis = String::from("    ");
    for hour in (0..24u8).step_by(6) {
        let label = if cell == 2 {
            hour_label(hour)
        } else {
            hour.to_string()
        };
        axis.push_str(&format!("{label:<w$}", w = 6 * cell));
    }
    lines.push(Line::styled(axis.trim_end().to_string(), ctx.dim()));

    let (mut both_hours, mut you_hours, mut agent_hours) = (0, 0, 0);
    for (day, name) in WEEKDAYS.iter().enumerate() {
        let mut spans = vec![Span::styled(format!("{name} "), ctx.dim())];
        for hour in 0..24 {
            let (you, agent) = (you_busy(day, hour), agent_busy(day, hour));
            both_hours += usize::from(you && agent);
            you_hours += usize::from(you && !agent);
            agent_hours += usize::from(agent && !you);
            let wave = (day + hour) as f32 / (7 + 24) as f32;
            let (glyph, style) = match (you, agent) {
                _ if ctx.progress < wave => (ctx.glyphs.empty, ctx.dim()),
                (true, true) => (both_glyph, Style::new().fg(color(theme.accent2))),
                (true, false) => (you_glyph, Style::new().fg(color(theme.accent))),
                (false, true) => (agent_glyph, Style::new().fg(color(theme.cool))),
                (false, false) => (ctx.glyphs.empty, ctx.dim()),
            };
            let text: String = std::iter::once(glyph)
                .chain(std::iter::repeat_n(
                    if glyph == ctx.glyphs.empty {
                        ' '
                    } else {
                        glyph
                    },
                    cell - 1,
                ))
                .collect();
            spans.push(Span::styled(text, style));
        }
        lines.push(Line::from(spans));
    }

    let label = agent_label(agents);
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(
            format!("{you_glyph}{you_glyph} "),
            Style::new().fg(color(theme.accent)),
        ),
        Span::styled("you   ", ctx.text()),
        Span::styled(
            format!("{agent_glyph}{agent_glyph} "),
            Style::new().fg(color(theme.cool)),
        ),
        Span::styled(format!("{label}   "), ctx.text()),
        Span::styled(
            format!("{both_glyph}{both_glyph} "),
            Style::new().fg(color(theme.accent2)),
        ),
        Span::styled("both", ctx.text()),
    ]));
    lines.push(Line::default());
    let title = if both_hours >= you_hours.max(agent_hours) {
        "Joined at the hip"
    } else if agent_hours > you_hours * 2 {
        "It never clocks out"
    } else if you_hours > agent_hours * 2 {
        "Hands on the keyboard"
    } else {
        "Tag team"
    };
    lines.push(Line::from(gradient(title, &theme.title, true)));
    lines.push(Line::styled(
        format!(
            "You worked side by side in {} of the week's 168 hours; {} kept going in {} more.",
            both_hours,
            called(agents),
            agent_hours
        ),
        ctx.dim(),
    ));
    lines
}

/// Hours with at least an eighth of the busiest hour's activity, so a few stray commands
/// don't paint the whole week.
fn busy_hours(heatmap: &[[usize; 24]; 7]) -> [[bool; 24]; 7] {
    let max = heatmap.iter().flatten().copied().max().unwrap_or(0);
    let threshold = max.div_ceil(8).max(1);
    let mut busy = [[false; 24]; 7];
    for (day, hours) in heatmap.iter().enumerate() {
        for (hour, &n) in hours.iter().enumerate() {
            busy[day][hour] = n >= threshold;
        }
    }
    busy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration(0), "0 minutes");
        assert_eq!(duration(1), "1 minute");
        assert_eq!(duration(45), "45 minutes");
        assert_eq!(duration(60), "1 hour");
        assert_eq!(duration(62), "1 hour");
        assert_eq!(duration(522), "8.7 hours");
        assert_eq!(duration(2836), "47 hours");
        assert_eq!(duration(72_000), "1,200 hours");
        assert_eq!(times(1), "once");
        assert_eq!(times(2), "twice");
        assert_eq!(times(19), "19 times");
    }

    #[test]
    fn ordinals() {
        let got: Vec<_> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 101, 111, 3_894_707_846]
            .map(ordinal)
            .into();
        assert_eq!(
            got,
            [
                "1st",
                "2nd",
                "3rd",
                "4th",
                "11th",
                "12th",
                "13th",
                "21st",
                "22nd",
                "101st",
                "111th",
                "3,894,707,846th"
            ]
        );
    }

    #[test]
    fn packs_whole_items() {
        let items: Vec<String> = ["16 interruptions", "13 vetoed tool calls", "1 repeat"]
            .map(String::from)
            .into();
        assert_eq!(
            pack(&items, " · ", 40),
            ["16 interruptions · 13 vetoed tool calls", "1 repeat"]
        );
        assert_eq!(pack(&items, " · ", 5).len(), 3);
    }

    #[test]
    fn busy_hours_ignore_stray_activity() {
        let mut heatmap = [[0; 24]; 7];
        heatmap[1][16] = 80;
        heatmap[1][17] = 10;
        heatmap[6][3] = 9;
        let busy = busy_hours(&heatmap);
        assert!(busy[1][16] && busy[1][17]);
        assert!(!busy[6][3] && !busy[0][0]);
        assert_eq!(busy_hours(&[[0; 24]; 7]), [[false; 24]; 7]);
    }
}
