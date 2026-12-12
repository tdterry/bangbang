//! The source checklist: choose which shell histories and agent logs go into the recap.
//!
//! Like the slideshow, [`Checklist`] is a state machine (`key`, `draw`) with no terminal of
//! its own, so tests drive it with synthetic keys; [`run`] puts it on screen.

use std::io;

use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use super::cards::{self, Ctx};
use super::text::MAX_WIDTH;
use super::{ColorLevel, Glyphs, Theme, ThemeName, ansi};
use crate::scan::{Found, Group};

pub struct Options {
    pub level: ColorLevel,
    pub ascii: bool,
    pub theme: ThemeName,
    /// The box's title, e.g. "What goes in your recap?".
    pub title: String,
    /// A sentence or two above the list.
    pub intro: String,
    /// Where the answers will be saved, shown below the list.
    pub saved_to: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub group: Group,
    pub name: String,
    pub path: String,
    pub detail: String,
    pub checked: bool,
}

impl Item {
    pub fn new(found: &Found, checked: bool) -> Self {
        Item {
            group: found.group,
            name: found.name.clone(),
            path: found.path.clone(),
            detail: found.detail.clone(),
            checked,
        }
    }
}

pub struct Checklist {
    items: Vec<Item>,
    cursor: usize,
    /// `Some(true)` once confirmed, `Some(false)` once cancelled.
    outcome: Option<bool>,
    opts: Options,
    theme: Theme,
    glyphs: Glyphs,
}

impl Checklist {
    pub fn new(items: Vec<Item>, opts: Options) -> Self {
        Checklist {
            items,
            cursor: 0,
            outcome: None,
            theme: Theme::get(opts.theme),
            glyphs: Glyphs::new(opts.ascii),
            opts,
        }
    }

    pub fn key(&mut self, code: KeyCode) {
        let last = self.items.len().saturating_sub(1);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.cursor = (self.cursor + 1).min(last)
            }
            KeyCode::Char(' ' | 'x') => {
                if let Some(item) = self.items.get_mut(self.cursor) {
                    item.checked = !item.checked;
                }
            }
            KeyCode::Char('a') => {
                let all = self.items.iter().all(|i| i.checked);
                for item in &mut self.items {
                    item.checked = !all;
                }
            }
            KeyCode::Enter => self.outcome = Some(true),
            KeyCode::Char('q') | KeyCode::Esc => self.outcome = Some(false),
            _ => {}
        }
    }

    pub fn done(&self) -> bool {
        self.outcome.is_some()
    }

    /// The choices, once confirmed; `None` while open or after cancelling.
    pub fn choices(&self) -> Option<Vec<bool>> {
        (self.outcome == Some(true)).then(|| self.items.iter().map(|i| i.checked).collect())
    }

    /// The list's lines, and which line the cursor's item starts on.
    fn lines(&self, width: usize, ctx: &Ctx) -> (Vec<Line<'static>>, usize) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let push = |lines: &mut Vec<Line<'static>>, line: Line<'static>| {
            lines.extend(cards::fit(line, width));
        };
        for text in cards::wrap(&self.opts.intro, width) {
            push(&mut lines, Line::styled(text, ctx.text()));
        }

        let name_width = self.items.iter().map(|i| i.name.len()).max().unwrap_or(0);
        let (pointer, blank) = if self.glyphs.ascii {
            ("> ", "  ")
        } else {
            ("▸ ", "  ")
        };
        let mut cursor_line = 0;
        let mut group = None;
        for (i, item) in self.items.iter().enumerate() {
            if group != Some(item.group) {
                group = Some(item.group);
                lines.push(Line::default());
                push(
                    &mut lines,
                    Line::styled(item.group.title(), ctx.strong(ctx.theme.accent2)),
                );
            }
            let here = i == self.cursor;
            if here {
                cursor_line = lines.len();
            }
            let check = if item.checked { "[x]" } else { "[ ]" };
            let check_style = if item.checked {
                ctx.strong(ctx.theme.accent)
            } else {
                ctx.dim()
            };
            let name_style = if here { ctx.bold() } else { ctx.text() };
            push(
                &mut lines,
                Line::from(vec![
                    Span::styled(
                        if here { pointer } else { blank },
                        ctx.strong(ctx.theme.accent),
                    ),
                    Span::styled(check, check_style),
                    Span::raw(" "),
                    Span::styled(format!("{:<name_width$}  ", item.name), name_style),
                    Span::styled(self.glyphs.clean(&item.path), ctx.dim()),
                ]),
            );
            push(
                &mut lines,
                Line::styled(
                    format!("      {}", self.glyphs.clean(&item.detail)),
                    ctx.dim(),
                ),
            );
        }

        lines.push(Line::default());
        let keys = if self.glyphs.ascii {
            "up/down move - space toggle - a all - enter done - q quit"
        } else {
            "↑↓ move · space toggle · a all · enter done · q quit"
        };
        push(&mut lines, Line::styled(keys, ctx.dim()));
        if let Some(path) = &self.opts.saved_to {
            let note = format!(
                "Your answers are saved in {}. Change them anytime with `bangbang setup`.",
                self.glyphs.clean(path)
            );
            for text in cards::wrap(&note, width) {
                push(&mut lines, Line::styled(text, ctx.dim()));
            }
        }
        (lines, cursor_line)
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let buf = frame.buffer_mut();
        let tz = TimeZone::UTC;
        let ctx = Ctx {
            theme: &self.theme,
            glyphs: &self.glyphs,
            tz: &tz,
            year: 0,
            progress: 1.0,
        };
        const PAD_X: u16 = 2;
        let width = area.width.min(MAX_WIDTH);
        let inner = width.saturating_sub(2 + 2 * PAD_X) as usize;
        let (lines, cursor_line) = self.lines(inner, &ctx);
        let height = (lines.len() as u16 + 4).min(area.height);
        // Scroll so the cursor's item (two lines) stays in view.
        let visible = height.saturating_sub(4) as usize;
        let scroll = (cursor_line + 2).saturating_sub(visible);
        let rect = Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        Clear.render(rect, buf);
        Paragraph::new(lines)
            .block(cards::frame(&self.opts.title, PAD_X, &ctx))
            .scroll((scroll as u16, 0))
            .render(rect, buf);
        ansi::downsample(buf, self.opts.level);
    }
}

/// Shows the checklist until it's confirmed or cancelled. Returns the choices, in the order
/// of `items`, or `None` if cancelled.
pub fn run(items: Vec<Item>, opts: Options) -> io::Result<Option<Vec<bool>>> {
    let mut checklist = Checklist::new(items, opts);
    let mut terminal = ratatui::try_init()?;
    let result = (|| {
        while !checklist.done() {
            terminal.draw(|frame| checklist.draw(frame))?;
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    checklist.key(KeyCode::Esc);
                } else {
                    checklist.key(key.code);
                }
            }
        }
        Ok(checklist.choices())
    })();
    ratatui::try_restore()?;
    result
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn item(group: Group, name: &str, checked: bool) -> Item {
        Item {
            group,
            name: name.into(),
            path: format!("~/.{name}"),
            detail: "12 things".into(),
            checked,
        }
    }

    fn checklist() -> Checklist {
        Checklist::new(
            vec![
                item(Group::Shell, "zsh", true),
                item(Group::Shell, "bash", true),
                item(Group::Agents, "Claude Code", true),
            ],
            Options {
                level: ColorLevel::None,
                ascii: false,
                theme: ThemeName::Neon,
                title: "What goes in your recap?".into(),
                intro: "Pick what to recap.".into(),
                saved_to: Some("~/.config/bangbang/config.toml".into()),
            },
        )
    }

    fn screen(c: &Checklist, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| c.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        buf.content
            .chunks(width.max(1) as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn toggles_and_confirms() {
        let mut c = checklist();
        c.key(KeyCode::Down);
        c.key(KeyCode::Char(' '));
        c.key(KeyCode::Down);
        c.key(KeyCode::Down);
        c.key(KeyCode::Char(' '));
        assert!(!c.done());
        assert_eq!(c.choices(), None);
        c.key(KeyCode::Enter);
        assert_eq!(c.choices(), Some(vec![true, false, false]));
    }

    #[test]
    fn a_toggles_everything_and_q_cancels() {
        let mut c = checklist();
        c.key(KeyCode::Char('a'));
        c.key(KeyCode::Up);
        assert!(c.items.iter().all(|i| !i.checked));
        c.key(KeyCode::Char('a'));
        assert!(c.items.iter().all(|i| i.checked));
        c.key(KeyCode::Char('q'));
        assert!(c.done());
        assert_eq!(c.choices(), None);
    }

    #[test]
    fn draws_groups_items_and_where_answers_go() {
        let mut c = checklist();
        c.key(KeyCode::Down);
        c.key(KeyCode::Char(' '));
        let text = screen(&c, 80, 30);
        for expected in [
            "WHAT GOES IN YOUR RECAP?",
            "Shell history",
            "Coding agents",
            "[x] zsh",
            "▸ [ ] bash",
            "[x] Claude Code",
            "12 things",
            "config.toml",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
    }

    #[test]
    fn keeps_the_cursor_in_view_when_short() {
        let mut c = checklist();
        for _ in 0..3 {
            c.key(KeyCode::Down);
        }
        let text = screen(&c, 60, 8);
        assert!(text.contains("Claude Code"), "{text}");
        // Tiny terminals don't crash.
        screen(&c, 1, 1);
        screen(&c, 0, 0);
    }
}
