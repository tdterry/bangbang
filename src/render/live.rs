//! The animated recap: one card at a time in the alternate screen, advanced with the keyboard.
//!
//! [`App`] holds the slideshow's state and knows nothing about real time or the real
//! terminal: [`App::tick`] advances it by a frame delta and [`App::draw`] paints a frame, so
//! tests drive it with synthetic keys and a `TestBackend`. [`run`] wires it to the terminal.

use std::io;
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};
use ratatui::{DefaultTerminal, Frame};

use super::cards::{self, Card, Ctx};
use super::text::MAX_WIDTH;
use super::theme::color;
use super::{ColorLevel, Glyphs, Theme, ThemeName, ansi};
use crate::stats::Report;

/// How long a card's numbers take to count up and its bars to grow.
const ANIMATION: Duration = Duration::from_millis(1600);
/// How long a card takes to dissolve in before its contents start animating.
const REVEAL: Duration = Duration::from_millis(350);
/// About 30 frames a second while something moves.
const FRAME: Duration = Duration::from_millis(33);
/// Polling interval once everything on screen is still.
const IDLE: Duration = Duration::from_millis(250);

pub struct Options<'a> {
    pub level: ColorLevel,
    pub ascii: bool,
    pub theme: ThemeName,
    pub tz: &'a TimeZone,
    /// Whether the slideshow starts advancing on its own. Moving by hand turns it off;
    /// `a` turns it back on.
    pub autoplay: bool,
    /// How long autoplay waits after a card finishes animating.
    pub autoplay_delay: Duration,
    /// Show each card finished, with no dissolve, counting, or confetti.
    pub animate: bool,
}

pub struct App<'a> {
    report: &'a Report,
    deck: Vec<Card>,
    index: usize,
    /// Time spent on the current card.
    elapsed: Duration,
    /// Time since the slideshow started, for effects that run across cards.
    clock: Duration,
    /// Whether cards animate in, or appear finished.
    animate: bool,
    autoplay: bool,
    autoplay_delay: Duration,
    /// Time since autoplay was last turned on, so it waits a full delay before moving.
    autoplay_elapsed: Duration,
    quit: bool,
    theme: Theme,
    glyphs: Glyphs,
    tz: &'a TimeZone,
    level: ColorLevel,
}

impl<'a> App<'a> {
    pub fn new(report: &'a Report, opts: &Options<'a>) -> Self {
        App {
            report,
            deck: cards::deck(report),
            index: 0,
            elapsed: Duration::ZERO,
            clock: Duration::ZERO,
            animate: opts.animate,
            autoplay: opts.autoplay,
            autoplay_delay: opts.autoplay_delay,
            autoplay_elapsed: Duration::ZERO,
            quit: false,
            theme: Theme::get(opts.theme),
            glyphs: Glyphs::new(opts.ascii),
            tz: opts.tz,
            level: opts.level,
        }
    }

    pub fn card(&self) -> Card {
        self.deck[self.index]
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn autoplay(&self) -> bool {
        self.autoplay
    }

    pub fn key(&mut self, code: KeyCode) {
        let target = match code {
            KeyCode::Right
            | KeyCode::Char(' ' | 'l' | 'n')
            | KeyCode::Enter
            | KeyCode::PageDown => self.index + 1,
            KeyCode::Left | KeyCode::Char('h' | 'p') | KeyCode::Backspace | KeyCode::PageUp => {
                self.index.saturating_sub(1)
            }
            KeyCode::Home | KeyCode::Char('g') => 0,
            KeyCode::End | KeyCode::Char('G') => self.deck.len() - 1,
            KeyCode::Char('a') => {
                if !self.autoplay {
                    self.autoplay = true;
                    self.autoplay_elapsed = Duration::ZERO;
                }
                return;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.quit = true;
                return;
            }
            _ => return,
        };
        // Moving by hand means the reader has taken over.
        self.autoplay = false;
        self.go(target);
    }

    fn go(&mut self, index: usize) {
        let index = index.min(self.deck.len() - 1);
        if index != self.index {
            self.index = index;
            self.elapsed = Duration::ZERO;
        }
    }

    /// Advances the animations by `dt`.
    pub fn tick(&mut self, dt: Duration) {
        self.elapsed += dt;
        self.clock += dt;
        self.autoplay_elapsed += dt;
        if self.autoplay
            && self.elapsed >= REVEAL + ANIMATION + self.autoplay_delay
            && self.autoplay_elapsed >= self.autoplay_delay
            && self.index + 1 < self.deck.len()
        {
            self.go(self.index + 1);
        }
    }

    /// How far the card's dissolve-in has run, 0–1.
    fn reveal(&self) -> f32 {
        if !self.animate {
            return 1.0;
        }
        fraction(self.elapsed, REVEAL)
    }

    /// How far the card's contents have animated, 0–1.
    pub fn progress(&self) -> f32 {
        if !self.animate {
            return 1.0;
        }
        fraction(self.elapsed.saturating_sub(REVEAL), ANIMATION)
    }

    fn confetti(&self) -> bool {
        self.animate && matches!(self.card(), Card::NumberOne | Card::Outro)
    }

    /// Whether anything on screen is still moving.
    pub fn animating(&self) -> bool {
        self.progress() < 1.0 || self.confetti()
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let buf = frame.buffer_mut();
        let ctx = Ctx {
            year: self.report.year,
            theme: &self.theme,
            glyphs: &self.glyphs,
            tz: self.tz,
            progress: self.progress(),
        };
        let footer = Rect {
            y: area.bottom().saturating_sub(1),
            height: area.height.min(1),
            ..area
        };
        let body = Rect {
            height: area.height.saturating_sub(footer.height),
            ..area
        };

        if self.confetti() {
            self.draw_confetti(body, buf);
        }

        let card = self.card();
        let width = body.width.min(MAX_WIDTH);
        let height = cards::height(card, self.report, width, &ctx).min(body.height);
        let rect = Rect {
            x: body.x + (body.width - width) / 2,
            y: body.y + (body.height - height) / 2,
            width,
            height,
        };
        Clear.render(rect, buf);
        cards::draw(card, self.report, rect, buf, &ctx);
        dissolve(rect, buf, self.reveal());

        self.footer().render(footer, buf);
        ansi::downsample(buf, self.level);
    }

    /// Dots for the deck, then the keys.
    fn footer(&self) -> Paragraph<'static> {
        let dim = Style::new().fg(color(self.theme.dim));
        let (on, off) = if self.glyphs.ascii {
            ("*", ".")
        } else {
            ("●", "·")
        };
        let mut spans: Vec<Span> = (0..self.deck.len())
            .map(|i| {
                if i == self.index {
                    Span::styled(on, Style::new().fg(color(self.theme.accent)))
                } else {
                    Span::styled(off, dim)
                }
            })
            .flat_map(|dot| [dot, Span::raw(" ")])
            .collect();
        let arrows = if self.glyphs.ascii {
            "<- ->"
        } else {
            "← →"
        };
        spans.push(Span::styled(format!("  {arrows} move  "), dim));
        if self.autoplay {
            spans.push(Span::styled(
                if self.glyphs.ascii {
                    "> auto"
                } else {
                    "▶ auto"
                },
                Style::new().fg(color(self.theme.accent)),
            ));
        } else {
            spans.push(Span::styled("a autoplay", dim));
        }
        spans.push(Span::styled("  q quit", dim));
        Paragraph::new(Line::from(spans).centered())
    }

    /// Particles falling down the whole screen behind the card.
    fn draw_confetti(&self, area: Rect, buf: &mut ratatui::buffer::Buffer) {
        if area.is_empty() {
            return;
        }
        let glyphs: &[&str] = if self.glyphs.ascii {
            &["*", "+", ".", "o"]
        } else {
            &["*", "+", "✦", "•", "·"]
        };
        let colors: Vec<_> = self.theme.title.iter().chain(&self.theme.ranks).collect();
        let t = self.elapsed.as_secs_f32();
        let count = (area.width as usize * area.height as usize / 40).clamp(12, 120);
        for i in 0..count as u32 {
            let seed = hash(i);
            let x = area.x + (seed % area.width as u32) as u16;
            let speed = 4.0 + (seed >> 8 & 0xff) as f32 / 255.0 * 10.0;
            let start = (seed >> 16 & 0xff) as f32 / 255.0 * area.height as f32;
            // Each particle falls from its own height and wraps back to the top.
            let y = (start + t * speed) % area.height as f32;
            let y = area.y + y as u16;
            let sway = ((t * 2.0 + i as f32).sin() * 1.5) as i32;
            let x = (x as i32 + sway).clamp(area.x as i32, area.right() as i32 - 1) as u16;
            let glyph = glyphs[(seed >> 24) as usize % glyphs.len()];
            let rgb = *colors[i as usize % colors.len()];
            buf[(x, y)]
                .set_symbol(glyph)
                .set_style(Style::new().fg(color(rgb)));
        }
    }
}

/// `elapsed / total`, clamped to 0–1.
fn fraction(elapsed: Duration, total: Duration) -> f32 {
    (elapsed.as_secs_f32() / total.as_secs_f32()).min(1.0)
}

/// A cheap, stable scramble of `n`, so effects look random but repeat exactly.
fn hash(n: u32) -> u32 {
    let mut x = n.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    x
}

/// Blanks the cells of `rect` that haven't appeared yet, in a scattered order.
fn dissolve(rect: Rect, buf: &mut ratatui::buffer::Buffer, reveal: f32) {
    if reveal >= 1.0 {
        return;
    }
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            let order = hash(u32::from(x) << 16 | u32::from(y)) % 1000;
            if order as f32 / 1000.0 >= reveal {
                buf[(x, y)].reset();
            }
        }
    }
}

/// Plays the slideshow in the terminal until the reader quits.
pub fn run(report: &Report, opts: &Options) -> io::Result<()> {
    let mut terminal = ratatui::try_init()?;
    let result = event_loop(&mut terminal, App::new(report, opts));
    ratatui::try_restore()?;
    result
}

fn event_loop(terminal: &mut DefaultTerminal, mut app: App) -> io::Result<()> {
    let mut last = Instant::now();
    while !app.should_quit() {
        terminal.draw(|frame| app.draw(frame))?;
        let wait = if app.animating() { FRAME } else { IDLE };
        if event::poll(wait)? {
            // Resizes need nothing special: the next frame is laid out at the new size.
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    break;
                }
                app.key(key.code);
            }
        }
        let now = Instant::now();
        app.tick(now - last);
        last = now;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_follows_the_reveal_then_the_animation() {
        assert_eq!(fraction(Duration::ZERO, ANIMATION), 0.0);
        assert_eq!(fraction(ANIMATION * 2, ANIMATION), 1.0);
    }

    #[test]
    fn dissolve_hides_everything_at_zero_and_nothing_at_one() {
        let rect = Rect::new(0, 0, 10, 3);
        let mut buf = ratatui::buffer::Buffer::filled(rect, ratatui::buffer::Cell::new("x"));
        dissolve(rect, &mut buf, 1.0);
        assert!(buf.content.iter().all(|c| c.symbol() == "x"));
        dissolve(rect, &mut buf, 0.5);
        let shown = buf.content.iter().filter(|c| c.symbol() == "x").count();
        assert!((5..25).contains(&shown), "about half shown, got {shown}");
        dissolve(rect, &mut buf, 0.0);
        assert!(buf.content.iter().all(|c| c.symbol() == " "));
    }
}
