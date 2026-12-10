//! bash history: one command per line, each optionally preceded by a `#<epoch>` line when
//! `HISTTIMEFORMAT` is set.
//!
//! Like bash itself without `lithist`, every line is its own command; a line that follows
//! another command line (rather than a timestamp) has no timestamp of its own.

use std::io::{self, BufRead};

use jiff::Timestamp;

use super::{Entry, Lines};

/// Parses a `#1746481464` timestamp line. Short numbers like `#1` are ordinary comments.
pub(super) fn timestamp_line(line: &str) -> Option<Timestamp> {
    let digits = line.strip_prefix('#')?;
    if digits.len() < 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Timestamp::from_second(digits.parse().ok()?).ok()
}

pub(super) fn parse<R: BufRead>(reader: R) -> io::Result<Vec<Entry>> {
    let mut lines = Lines::new(reader);
    let mut entries = Vec::new();
    let mut next_time = None;

    while let Some(bytes) = lines.next_line()? {
        let line = String::from_utf8_lossy(&bytes);
        if let Some(ts) = timestamp_line(&line) {
            next_time = Some(ts);
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        entries.push(Entry {
            raw: line.into_owned(),
            time: next_time.take(),
            ..Entry::default()
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_timestamps_with_the_next_line() {
        let input = "#1767225600\nls\n#1767225660\ngit status\nmake\n";
        let entries = parse(input.as_bytes()).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0].time,
            Some(Timestamp::from_second(1767225600).unwrap())
        );
        assert_eq!(entries[1].raw, "git status");
        assert_eq!(
            entries[1].time,
            Some(Timestamp::from_second(1767225660).unwrap())
        );
        assert_eq!(entries[2].raw, "make");
        assert_eq!(entries[2].time, None);
    }

    #[test]
    fn short_hash_lines_are_commands() {
        assert!(timestamp_line("#1").is_none());
        assert!(timestamp_line("#1767225600").is_some());
        assert!(timestamp_line("#17672256x0").is_none());
    }
}
