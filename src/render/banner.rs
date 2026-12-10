//! The `!!` title banner.
//!
//! It opens like a shell expanding history: you type `!!`, the shell echoes the command it is
//! about to re-run, and then the big letters appear.

use super::{CYAN, ORANGE, PINK, Painter, VIOLET};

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

const INDENT: &str = "  ";
const GAP: &str = "  ";

/// Joins glyphs side by side into rows.
fn rows(glyphs: &[[&str; HEIGHT]]) -> [String; HEIGHT] {
    std::array::from_fn(|row| glyphs.iter().map(|g| g[row]).collect())
}

#[cfg(test)]
fn width(s: &str) -> usize {
    s.chars().count()
}

/// The full banner: `!!` then `BANGBANG`, about 80 columns wide.
const FULL_WIDTH: usize = 2 + 6 + 2 + 70;

/// Draws the banner for `year`, picking a layout that fits in `columns`.
pub fn render(painter: &Painter, year: i16, columns: usize) -> String {
    let bangs = rows(&[BANG, BANG]);
    let tagline = format!("your {year} in the shell, re-run.");
    let mut out = String::new();

    out.push_str(&format!(
        "{INDENT}{} {}\n",
        painter.dim("$"),
        painter.bold_fg("!!", PINK)
    ));
    out.push_str(&format!(
        "{INDENT}{}\n\n",
        painter.dim(&format!("bangbang --year {year}"))
    ));

    if columns >= FULL_WIDTH {
        let word = rows(&[B, A, N, G, B, A, N, G]);
        for (row, (bang, letters)) in bangs.iter().zip(&word).enumerate() {
            out.push_str(INDENT);
            out.push_str(&bang_row(painter, bang, row));
            out.push_str(GAP);
            out.push_str(&painter.gradient(letters, &[CYAN, VIOLET, PINK]));
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&format!("{INDENT}{}\n", painter.bold(&tagline)));
    } else {
        // Compact: big `!!` with the name and tagline beside it.
        let beside = [
            "",
            "",
            &painter.bold_fg("bangbang", CYAN),
            &painter.dim(&tagline),
            "",
            "",
        ];
        for (row, bang) in bangs.iter().enumerate() {
            let line = format!(
                "{INDENT}{}{GAP}{}",
                bang_row(painter, bang, row),
                beside[row]
            );
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out
}

/// The `!!` glyphs fade from pink at the top to orange at the bottom.
fn bang_row(painter: &Painter, row_text: &str, row: usize) -> String {
    let color = PINK.mix(ORANGE, row as f32 / (HEIGHT - 1) as f32);
    painter.bold_fg(row_text, color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::ColorLevel;

    #[test]
    fn glyph_rows_line_up() {
        for glyph in [BANG, B, A, N, G] {
            let w = width(glyph[0]);
            assert!(glyph.iter().all(|row| width(row) == w), "{glyph:?}");
        }
        assert_eq!(width(&rows(&[B, A, N, G, B, A, N, G])[0]), 70);
    }

    #[test]
    fn full_banner_fits_in_80_columns() {
        let text = render(&Painter::new(ColorLevel::None), 2026, 80);
        assert!(text.lines().all(|l| width(l) <= 80), "{text}");
        assert!(text.contains("re-run"));
    }

    #[test]
    fn compact_banner_fits_in_60_columns() {
        let text = render(&Painter::new(ColorLevel::None), 2026, 60);
        assert!(text.lines().all(|l| width(l) <= 60), "{text}");
        assert!(text.contains("bangbang"));
    }
}
