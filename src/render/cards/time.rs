//! Cards about when you typed: the weekday × hour heatmap, the months, and your big days.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{Ctx, hour_label, plural_s};
use crate::render::banner::{figlet, gradient};
use crate::render::theme::along;
use crate::render::thousands;
use crate::stats::{ShellReport, TimeStats};

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn time(report: &ShellReport) -> Option<&TimeStats> {
    report.time.as_ref()
}

/// The weekday × hour heatmap, then your rhythm.
pub(super) fn when_you_type(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let Some(time) = time(report) else {
        return Vec::new();
    };
    let shades = ctx.glyphs.shades;
    let max = time
        .heatmap
        .iter()
        .flatten()
        .copied()
        .max()
        .unwrap_or(0)
        .max(1);
    // Two columns per hour when there's room, else one.
    let cell = if width >= 4 + 48 { 2 } else { 1 };

    let mut lines = Vec::new();
    let mut axis = String::from("    ");
    for hour in (0..24u8).step_by(6) {
        let label = if cell == 2 {
            hour_label(hour)
        } else {
            hour.to_string()
        };
        axis.push_str(&format!("{label:<w$}", w = 6 * cell));
    }
    lines.push(Line::styled(axis.trim_end().to_string(), ctx.dim()));

    for (day, hours) in time.heatmap.iter().enumerate() {
        let mut spans = vec![Span::styled(format!("{} ", WEEKDAYS[day]), ctx.dim())];
        for (hour, &count) in hours.iter().enumerate() {
            // Cells fill in a diagonal wave from the top-left as the card appears.
            let wave = (day + hour) as f32 / (7 + 24) as f32;
            if count == 0 || ctx.progress < wave {
                let empty: String = std::iter::once(ctx.glyphs.empty)
                    .chain(std::iter::repeat_n(' ', cell - 1))
                    .collect();
                spans.push(Span::styled(empty, ctx.dim()));
                continue;
            }
            let level = (count * shades.len()).div_ceil(max).clamp(1, shades.len());
            let heat = along(
                &ctx.theme.heat,
                (level - 1) as f32 / (shades.len() - 1) as f32,
            );
            let text: String = std::iter::repeat_n(shades[level - 1], cell).collect();
            spans.push(Span::styled(text, Style::new().fg(heat)));
        }
        lines.push(Line::from(spans));
    }

    lines.push(Line::default());
    lines.push(Line::from(gradient(
        time.rhythm.title,
        &ctx.theme.title,
        true,
    )));
    lines.push(Line::styled(
        format!(
            "{:.1}% of your commands came after midnight, {:.1}% before 9am.",
            time.rhythm.night_percent, time.rhythm.morning_percent
        ),
        ctx.dim(),
    ));
    lines.push(Line::from(vec![
        Span::styled("Busiest hour ", ctx.text()),
        Span::styled(hour_label(time.peak_hour), ctx.strong(ctx.theme.accent)),
        Span::styled(", busiest day ", ctx.text()),
        Span::styled(
            WEEKDAY_NAMES[time.peak_weekday as usize],
            ctx.strong(ctx.theme.accent2),
        ),
        Span::styled(".", ctx.text()),
    ]));
    lines
}

/// Months as a column chart, rising as the card appears.
pub(super) fn your_year(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    const ROWS: usize = 4;
    let Some(time) = time(report) else {
        return Vec::new();
    };
    let max = time.by_month.iter().copied().max().unwrap_or(0).max(1);
    // Three-column bars with "Jan" labels when there's room, else narrower bars and "J".
    let column = match width {
        w if w >= 12 * 4 - 1 => 3,
        w if w >= 12 * 3 - 1 => 2,
        _ => 1,
    };

    let mut lines = Vec::new();
    for row in (0..ROWS).rev() {
        let mut spans = Vec::new();
        for (month, &count) in time.by_month.iter().enumerate() {
            let eighths = ((count * ROWS * 8) as f32 / max as f32 * ctx.eased()).ceil() as usize;
            let fill = eighths.saturating_sub(row * 8).min(8);
            let text: String = std::iter::repeat_n(ctx.glyphs.levels[fill], column).collect();
            let color = along(&ctx.theme.title, month as f32 / 11.0);
            if month > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(text, Style::new().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    let labels: Vec<String> = MONTHS
        .iter()
        .map(|m| {
            if column == 3 {
                m.to_string()
            } else {
                format!("{:<column$}", &m[..1])
            }
        })
        .collect();
    lines.push(Line::styled(labels.join(" "), ctx.dim()));

    let peak = time.peak_month as usize - 1;
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("Peak month: ", ctx.text()),
        Span::styled(MONTH_NAMES[peak], ctx.strong(ctx.theme.accent)),
        Span::styled(
            format!(
                ", {} command{}.",
                thousands(ctx.tween(time.by_month[peak])),
                plural_s(time.by_month[peak])
            ),
            ctx.text(),
        ),
    ]));
    lines
}

/// Your busiest day in big letters, then your longest streak as a row of days.
pub(super) fn big_days(report: &ShellReport, width: usize, ctx: &Ctx) -> Vec<Line<'static>> {
    let Some(time) = time(report) else {
        return Vec::new();
    };
    let busiest = &time.busiest_day;
    let date = busiest.date.strftime("%b %-d").to_string();

    let mut lines = vec![
        Line::styled("Your busiest day was", ctx.dim()),
        Line::default(),
    ];
    match figlet(&date, width) {
        Some(art) => lines.extend(
            art.iter()
                .map(|row| Line::from(gradient(row, &ctx.theme.title, true))),
        ),
        None => lines.push(Line::from(gradient(&date, &ctx.theme.title, true))),
    }
    let programs: Vec<_> = busiest
        .top_programs
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    lines.push(Line::from(vec![
        Span::styled(
            busiest.date.strftime("%A").to_string(),
            ctx.strong(ctx.theme.accent2),
        ),
        Span::styled(ctx.glyphs.separator.to_string(), ctx.dim()),
        Span::styled(
            thousands(ctx.tween(busiest.commands)),
            ctx.strong(ctx.theme.accent),
        ),
        Span::styled(
            format!(" command{}", plural_s(busiest.commands)),
            ctx.text(),
        ),
        Span::styled(
            if programs.is_empty() {
                String::new()
            } else {
                format!(", mostly {}", programs.join(", "))
            },
            ctx.dim(),
        ),
    ]));

    let streak = &time.longest_streak;
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("Longest streak: ", ctx.text()),
        Span::styled(
            format!(
                "{} day{}",
                ctx.tween(streak.days),
                if streak.days == 1 { "" } else { "s" }
            ),
            ctx.strong(ctx.theme.cool),
        ),
        Span::styled(
            if streak.days > 1 {
                format!(
                    " ({} {} {})",
                    streak.start.strftime("%b %-d"),
                    ctx.glyphs.arrow,
                    streak.end.strftime("%b %-d")
                )
            } else {
                String::new()
            },
            ctx.dim(),
        ),
    ]));
    // One mark per day of the streak, wrapping to fit.
    let days = ctx.tween(streak.days);
    let per_row = width.max(1);
    for start in (0..days).step_by(per_row) {
        let count = per_row.min(days - start);
        let spans: Vec<Span> = (start..start + count)
            .map(|i| {
                let t = i as f32 / streak.days.max(2).saturating_sub(1) as f32;
                Span::styled(
                    ctx.glyphs.day.to_string(),
                    Style::new().fg(along(&ctx.theme.title, t)),
                )
            })
            .collect();
        lines.push(Line::from(spans));
    }
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("You opened a shell on ", ctx.text()),
        Span::styled(
            thousands(ctx.tween(time.active_days)),
            ctx.strong(ctx.theme.accent),
        ),
        Span::styled(
            if time.active_days == 1 {
                " day."
            } else {
                " different days."
            },
            ctx.text(),
        ),
    ]));
    lines
}
