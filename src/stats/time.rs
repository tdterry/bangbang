//! When you typed: the weekday × hour heatmap, months, busiest day, streak, and rhythm.

use std::collections::{BTreeMap, HashMap};

use jiff::civil::{Date, DateTime};
use serde::Serialize;

use super::{Counted, Ranked, rank};

#[derive(Debug, Serialize)]
pub struct TimeStats {
    /// Commands with their own timestamp. Every number below counts only these.
    pub dated_commands: usize,
    /// Commands by weekday (Monday first) and hour of the day.
    pub heatmap: [[usize; 24]; 7],
    /// Commands per month, January first.
    pub by_month: [usize; 12],
    /// Busiest hour of the day, 0–23.
    pub peak_hour: u8,
    /// Busiest weekday, 0 = Monday.
    pub peak_weekday: u8,
    /// Share of commands typed on Saturday or Sunday.
    pub weekend_percent: f64,
    /// Busiest month, 1–12.
    pub peak_month: u8,
    /// Days with at least one command.
    pub active_days: usize,
    pub busiest_day: BusiestDay,
    pub longest_streak: Streak,
    pub rhythm: Rhythm,
}

#[derive(Debug, Serialize)]
pub struct BusiestDay {
    pub date: Date,
    pub commands: usize,
    /// What you ran most that day; `percent` is of that day's programs.
    pub top_programs: Vec<Ranked>,
}

/// The longest run of consecutive days with at least one command.
#[derive(Debug, Serialize, PartialEq)]
pub struct Streak {
    pub days: usize,
    pub start: Date,
    pub end: Date,
}

/// What time of day you're at the keyboard.
#[derive(Debug, Serialize)]
pub struct Rhythm {
    pub title: &'static str,
    /// Share of commands between midnight and 5am.
    pub night_percent: f64,
    /// Share of commands between 5am and 9am.
    pub morning_percent: f64,
}

/// Night owls type at least this share of their commands between midnight and 5am.
const NIGHT_OWL_PERCENT: f64 = 15.0;
/// Early birds type at least this share between 5am and 9am.
const EARLY_BIRD_PERCENT: f64 = 20.0;

pub(super) fn build(counted: &[Counted]) -> Option<TimeStats> {
    let dated: Vec<(DateTime, &Counted)> = counted
        .iter()
        .filter_map(|c| c.when.map(|w| (w, c)))
        .collect();
    if dated.is_empty() {
        return None;
    }

    let mut heatmap = [[0usize; 24]; 7];
    let mut by_month = [0usize; 12];
    let mut per_day: BTreeMap<Date, usize> = BTreeMap::new();
    for (when, _) in &dated {
        let weekday = when.weekday().to_monday_zero_offset() as usize;
        heatmap[weekday][when.hour() as usize] += 1;
        by_month[(when.month() - 1) as usize] += 1;
        *per_day.entry(when.date()).or_default() += 1;
    }

    let by_hour: Vec<usize> = (0..24)
        .map(|h| heatmap.iter().map(|d| d[h]).sum())
        .collect();
    let by_weekday: Vec<usize> = heatmap.iter().map(|d| d.iter().sum()).collect();

    Some(TimeStats {
        dated_commands: dated.len(),
        heatmap,
        by_month,
        peak_hour: first_max(&by_hour) as u8,
        peak_weekday: first_max(&by_weekday) as u8,
        weekend_percent: super::percent(by_weekday[5] + by_weekday[6], dated.len()),
        peak_month: first_max(&by_month) as u8 + 1,
        active_days: per_day.len(),
        busiest_day: busiest_day(&per_day, &dated),
        longest_streak: longest_streak(per_day.keys().copied()),
        rhythm: rhythm(&by_hour, dated.len()),
    })
}

/// The index of the largest value; the earliest one on ties.
fn first_max(values: &[usize]) -> usize {
    let mut best = 0;
    for (i, &v) in values.iter().enumerate() {
        if v > values[best] {
            best = i;
        }
    }
    best
}

fn busiest_day(per_day: &BTreeMap<Date, usize>, dated: &[(DateTime, &Counted)]) -> BusiestDay {
    // BTreeMap iterates in date order, so `>` keeps the earliest day on ties.
    let (mut date, mut commands) = per_day
        .iter()
        .next()
        .map(|(d, n)| (*d, *n))
        .expect("at least one dated command");
    for (&d, &n) in per_day {
        if n > commands {
            date = d;
            commands = n;
        }
    }

    let mut programs: HashMap<String, usize> = HashMap::new();
    for command in dated
        .iter()
        .filter(|(when, _)| when.date() == date)
        .flat_map(|(_, c)| &c.commands)
    {
        *programs.entry(command.program.clone()).or_default() += 1;
    }
    let total = programs.values().sum();
    BusiestDay {
        date,
        commands,
        top_programs: rank(
            programs.into_iter().map(|(p, n)| (p, n, total)).collect(),
            3,
        ),
    }
}

/// `days` must be sorted and unique.
fn longest_streak(days: impl IntoIterator<Item = Date>) -> Streak {
    let mut days = days.into_iter();
    let first = days.next().expect("at least one active day");
    let mut best = Streak {
        days: 1,
        start: first,
        end: first,
    };
    let mut current = Streak {
        days: 1,
        start: first,
        end: first,
    };
    for day in days {
        if current.end.tomorrow().ok() == Some(day) {
            current.days += 1;
            current.end = day;
        } else {
            current = Streak {
                days: 1,
                start: day,
                end: day,
            };
        }
        if current.days > best.days {
            best = Streak { ..current };
        }
    }
    best
}

fn rhythm(by_hour: &[usize], total: usize) -> Rhythm {
    let share = |hours: std::ops::Range<usize>| super::percent(by_hour[hours].iter().sum(), total);
    let night_percent = share(0..5);
    let morning_percent = share(5..9);
    let title = if night_percent >= NIGHT_OWL_PERCENT {
        "Night Owl"
    } else if morning_percent >= EARLY_BIRD_PERCENT {
        "Early Bird"
    } else {
        match first_max(by_hour) {
            9..=17 => "Nine-to-Fiver",
            18..=23 => "Evening Hacker",
            _ => "Steady Typist",
        }
    };
    Rhythm {
        title,
        night_percent,
        morning_percent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aliases::Aliases;
    use crate::cmdparse::{self, Dialect};
    use jiff::civil::{date, datetime};

    fn counted(entries: &[(DateTime, &str)]) -> Vec<Counted<'static>> {
        entries
            .iter()
            .map(|&(when, line)| Counted {
                when: Some(when),
                cwd: None,
                commands: cmdparse::parse(line, Dialect::Posix, &Aliases::default()),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn builds_time_stats() {
        let c = counted(&[
            (datetime(2026, 3, 2, 9, 0, 0, 0), "git status"), // Monday
            (datetime(2026, 3, 3, 1, 30, 0, 0), "vim a && git add a"), // Tuesday, 1:30am
            (datetime(2026, 3, 3, 9, 15, 0, 0), "git commit"),
            (datetime(2026, 3, 4, 23, 0, 0, 0), "ls"),
            (datetime(2026, 7, 10, 9, 0, 0, 0), "make"),
        ]);
        let stats = build(&c).unwrap();
        assert_eq!(stats.dated_commands, 5);
        assert_eq!(stats.heatmap[0][9], 1);
        assert_eq!(stats.heatmap[1][1], 1);
        assert_eq!(stats.by_month[2], 4);
        assert_eq!(stats.peak_month, 3);
        assert_eq!(stats.peak_hour, 9);
        assert_eq!(stats.peak_weekday, 1);
        assert_eq!(stats.active_days, 4);
        assert_eq!(stats.busiest_day.date, date(2026, 3, 3));
        assert_eq!(stats.busiest_day.commands, 2);
        assert_eq!(stats.busiest_day.top_programs[0].name, "git");
        assert_eq!(
            stats.longest_streak,
            Streak {
                days: 3,
                start: date(2026, 3, 2),
                end: date(2026, 3, 4)
            }
        );
        // 1 of 5 commands after midnight is 20%: a night owl.
        assert_eq!(stats.rhythm.title, "Night Owl");
        assert_eq!(stats.rhythm.night_percent, 20.0);
    }

    #[test]
    fn streaks_cross_month_and_year_boundaries() {
        let streak = longest_streak([
            date(2026, 1, 30),
            date(2026, 1, 31),
            date(2026, 2, 1),
            date(2026, 2, 3),
        ]);
        assert_eq!(streak.days, 3);
        assert_eq!(streak.end, date(2026, 2, 1));
    }

    #[test]
    fn day_people_get_a_daytime_title() {
        let mut by_hour = vec![0; 24];
        by_hour[14] = 10;
        assert_eq!(rhythm(&by_hour, 10).title, "Nine-to-Fiver");
        by_hour[20] = 30;
        assert_eq!(rhythm(&by_hour, 40).title, "Evening Hacker");
        by_hour[6] = 20;
        assert_eq!(rhythm(&by_hour, 60).title, "Early Bird");
    }

    #[test]
    fn no_dated_commands_means_no_time_stats() {
        let c = vec![Counted {
            when: None,
            cwd: None,
            commands: vec![],
            ..Default::default()
        }];
        assert!(build(&c).is_none());
    }
}
