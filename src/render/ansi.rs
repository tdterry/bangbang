//! Fitting colors to the terminal, and turning a drawn buffer into ANSI text.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::ColorLevel;

/// Maps every 24-bit color in `buf` to the nearest color the terminal can show.
pub fn downsample(buf: &mut Buffer, level: ColorLevel) {
    for cell in &mut buf.content {
        cell.fg = convert(cell.fg, level);
        cell.bg = convert(cell.bg, level);
    }
}

fn convert(color: Color, level: ColorLevel) -> Color {
    match (color, level) {
        (_, ColorLevel::None) => Color::Reset,
        (Color::Rgb(r, g, b), ColorLevel::Basic) => nearest_basic((r, g, b)),
        (Color::Rgb(r, g, b), ColorLevel::Ansi256) => Color::Indexed(nearest_256((r, g, b))),
        (color, _) => color,
    }
}

/// The 16 standard colors with xterm's default RGB values.
const BASIC: [(Color, (u8, u8, u8)); 16] = [
    (Color::Black, (0, 0, 0)),
    (Color::Red, (205, 0, 0)),
    (Color::Green, (0, 205, 0)),
    (Color::Yellow, (205, 205, 0)),
    (Color::Blue, (0, 0, 238)),
    (Color::Magenta, (205, 0, 205)),
    (Color::Cyan, (0, 205, 205)),
    (Color::Gray, (229, 229, 229)),
    (Color::DarkGray, (127, 127, 127)),
    (Color::LightRed, (255, 0, 0)),
    (Color::LightGreen, (0, 255, 0)),
    (Color::LightYellow, (255, 255, 0)),
    (Color::LightBlue, (92, 92, 255)),
    (Color::LightMagenta, (255, 0, 255)),
    (Color::LightCyan, (0, 255, 255)),
    (Color::White, (255, 255, 255)),
];

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2) as u32;
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

fn nearest_basic(rgb: (u8, u8, u8)) -> Color {
    BASIC
        .iter()
        .min_by_key(|(_, value)| distance(rgb, *value))
        .map(|(color, _)| *color)
        .unwrap_or(Color::Reset)
}

/// The nearest color in xterm's 256-color palette: its 6×6×6 cube or its gray ramp.
fn nearest_256(rgb: (u8, u8, u8)) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |v: u8| {
        (0..6)
            .min_by_key(|&i| (STEPS[i] as i32 - v as i32).abs())
            .unwrap_or(0)
    };
    let (r, g, b) = (step(rgb.0), step(rgb.1), step(rgb.2));
    let cube = (STEPS[r], STEPS[g], STEPS[b]);
    let cube_index = 16 + 36 * r + 6 * g + b;

    let average = (rgb.0 as u32 + rgb.1 as u32 + rgb.2 as u32) / 3;
    let gray_step = ((average.saturating_sub(8)) / 10).min(23) as u8;
    let gray_value = 8 + 10 * gray_step;
    let gray = (gray_value, gray_value, gray_value);

    if distance(rgb, gray) < distance(rgb, cube) {
        232 + gray_step
    } else {
        cube_index as u8
    }
}

/// Writes `buf` as text, one line per row with trailing blanks trimmed, using ANSI escape
/// codes for color and emphasis unless `level` is [`ColorLevel::None`].
pub fn to_text(buf: &Buffer, level: ColorLevel) -> String {
    let width = buf.area.width as usize;
    let styled = level != ColorLevel::None;
    let mut out = String::new();
    for row in buf.content.chunks(width.max(1)) {
        let end = row
            .iter()
            .rposition(|c| c.symbol() != " " || c.bg != Color::Reset)
            .map_or(0, |i| i + 1);
        let mut current: Option<(Color, Color, Modifier)> = None;
        // A double-width character covers the next cell, which must not be printed.
        let mut covered = 0;
        for cell in &row[..end] {
            if covered > 0 {
                covered -= 1;
                continue;
            }
            covered = cell.symbol().width().saturating_sub(1);
            if styled {
                let style = (cell.fg, cell.bg, cell.modifier);
                if current != Some(style) {
                    out.push_str(&sgr(style.0, style.1, style.2));
                    current = Some(style);
                }
            }
            out.push_str(cell.symbol());
        }
        if styled && current.is_some() {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

/// The escape sequence that resets, then sets these colors and modifiers.
fn sgr(fg: Color, bg: Color, modifier: Modifier) -> String {
    let mut codes = vec!["0".to_string()];
    for (flag, code) in [
        (Modifier::BOLD, "1"),
        (Modifier::DIM, "2"),
        (Modifier::ITALIC, "3"),
        (Modifier::UNDERLINED, "4"),
    ] {
        if modifier.contains(flag) {
            codes.push(code.to_string());
        }
    }
    codes.extend(color_code(fg, false));
    codes.extend(color_code(bg, true));
    format!("\x1b[{}m", codes.join(";"))
}

fn color_code(color: Color, background: bool) -> Option<String> {
    let offset = if background { 10 } else { 0 };
    let basic = |code: u8| Some((code + offset).to_string());
    match color {
        Color::Reset => None,
        Color::Black => basic(30),
        Color::Red => basic(31),
        Color::Green => basic(32),
        Color::Yellow => basic(33),
        Color::Blue => basic(34),
        Color::Magenta => basic(35),
        Color::Cyan => basic(36),
        Color::Gray => basic(37),
        Color::DarkGray => basic(90),
        Color::LightRed => basic(91),
        Color::LightGreen => basic(92),
        Color::LightYellow => basic(93),
        Color::LightBlue => basic(94),
        Color::LightMagenta => basic(95),
        Color::LightCyan => basic(96),
        Color::White => basic(97),
        Color::Indexed(n) => Some(format!("{};5;{n}", 38 + offset)),
        Color::Rgb(r, g, b) => Some(format!("{};2;{r};{g};{b}", 38 + offset)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn maps_to_the_nearest_palette_color() {
        assert_eq!(nearest_basic((250, 10, 10)), Color::LightRed);
        assert_eq!(nearest_basic((0, 240, 250)), Color::LightCyan);
        assert_eq!(nearest_256((255, 0, 0)), 196);
        assert_eq!(nearest_256((0, 0, 0)), 16);
        assert_eq!(nearest_256((128, 128, 128)), 244);
    }

    fn sample() -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 2));
        buf.set_string(0, 0, "ab", Style::new().fg(Color::Rgb(255, 0, 0)));
        buf.set_string(2, 0, "c", Style::new().add_modifier(Modifier::BOLD));
        buf.set_string(0, 1, "d", Style::new());
        buf
    }

    #[test]
    fn plain_text_has_no_escapes_and_no_trailing_blanks() {
        let mut buf = sample();
        downsample(&mut buf, ColorLevel::None);
        assert_eq!(to_text(&buf, ColorLevel::None), "abc\nd\n");
    }

    #[test]
    fn styled_text_changes_style_only_when_needed() {
        let buf = sample();
        assert_eq!(
            to_text(&buf, ColorLevel::TrueColor),
            "\x1b[0;38;2;255;0;0mab\x1b[0;1mc\x1b[0m\n\x1b[0md\x1b[0m\n"
        );
    }

    #[test]
    fn wide_characters_cover_the_next_cell() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        buf.set_string(0, 0, "日x", Style::new());
        assert_eq!(to_text(&buf, ColorLevel::None), "日x\n");
    }

    #[test]
    fn downsampling_rewrites_rgb() {
        let mut buf = sample();
        downsample(&mut buf, ColorLevel::Ansi256);
        assert_eq!(buf.content[0].fg, Color::Indexed(196));
        let mut buf = sample();
        downsample(&mut buf, ColorLevel::Basic);
        assert_eq!(buf.content[0].fg, Color::LightRed);
    }
}
