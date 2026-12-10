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

/// `1346053294` → `1.3B`, `27060505` → `27.1M`, `950` → `950`.
pub fn compact(n: u64) -> String {
    for (unit, size) in [("B", 1_000_000_000), ("M", 1_000_000), ("K", 1_000)] {
        // Rounded to tenths of the unit, in integers so halves round the same way every time.
        let tenths = (n + size / 20) / (size / 10);
        if tenths >= 995 {
            return format!("{}{unit}", (n + size / 2) / size);
        }
        if tenths >= 10 {
            return match tenths % 10 {
                0 => format!("{}{unit}", tenths / 10),
                d => format!("{}.{d}{unit}", tenths / 10),
            };
        }
    }
    n.to_string()
}

/// `412.37` → `$412`, `33.15` → `$33.15`, `1234.5` → `$1,235`, `0.001` → `<$0.01`.
pub fn dollars(usd: f64) -> String {
    if usd > 0.0 && usd < 0.005 {
        "<$0.01".into()
    } else if usd >= 100.0 {
        format!("${}", thousands(usd.round() as usize))
    } else {
        format!("${usd:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_numbers() {
        let cases = [
            (0, "0"),
            (949, "949"),
            (950, "1K"),
            (1_049, "1K"),
            (1_050, "1.1K"),
            (99_400, "99.4K"),
            (99_500, "100K"),
            (949_999, "950K"),
            (999_999, "1M"),
            (27_060_505, "27.1M"),
            (1_346_053_294, "1.3B"),
            (2_000_000_000_000, "2000B"),
        ];
        for (n, text) in cases {
            assert_eq!(compact(n), text, "{n}");
        }
    }

    #[test]
    fn dollar_amounts() {
        assert_eq!(dollars(0.0), "$0.00");
        assert_eq!(dollars(0.26), "$0.26");
        assert_eq!(dollars(0.004), "<$0.01");
        assert_eq!(dollars(0.005), "$0.01");
        assert_eq!(dollars(33.149), "$33.15");
        assert_eq!(dollars(412.37), "$412");
        assert_eq!(dollars(12_345.5), "$12,346");
    }

    #[test]
    fn formats_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
