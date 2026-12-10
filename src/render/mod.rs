//! Drawing the report as a deck of cards.
//!
//! Each card turns the report into styled lines ([`cards`]), framed and drawn into a ratatui
//! buffer. The static output ([`text`]) prints every card; the animated view (coming next)
//! shows one at a time. Rendering never reads history; it only formats a
//! [`crate::stats::Report`].

pub mod ansi;
pub mod banner;
pub mod cards;
pub mod checklist;
pub mod live;
pub mod text;
pub mod theme;

pub use theme::{Glyphs, Theme, ThemeName};

/// How much color the terminal can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLevel {
    None,
    /// The 16 standard ANSI colors.
    Basic,
    /// xterm's 256-color palette.
    Ansi256,
    /// 24-bit RGB.
    TrueColor,
}

/// `1234567` → `1,234,567`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
