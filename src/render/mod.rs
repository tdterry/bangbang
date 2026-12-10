//! Drawing the report. Rendering never reads history; it only formats a [`crate::stats::Report`].

pub mod banner;
pub mod text;

use owo_colors::{AnsiColors, OwoColorize};

/// How much color the terminal can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLevel {
    None,
    /// The 16 standard ANSI colors.
    Basic,
    /// 24-bit RGB.
    TrueColor,
}

/// A color with a fallback for terminals without 24-bit color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub rgb: (u8, u8, u8),
    pub basic: AnsiColors,
}

pub const PINK: Color = Color {
    rgb: (255, 46, 136),
    basic: AnsiColors::BrightMagenta,
};
pub const ORANGE: Color = Color {
    rgb: (255, 176, 0),
    basic: AnsiColors::BrightYellow,
};
pub const CYAN: Color = Color {
    rgb: (0, 229, 255),
    basic: AnsiColors::BrightCyan,
};
pub const VIOLET: Color = Color {
    rgb: (168, 85, 247),
    basic: AnsiColors::Magenta,
};

impl Color {
    /// The color `t` of the way (0.0–1.0) from `self` to `other`.
    pub fn mix(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color {
            rgb: (
                channel(self.rgb.0, other.rgb.0),
                channel(self.rgb.1, other.rgb.1),
                channel(self.rgb.2, other.rgb.2),
            ),
            basic: if t < 0.5 { self.basic } else { other.basic },
        }
    }
}

/// Applies color and emphasis, or nothing at all when color is off.
#[derive(Debug, Clone, Copy)]
pub struct Painter {
    pub level: ColorLevel,
}

impl Painter {
    pub fn new(level: ColorLevel) -> Self {
        Self { level }
    }

    pub fn fg(&self, text: &str, color: Color) -> String {
        match self.level {
            ColorLevel::None => text.to_string(),
            ColorLevel::Basic => text.color(color.basic).to_string(),
            ColorLevel::TrueColor => {
                let (r, g, b) = color.rgb;
                text.truecolor(r, g, b).to_string()
            }
        }
    }

    pub fn bold_fg(&self, text: &str, color: Color) -> String {
        match self.level {
            ColorLevel::None => text.to_string(),
            _ => self.fg(text, color).bold().to_string(),
        }
    }

    pub fn bold(&self, text: &str) -> String {
        match self.level {
            ColorLevel::None => text.to_string(),
            _ => text.bold().to_string(),
        }
    }

    pub fn dim(&self, text: &str) -> String {
        match self.level {
            ColorLevel::None => text.to_string(),
            _ => text.dimmed().to_string(),
        }
    }

    /// Colors each character along a left-to-right gradient. Spaces stay uncolored.
    pub fn gradient(&self, text: &str, stops: &[Color]) -> String {
        if self.level == ColorLevel::None {
            return text.to_string();
        }
        let len = text.chars().count().max(2) - 1;
        text.chars()
            .enumerate()
            .map(|(i, c)| {
                if c == ' ' {
                    " ".to_string()
                } else {
                    self.fg(&c.to_string(), along(stops, i as f32 / len as f32))
                }
            })
            .collect()
    }
}

/// The color at position `t` (0.0–1.0) along evenly spaced gradient stops.
pub fn along(stops: &[Color], t: f32) -> Color {
    match stops {
        [] => PINK,
        [only] => *only,
        _ => {
            let scaled = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = (scaled.floor() as usize).min(stops.len() - 2);
            stops[i].mix(stops[i + 1], scaled - i as f32)
        }
    }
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

    #[test]
    fn gradient_endpoints_match_stops() {
        assert_eq!(along(&[PINK, CYAN], 0.0), PINK);
        assert_eq!(along(&[PINK, CYAN], 1.0).rgb, CYAN.rgb);
        assert_eq!(along(&[PINK, ORANGE, CYAN], 0.5).rgb, ORANGE.rgb);
    }

    #[test]
    fn no_color_means_plain_text() {
        let p = Painter::new(ColorLevel::None);
        assert_eq!(p.gradient("abc", &[PINK, CYAN]), "abc");
        assert_eq!(p.bold_fg("x", PINK), "x");
    }
}
