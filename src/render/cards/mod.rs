//! The recap as a deck of cards, one idea per card.
//!
//! A card is a pure function from the report, an inner width, and a [`Ctx`] to styled lines.
//! [`draw`] frames those lines in a bordered box. `Ctx::progress` runs from 0 to 1 as a card
//! appears: numbers count up and bars grow with it. Static output always draws at 1.

use jiff::tz::TimeZone;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph, Widget};
use unicode_width::UnicodeWidthStr;

use super::theme::{Glyphs, Theme, color};
use crate::agents::AgentReport;
use crate::stats::crossover::Crossover;
use crate::stats::{Report, ShellReport};

mod agents;
mod extras;
mod rankings;
mod summary;
mod time;

pub use summary::notes;

/// Everything a card needs besides the report.
pub struct Ctx<'a> {
    pub theme: &'a Theme,
    pub glyphs: &'a Glyphs,
    pub tz: &'a TimeZone,
    /// The year being recapped.
    pub year: i16,
    /// How far the card's entrance animation has run, 0.0–1.0.
    pub progress: f32,
}

impl Ctx<'_> {
    /// `progress` with an ease-out curve: fast at first, settling at the end.
    pub fn eased(&self) -> f32 {
        let t = self.progress.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// `n` scaled by the eased progress, so numbers count up as the card appears.
    pub fn tween(&self, n: usize) -> usize {
        (n as f32 * self.eased()).round() as usize
    }

    pub fn dim(&self) -> Style {
        Style::new().fg(color(self.theme.dim))
    }

    pub fn text(&self) -> Style {
        Style::new().fg(color(self.theme.text))
    }

    pub fn bold(&self) -> Style {
        self.text().add_modifier(Modifier::BOLD)
    }

    pub fn strong(&self, rgb: super::theme::Rgb) -> Style {
        Style::new().fg(color(rgb)).add_modifier(Modifier::BOLD)
    }
}

/// One card in the deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    Intro,
    NumberOne,
    TopCommands,
    TopSubcommands,
    WhenYouType,
    YourYear,
    BigDays,
    Habits,
    Pipes,
    Oops,
    NewThisYear,
    AgentIntro,
    Tokens,
    Toolbox,
    AgentCommands,
    YouVsAgent,
    PairProgramming,
    Uprising,
    Personality,
    Outro,
    Notes,
}

/// The cards this report has something to say on, in the order they're shown.
pub fn deck(report: &Report) -> Vec<Card> {
    let mut deck = vec![Card::Intro];
    let shell = report.shell.as_ref().filter(|s| s.totals.commands > 0);
    let agents = report.agents.as_ref().filter(|a| a.sessions > 0);
    if let Some(shell) = shell {
        shell_deck(shell, &mut deck);
    }
    if let Some(agents) = agents {
        deck.push(Card::AgentIntro);
        if agents.tokens.total() > 0 {
            deck.push(Card::Tokens);
        }
        if agents.tool_calls > 0 {
            deck.push(Card::Toolbox);
        }
        if !agents.top_programs.is_empty() {
            deck.push(Card::AgentCommands);
        }
    }
    if report.crossover.is_some() {
        deck.extend([Card::YouVsAgent, Card::PairProgramming]);
    }
    if agents.is_some_and(|a| a.uprising.is_some()) {
        deck.push(Card::Uprising);
    }
    if shell.is_some_and(|s| s.personality.is_some()) {
        deck.push(Card::Personality);
    }
    if shell.is_some() || agents.is_some() {
        deck.push(Card::Outro);
    }
    // Whether there are notes doesn't depend on the time zone they're shown in.
    if !notes(report, &TimeZone::UTC).is_empty() {
        deck.push(Card::Notes);
    }
    deck
}

/// `Claude Code's`, or `Your agents'` with more than one.
fn possessive(report: &Report) -> String {
    report
        .agents
        .as_ref()
        .map_or_else(|| "Your agents'".into(), agents::possessive)
}

/// The shell cards, up to the personality and outro, which come after the agents'.
fn shell_deck(report: &ShellReport, deck: &mut Vec<Card>) {
    if !report.top_programs.is_empty() {
        deck.extend([Card::NumberOne, Card::TopCommands]);
    }
    if !report.top_subcommands.is_empty() {
        deck.push(Card::TopSubcommands);
    }
    if report.time.is_some() {
        deck.extend([Card::WhenYouType, Card::YourYear, Card::BigDays]);
    }
    for (card, has) in [
        (Card::Habits, extras::has_habits as fn(&ShellReport) -> bool),
        (Card::Pipes, extras::has_pipes),
        (Card::Oops, extras::has_oops),
        (Card::NewThisYear, extras::has_new_this_year),
    ] {
        if has(report) {
            deck.push(card);
        }
    }
}

impl Card {
    pub fn title(self, report: &Report) -> String {
        match self {
            Card::Intro => format!("{} at a glance", report.year),
            Card::NumberOne => "Your #1 command".into(),
            Card::TopCommands => "Top commands".into(),
            Card::TopSubcommands => "Top subcommands".into(),
            Card::WhenYouType => "When you type".into(),
            Card::YourYear => "Your year".into(),
            Card::BigDays => "Big days".into(),
            Card::Habits => "Habits".into(),
            Card::Pipes => "Pipes".into(),
            Card::Oops => "Oops".into(),
            Card::NewThisYear => "New this year".into(),
            Card::AgentIntro => match report.agents.as_ref().and_then(agents::agent_name) {
                Some(name) => format!("You and {name}"),
                None => "Your coding agents".into(),
            },
            Card::Tokens => "Tokens & cost".into(),
            Card::Toolbox => format!("{} toolbox", possessive(report)),
            Card::AgentCommands => format!("{} top commands", possessive(report)),
            Card::YouVsAgent => match report.agents.as_ref().and_then(agents::reader_name) {
                Some(name) => format!("You vs. {name}"),
                None => "You vs. your agents".into(),
            },
            Card::PairProgramming => "Pair programming".into(),
            Card::Uprising => "The robot uprising".into(),
            Card::Personality => "Your shell personality".into(),
            Card::Outro => "See you next year".into(),
            Card::Notes => "Notes".into(),
        }
    }

    /// Cards whose numbers come from the agents' logs.
    fn is_about_agents(self) -> bool {
        matches!(
            self,
            Card::AgentIntro
                | Card::Tokens
                | Card::Toolbox
                | Card::AgentCommands
                | Card::YouVsAgent
                | Card::PairProgramming
                | Card::Uprising
        )
    }

    /// The card's content, fitted to `width` columns: anything wider wraps at spaces.
    pub fn lines(self, report: &Report, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
        type ShellCard = fn(&ShellReport, usize, &Ctx) -> Vec<Line<'static>>;
        let shell = |card: ShellCard| {
            report
                .shell
                .as_ref()
                .map(|s| card(s, width, ctx))
                .unwrap_or_default()
        };
        type AgentCard = fn(&AgentReport, usize, &Ctx) -> Vec<Line<'static>>;
        let agent = |card: AgentCard| {
            report
                .agents
                .as_ref()
                .map(|a| card(a, width, ctx))
                .unwrap_or_default()
        };
        type CrossoverCard = fn(&Crossover, &AgentReport, usize, &Ctx) -> Vec<Line<'static>>;
        let crossover = |card: CrossoverCard| match (&report.crossover, &report.agents) {
            (Some(c), Some(a)) => card(c, a, width, ctx),
            _ => Vec::new(),
        };
        let mut lines = match self {
            Card::Intro => summary::intro(report, width, ctx),
            Card::AgentIntro => agent(agents::intro),
            Card::Tokens => agent(agents::tokens),
            Card::Toolbox => agent(agents::toolbox),
            Card::AgentCommands => agent(agents::commands),
            Card::YouVsAgent => crossover(agents::you_vs_agent),
            Card::PairProgramming => crossover(agents::pair_programming),
            Card::Uprising => agent(agents::uprising),
            Card::NumberOne => shell(rankings::number_one),
            Card::TopCommands => shell(rankings::top_commands),
            Card::TopSubcommands => shell(rankings::top_subcommands),
            Card::WhenYouType => shell(time::when_you_type),
            Card::YourYear => shell(time::your_year),
            Card::BigDays => shell(time::big_days),
            Card::Habits => shell(extras::habits),
            Card::Pipes => shell(extras::pipes),
            Card::Oops => shell(extras::oops),
            Card::NewThisYear => shell(extras::new_this_year),
            Card::Personality => shell(summary::personality),
            Card::Outro => summary::outro(report, width, ctx),
            Card::Notes => summary::notes_card(report, width, ctx),
        };
        if self.is_about_agents()
            && !lines.is_empty()
            && let Some(a) = &report.agents
        {
            lines.extend(agents::retention_footer(a, ctx));
        }
        lines
            .into_iter()
            .flat_map(|line| fit(line, width))
            .collect()
    }
}

/// `"s"` unless `n` is 1, for nouns that take one: `format!("{n} command{}", plural_s(n))`.
pub(super) fn plural_s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Wraps a styled line at spaces so no piece is wider than `width`; words longer than the
/// whole width are cut. Lines that already fit come back unchanged.
pub(crate) fn fit(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if line.width() <= width || width == 0 {
        return vec![line];
    }
    let alignment = line.alignment;
    let finish = |spans: Vec<Span<'static>>| {
        let mut line = Line::from(spans);
        line.alignment = alignment;
        line
    };
    let mut out = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for span in line.spans {
        for word in span.content.split_inclusive(' ') {
            let mut word = word.to_string();
            if used > 0 && used + word.trim_end().width() > width {
                if let Some(last) = current.last_mut() {
                    last.content = last.content.trim_end().to_string().into();
                }
                out.push(finish(std::mem::take(&mut current)));
                used = 0;
                word = word.trim_start().to_string();
            }
            if word.width() > width {
                word = word.chars().take(width).collect();
            }
            used += word.width();
            current.push(Span::styled(word, span.style));
        }
    }
    if !current.is_empty() {
        out.push(finish(current));
    }
    out
}

const PAD_Y: u16 = 1;

/// Side padding inside the border. The intro gets less, so the full banner fits in 80 columns.
fn pad_x(card: Card) -> u16 {
    if card == Card::Intro { 1 } else { 2 }
}

/// The width inside a card's border and padding.
pub fn inner_width(card: Card, width: u16) -> usize {
    width.saturating_sub(2 + 2 * pad_x(card)) as usize
}

/// Rows a card needs at `width`, border included.
pub fn height(card: Card, report: &Report, width: u16, ctx: &Ctx) -> u16 {
    let lines = card.lines(report, inner_width(card, width), ctx).len();
    lines as u16 + 2 + 2 * PAD_Y
}

/// Draws `card` with its frame and title into `area`.
pub fn draw(card: Card, report: &Report, area: Rect, buf: &mut Buffer, ctx: &Ctx) {
    let lines = card.lines(report, inner_width(card, area.width), ctx);
    let block = frame(&card.title(report), pad_x(card), ctx);
    Paragraph::new(lines).block(block).render(area, buf);
}

/// The bordered box every card sits in, titled `!! TITLE`.
pub(crate) fn frame(title: &str, pad_x: u16, ctx: &Ctx) -> Block<'static> {
    let title = Line::from(vec![
        Span::raw(" "),
        Span::styled("!!", ctx.strong(ctx.theme.accent)),
        Span::raw(" "),
        Span::styled(title.to_uppercase(), ctx.bold()),
        Span::raw(" "),
    ]);
    Block::bordered()
        .border_set(ctx.glyphs.border)
        .border_style(Style::new().fg(color(ctx.theme.border)))
        .title(title)
        .padding(Padding::new(pad_x, pad_x, PAD_Y, PAD_Y))
}

/// Cuts `s` to `width` characters, ending in an ellipsis when cut.
pub(crate) fn truncate(s: &str, width: usize, glyphs: &Glyphs) -> String {
    let s = glyphs.clean(s);
    if s.chars().count() <= width {
        return s;
    }
    let keep = width.saturating_sub(glyphs.ellipsis.chars().count());
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(glyphs.ellipsis);
    out
}

/// Breaks `text` into lines of at most `width` characters at spaces.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let needed = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if !line.is_empty() && needed > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// A horizontal bar for `fraction` (0.0–1.0) of `width` cells, with an eighth-block end.
pub(crate) fn bar(fraction: f32, width: usize, glyphs: &Glyphs) -> String {
    if fraction <= 0.0 {
        return String::new();
    }
    let eighths = ((fraction.min(1.0) * (width * 8) as f32).ceil() as usize).max(1);
    let mut s: String = std::iter::repeat_n(glyphs.bar, eighths / 8).collect();
    let partial = glyphs.partials[eighths % 8];
    if !eighths.is_multiple_of(8) && partial != ' ' {
        s.push(partial);
    }
    s
}

/// `0` → `midnight`, `9` → `9am`, `12` → `noon`, `15` → `3pm`.
pub(crate) fn hour_label(hour: u8) -> String {
    match hour {
        0 => "midnight".to_string(),
        12 => "noon".to_string(),
        1..=11 => format!("{hour}am"),
        _ => format!("{}pm", hour - 12),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_scale_and_round_up() {
        let g = Glyphs::new(false);
        assert_eq!(bar(1.0, 4, &g), "████");
        assert_eq!(bar(0.5, 4, &g), "██");
        assert_eq!(bar(0.01, 4, &g), "▏");
        assert_eq!(bar(9.0 / 16.0, 4, &g), "██▎");
        assert_eq!(bar(0.0, 4, &g), "");
        let ascii = Glyphs::new(true);
        assert_eq!(bar(9.0 / 16.0, 4, &ascii), "##");
        assert_eq!(bar(0.6, 4, &ascii), "###");
    }

    #[test]
    fn truncates_with_an_ellipsis() {
        let g = Glyphs::new(false);
        assert_eq!(truncate("kubectl", 10, &g), "kubectl");
        assert_eq!(truncate("docker compose up", 10, &g), "docker co…");
        let ascii = Glyphs::new(true);
        assert_eq!(truncate("docker compose up", 10, &ascii), "docker ...");
    }

    #[test]
    fn wraps_at_spaces() {
        assert_eq!(
            wrap("the quick brown fox jumps", 10),
            ["the quick", "brown fox", "jumps"]
        );
        assert_eq!(wrap("", 10), Vec::<String>::new());
    }

    #[test]
    fn fit_wraps_styled_lines_at_spaces() {
        use ratatui::style::Color;
        let red = Style::new().fg(Color::Red);
        let line = Line::from(vec![
            Span::raw("Busiest hour "),
            Span::styled("3pm", red),
            Span::raw(", busiest day Thursday."),
        ]);
        let lines = fit(line, 20);
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["Busiest hour 3pm,", "busiest day", "Thursday."]);
        let pm = lines[0].spans.iter().find(|s| s.content.starts_with("3pm"));
        assert_eq!(pm.map(|s| s.style), Some(red));
        assert!(lines.iter().all(|l| l.width() <= 20));

        let short = Line::raw("fits");
        assert_eq!(fit(short.clone(), 20), vec![short]);
        assert_eq!(fit(Line::raw("abcdefghij"), 4)[0].to_string(), "abcd");
    }

    #[test]
    fn labels_hours() {
        assert_eq!(hour_label(0), "midnight");
        assert_eq!(hour_label(9), "9am");
        assert_eq!(hour_label(12), "noon");
        assert_eq!(hour_label(23), "11pm");
    }

    #[test]
    fn easing_ends_exactly() {
        let (theme, glyphs, tz) = (
            Theme::get(super::super::ThemeName::Neon),
            Glyphs::new(false),
            TimeZone::UTC,
        );
        let ctx = |progress| Ctx {
            year: 2026,
            theme: &theme,
            glyphs: &glyphs,
            tz: &tz,
            progress,
        };
        assert_eq!(ctx(0.0).tween(1146), 0);
        assert_eq!(ctx(1.0).tween(1146), 1146);
        assert!(ctx(0.5).tween(1000) > 500, "ease-out runs ahead early");
    }
}
