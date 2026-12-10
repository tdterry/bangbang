//! Color themes and glyph sets.
//!
//! Themes are written in 24-bit color; [`super::ansi::downsample`] maps them to whatever the
//! terminal supports. Glyph sets swap box-drawing and block characters for plain ASCII.

use ratatui::style::Color;
use ratatui::symbols::border;

pub type Rgb = (u8, u8, u8);

/// The built-in themes, selectable with `--theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum ThemeName {
    #[default]
    Neon,
    Sunset,
    Ocean,
    Mono,
}

#[derive(Debug, Clone)]
pub struct Theme {
    /// Headings, the `!!`, and the strongest highlights.
    pub accent: Rgb,
    /// A warm second highlight.
    pub accent2: Rgb,
    /// A cool contrast color.
    pub cool: Rgb,
    pub cool2: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub border: Rgb,
    /// Cold to hot, for heatmaps.
    pub heat: [Rgb; 3],
    /// Big titles and the banner, left to right.
    pub title: [Rgb; 3],
    /// Ranking bars, first place to last.
    pub ranks: [Rgb; 4],
    /// The banner's `!!`, top to bottom.
    pub bang: [Rgb; 2],
}

impl Theme {
    pub fn get(name: ThemeName) -> Theme {
        match name {
            ThemeName::Neon => {
                let (pink, orange, cyan, violet) =
                    ((255, 46, 136), (255, 176, 0), (0, 229, 255), (168, 85, 247));
                Theme {
                    accent: pink,
                    accent2: orange,
                    cool: cyan,
                    cool2: violet,
                    text: (230, 230, 240),
                    dim: (130, 130, 150),
                    border: (90, 90, 120),
                    heat: [violet, pink, orange],
                    title: [cyan, violet, pink],
                    ranks: [pink, orange, cyan, violet],
                    bang: [pink, orange],
                }
            }
            ThemeName::Sunset => {
                let (red, gold, orchid, plum) = (
                    (255, 94, 58),
                    (255, 196, 61),
                    (214, 112, 214),
                    (120, 72, 160),
                );
                Theme {
                    accent: red,
                    accent2: gold,
                    cool: orchid,
                    cool2: plum,
                    text: (250, 235, 225),
                    dim: (165, 135, 135),
                    border: (120, 80, 90),
                    heat: [plum, red, gold],
                    title: [gold, red, orchid],
                    ranks: [gold, red, orchid, plum],
                    bang: [gold, red],
                }
            }
            ThemeName::Ocean => {
                let (aqua, mint, blue, navy) = (
                    (0, 200, 255),
                    (120, 255, 214),
                    (64, 120, 255),
                    (60, 70, 180),
                );
                Theme {
                    accent: aqua,
                    accent2: mint,
                    cool: blue,
                    cool2: navy,
                    text: (220, 240, 255),
                    dim: (120, 150, 170),
                    border: (60, 90, 120),
                    heat: [navy, blue, mint],
                    title: [mint, aqua, blue],
                    ranks: [mint, aqua, blue, navy],
                    bang: [mint, aqua],
                }
            }
            ThemeName::Mono => Theme {
                accent: (255, 255, 255),
                accent2: (210, 210, 210),
                cool: (170, 170, 170),
                cool2: (130, 130, 130),
                text: (230, 230, 230),
                dim: (130, 130, 130),
                border: (100, 100, 100),
                heat: [(90, 90, 90), (170, 170, 170), (255, 255, 255)],
                title: [(255, 255, 255), (200, 200, 200), (150, 150, 150)],
                ranks: [
                    (255, 255, 255),
                    (210, 210, 210),
                    (170, 170, 170),
                    (130, 130, 130),
                ],
                bang: [(255, 255, 255), (180, 180, 180)],
            },
        }
    }
}

pub fn color(rgb: Rgb) -> Color {
    Color::Rgb(rgb.0, rgb.1, rgb.2)
}

/// The color `t` of the way (0.0–1.0) from `a` to `b`.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    (channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
}

/// The color at position `t` (0.0–1.0) along evenly spaced gradient stops.
pub fn along(stops: &[Rgb], t: f32) -> Color {
    color(along_rgb(stops, t))
}

pub fn along_rgb(stops: &[Rgb], t: f32) -> Rgb {
    match stops {
        [] => (255, 255, 255),
        [only] => *only,
        _ => {
            let scaled = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = (scaled.floor() as usize).min(stops.len() - 2);
            mix(stops[i], stops[i + 1], scaled - i as f32)
        }
    }
}

/// The characters cards are drawn with.
#[derive(Debug, Clone)]
pub struct Glyphs {
    pub ascii: bool,
    /// A full horizontal bar cell.
    pub bar: char,
    /// Horizontal bar ends, indexed by eighths (0 = nothing).
    pub partials: [char; 8],
    /// Heatmap cells, light to dark.
    pub shades: [char; 4],
    /// An empty heatmap cell.
    pub empty: char,
    /// Column-chart cells, indexed by eighths filled (0–8).
    pub levels: [char; 9],
    pub separator: &'static str,
    pub arrow: &'static str,
    pub ellipsis: &'static str,
    /// One day of a streak.
    pub day: char,
    pub border: border::Set<'static>,
}

const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

impl Glyphs {
    pub fn new(ascii: bool) -> Self {
        if ascii {
            Glyphs {
                ascii,
                bar: '#',
                partials: [' ', ' ', ' ', ' ', '#', '#', '#', '#'],
                shades: [':', '+', '*', '#'],
                empty: '.',
                levels: [' ', ' ', '.', '.', ':', ':', '#', '#', '#'],
                separator: " - ",
                arrow: "->",
                ellipsis: "...",
                day: '#',
                border: ASCII_BORDER,
            }
        } else {
            Glyphs {
                ascii,
                bar: '█',
                partials: [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'],
                shades: ['░', '▒', '▓', '█'],
                empty: '·',
                levels: [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'],
                separator: " · ",
                arrow: "→",
                ellipsis: "…",
                day: '■',
                border: border::ROUNDED,
            }
        }
    }

    /// Replaces the few non-ASCII characters that appear in report text (like the `…` of a
    /// cut-off name) when drawing in ASCII.
    pub fn clean(&self, text: &str) -> String {
        if !self.ascii {
            return text.to_string();
        }
        text.replace('…', "...")
            .replace('→', "->")
            .replace('·', "-")
            .replace('×', "x")
            .replace(['\u{201c}', '\u{201d}'], "\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_endpoints_match_stops() {
        let stops = [(0, 0, 0), (100, 100, 100), (200, 200, 200)];
        assert_eq!(along_rgb(&stops, 0.0), (0, 0, 0));
        assert_eq!(along_rgb(&stops, 0.5), (100, 100, 100));
        assert_eq!(along_rgb(&stops, 1.0), (200, 200, 200));
        assert_eq!(along_rgb(&stops, 0.25), (50, 50, 50));
    }

    #[test]
    fn ascii_glyphs_are_ascii() {
        let g = Glyphs::new(true);
        let all: String = [g.bar, g.empty, g.day]
            .iter()
            .chain(&g.partials)
            .chain(&g.shades)
            .chain(&g.levels)
            .collect::<String>()
            + g.separator
            + g.arrow
            + g.ellipsis
            + g.border.top_left
            + g.border.horizontal_top
            + g.border.vertical_left;
        assert!(all.is_ascii(), "{all}");
        assert_eq!(g.clean("…/app → x"), ".../app -> x");
    }
}
