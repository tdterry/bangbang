//! The `!!` title banner.
//!
//! It opens like a shell expanding history: you type `!!`, the shell echoes the command it is
//! about to re-run, and then the big letters appear.

use figlet_rs::FIGlet;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::cards::Ctx;
use super::theme::{along, color};

const HEIGHT: usize = 6;

const BANG: [&str; HEIGHT] = ["██╗", "██║", "██║", "╚═╝", "██╗", "╚═╝"];
const B: [&str; HEIGHT] = [
    "██████╗ ",
    "██╔══██╗",
    "██████╔╝",
    "██╔══██╗",
    "██████╔╝",
    "╚═════╝ ",
];
const A: [&str; HEIGHT] = [
    " █████╗ ",
    "██╔══██╗",
    "███████║",
    "██╔══██║",
    "██║  ██║",
    "╚═╝  ╚═╝",
];
const N: [&str; HEIGHT] = [
    "███╗   ██╗",
    "████╗  ██║",
    "██╔██╗ ██║",
    "██║╚██╗██║",
    "██║ ╚████║",
    "╚═╝  ╚═══╝",
];
const G: [&str; HEIGHT] = [
    " ██████╗ ",
    "██╔════╝ ",
    "██║  ███╗",
    "██║   ██║",
    "╚██████╔╝",
    " ╚═════╝ ",
];

const GAP: &str = "  ";

/// The narrowest width the full Unicode banner fits: `!!` then `BANGBANG`, with the gap
/// between them shrinking from two columns to none as space runs out.
pub const FULL_WIDTH: usize = 6 + 70;

/// Joins glyphs side by side into rows.
fn rows(glyphs: &[[&str; HEIGHT]]) -> [String; HEIGHT] {
    std::array::from_fn(|row| glyphs.iter().map(|g| g[row]).collect())
}

/// One span per character, colored along `stops` from left to right. Spaces stay plain.
pub fn gradient(text: &str, stops: &[super::theme::Rgb], bold: bool) -> Vec<Span<'static>> {
    let len = text.chars().count().max(2) - 1;
    let base = if bold {
        Style::new().add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            if c == ' ' {
                Span::raw(" ")
            } else {
                Span::styled(c.to_string(), base.fg(along(stops, i as f32 / len as f32)))
            }
        })
        .collect()
}

/// Renders `text` in FIGlet's standard font, or `None` if it would be wider than `width`.
pub fn figlet(text: &str, width: usize) -> Option<Vec<String>> {
    let font = FIGlet::standard().ok()?;
    let figure = font.convert(text)?.as_str();
    let lines: Vec<String> = figure.lines().map(|l| l.trim_end().to_string()).collect();
    // Drop blank lines FIGlet pads with, so the art sits tight.
    let first = lines.iter().position(|l| !l.trim().is_empty())?;
    let last = lines.iter().rposition(|l| !l.trim().is_empty())?;
    let lines = lines[first..=last].to_vec();
    let widest = lines.iter().map(|l| l.chars().count()).max()?;
    (widest <= width).then_some(lines)
}

/// The banner lines for `year`, laid out to fit `width` columns.
pub fn lines(year: i16, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let theme = ctx.theme;
    let dim = Style::new().fg(color(theme.dim));
    let mut out = vec![
        Line::from(vec![
            Span::styled("$ ", dim),
            Span::styled(
                "!!",
                Style::new()
                    .fg(color(theme.accent))
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::styled(format!("bangbang --year {year}"), dim),
        Line::default(),
    ];

    let tagline = format!("your {year} in the shell, re-run.");
    if ctx.glyphs.ascii {
        match figlet("!! bangbang", width) {
            Some(art) => out.extend(
                art.iter()
                    .map(|l| Line::from(gradient(l, &theme.title, true))),
            ),
            None => out.push(Line::from(gradient("!! bangbang", &theme.title, true))),
        }
        out.push(Line::default());
        out.push(Line::styled(
            tagline,
            Style::new().add_modifier(Modifier::BOLD),
        ));
    } else if width >= FULL_WIDTH {
        let bangs = rows(&[BANG, BANG]);
        let word = rows(&[B, A, N, G, B, A, N, G]);
        let gap = " ".repeat((width - FULL_WIDTH).min(GAP.len()));
        for (row, (bang, letters)) in bangs.iter().zip(&word).enumerate() {
            let mut spans = vec![bang_span(bang, row, ctx), Span::raw(gap.clone())];
            spans.extend(gradient(letters, &theme.title, false));
            out.push(Line::from(spans));
        }
        out.push(Line::default());
        out.push(Line::styled(
            tagline,
            Style::new().add_modifier(Modifier::BOLD),
        ));
    } else {
        // Compact: big `!!` with the name and tagline beside it.
        let bangs = rows(&[BANG, BANG]);
        for (row, bang) in bangs.iter().enumerate() {
            let mut spans = vec![bang_span(bang, row, ctx)];
            match row {
                2 => spans.push(Span::styled(
                    format!("{GAP}bangbang"),
                    Style::new()
                        .fg(color(theme.cool))
                        .add_modifier(Modifier::BOLD),
                )),
                3 if width >= 6 + GAP.len() + tagline.len() => {
                    spans.push(Span::styled(format!("{GAP}{tagline}"), dim))
                }
                _ => {}
            }
            out.push(Line::from(spans));
        }
    }
    out
}

/// The `!!` glyphs fade from top to bottom.
fn bang_span(text: &str, row: usize, ctx: &Ctx) -> Span<'static> {
    let style = Style::new()
        .fg(along(&ctx.theme.bang, row as f32 / (HEIGHT - 1) as f32))
        .add_modifier(Modifier::BOLD);
    Span::styled(text.to_string(), style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(s: &str) -> usize {
        s.chars().count()
    }

    #[test]
    fn glyph_rows_line_up() {
        for glyph in [BANG, B, A, N, G] {
            let w = width(glyph[0]);
            assert!(glyph.iter().all(|row| width(row) == w), "{glyph:?}");
        }
        assert_eq!(width(&rows(&[B, A, N, G, B, A, N, G])[0]), 70);
    }

    #[test]
    fn figlet_respects_width() {
        let art = figlet("git", 80).unwrap();
        assert!(art.len() >= 4);
        assert!(art.iter().all(|l| l.is_ascii()));
        assert!(figlet("a-very-long-program-name", 20).is_none());
    }
}
