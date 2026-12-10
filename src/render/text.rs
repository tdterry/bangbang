//! The static report: every card printed at once, for `--static` and piped output.

use jiff::tz::TimeZone;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::cards::{self, Ctx};
use super::{ColorLevel, Glyphs, Theme, ThemeName, ansi};
use crate::stats::Report;

/// Cards never get wider than this; the full banner fits exactly.
pub const MAX_WIDTH: u16 = 84;
/// Narrower terminals still get 40-column cards; lines past the edge wrap.
pub const MIN_WIDTH: u16 = 40;

pub struct Options<'a> {
    pub level: ColorLevel,
    pub ascii: bool,
    pub theme: ThemeName,
    /// The terminal's width.
    pub columns: u16,
    pub tz: &'a TimeZone,
}

/// Renders every card, one after another.
pub fn render(report: &Report, opts: &Options) -> String {
    let theme = Theme::get(opts.theme);
    let glyphs = Glyphs::new(opts.ascii);
    let ctx = Ctx {
        year: report.year,
        theme: &theme,
        glyphs: &glyphs,
        tz: opts.tz,
        progress: 1.0,
    };
    let width = opts.columns.clamp(MIN_WIDTH, MAX_WIDTH);

    let mut out = String::new();
    for (i, card) in cards::deck(report).into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let area = Rect::new(0, 0, width, cards::height(card, report, width, &ctx));
        let mut buf = Buffer::empty(area);
        cards::draw(card, report, area, &mut buf, &ctx);
        ansi::downsample(&mut buf, opts.level);
        out.push_str(&ansi::to_text(&buf, opts.level));
    }
    out
}
