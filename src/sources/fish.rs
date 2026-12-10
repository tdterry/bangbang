//! fish history: a YAML-like list, one entry per command.
//!
//! ```text
//! - cmd: git status
//!   when: 1767225600
//!   paths:
//!     - src/main.rs
//! ```
//!
//! In `cmd`, fish writes a newline as `\n` and a backslash as `\\`.

use std::io::{self, BufRead};

use jiff::Timestamp;

use super::{Entry, Lines};

pub(super) fn parse<R: BufRead>(reader: R) -> io::Result<Vec<Entry>> {
    let mut lines = Lines::new(reader);
    let mut entries: Vec<Entry> = Vec::new();

    while let Some(bytes) = lines.next_line()? {
        let line = String::from_utf8_lossy(&bytes);
        if let Some(command) = line.strip_prefix("- cmd: ") {
            entries.push(Entry {
                raw: unescape(command),
                ..Entry::default()
            });
        } else if let Some(when) = line.trim_start().strip_prefix("when: ")
            && let Some(entry) = entries.last_mut()
        {
            entry.time = when
                .trim()
                .parse()
                .ok()
                .and_then(|s| Timestamp::from_second(s).ok());
        }
    }
    entries.retain(|e| !e.raw.trim().is_empty());
    Ok(entries)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_entries_with_times_and_paths() {
        let input = "- cmd: git status\n  when: 1767225600\n- cmd: vim src/main.rs\n  when: 1767225660\n  paths:\n    - src/main.rs\n";
        let entries = parse(input.as_bytes()).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].raw, "git status");
        assert_eq!(
            entries[0].time,
            Some(Timestamp::from_second(1767225600).unwrap())
        );
        assert_eq!(entries[1].raw, "vim src/main.rs");
    }

    #[test]
    fn unescapes_newlines_and_backslashes() {
        let input = "- cmd: for f in *\\n  echo $f\\nend\n- cmd: echo C:\\\\temp\n";
        let entries = parse(input.as_bytes()).unwrap();
        assert_eq!(entries[0].raw, "for f in *\n  echo $f\nend");
        assert_eq!(entries[1].raw, "echo C:\\temp");
    }
}
