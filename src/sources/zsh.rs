//! zsh history: plain lines, or `: <start>:<elapsed>;<command>` with `EXTENDED_HISTORY`.

use std::io::{self, BufRead};

use jiff::{SignedDuration, Timestamp};

use super::{Entry, Lines};

/// zsh's marker byte for "the next byte was XORed with 0x20".
const META: u8 = 0x83;

/// Reverses zsh's "metafication" of history bytes.
///
/// zsh stores bytes 0x83–0xA2 (and NUL) as `0x83` followed by the byte XOR 0x20. Most of those
/// bytes appear inside UTF-8 sequences, so non-ASCII commands are garbled until this runs.
pub fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&b) = iter.next() {
        if b == META {
            if let Some(&next) = iter.next() {
                out.push(next ^ 0x20);
            }
        } else {
            out.push(b);
        }
    }
    out
}

pub(super) fn is_extended_header(line: &str) -> bool {
    split_header(line).is_some()
}

/// Splits `: 1746481464:0;git status` into its start time, elapsed seconds, and command.
fn split_header(line: &str) -> Option<(i64, i64, &str)> {
    let rest = line.strip_prefix(": ")?;
    let (start, rest) = rest.split_once(':')?;
    let (elapsed, command) = rest.split_once(';')?;
    Some((start.parse().ok()?, elapsed.parse().ok()?, command))
}

fn new_entry(line: &str) -> Entry {
    match split_header(line) {
        Some((start, elapsed, command)) => Entry {
            raw: command.to_string(),
            time: Timestamp::from_second(start).ok(),
            duration: Some(SignedDuration::from_secs(elapsed)),
            ..Entry::default()
        },
        None => Entry {
            raw: line.to_string(),
            ..Entry::default()
        },
    }
}

pub(super) fn parse<R: BufRead>(reader: R) -> io::Result<Vec<Entry>> {
    let mut lines = Lines::new(reader);
    let mut entries = Vec::new();
    // A command whose last line ended in `\`, waiting for its next line.
    let mut pending: Option<Entry> = None;

    while let Some(bytes) = lines.next_line()? {
        let line = String::from_utf8_lossy(&unmetafy(&bytes)).into_owned();
        let mut entry = match pending.take() {
            Some(mut entry) => {
                entry.raw.push('\n');
                entry.raw.push_str(&line);
                entry
            }
            None => new_entry(&line),
        };
        // zsh writes a newline inside a command as `\` + newline.
        if entry.raw.ends_with('\\') {
            entry.raw.pop();
            pending = Some(entry);
            continue;
        }
        push(&mut entries, entry);
    }
    if let Some(entry) = pending {
        push(&mut entries, entry);
    }
    Ok(entries)
}

fn push(entries: &mut Vec<Entry>, entry: Entry) {
    if !entry.raw.trim().is_empty() {
        entries.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(s: &str) -> Vec<Entry> {
        parse(s.as_bytes()).unwrap()
    }

    #[test]
    fn parses_extended_lines() {
        let entries = parse_str(": 1767225600:12;cargo build\n");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].raw, "cargo build");
        assert_eq!(
            entries[0].time,
            Some(Timestamp::from_second(1767225600).unwrap())
        );
        assert_eq!(entries[0].duration, Some(SignedDuration::from_secs(12)));
    }

    #[test]
    fn parses_plain_lines() {
        let entries = parse_str("ls\n\ngit status\n");
        let raws: Vec<_> = entries.iter().map(|e| e.raw.as_str()).collect();
        assert_eq!(raws, ["ls", "git status"]);
        assert_eq!(entries[0].time, None);
    }

    #[test]
    fn joins_multiline_commands() {
        let entries =
            parse_str(": 1767225600:0;for f in *; do\\\n  echo $f\\\ndone\n: 1767225601:0;ls\n");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].raw, "for f in *; do\n  echo $f\ndone");
        assert_eq!(entries[1].raw, "ls");
    }

    #[test]
    fn a_colon_command_is_not_a_header() {
        let entries = parse_str(": not a header\n");
        assert_eq!(entries[0].raw, ": not a header");
        assert_eq!(entries[0].time, None);
    }

    #[test]
    fn unmetafies_non_ascii() {
        // "é" is C3 A9 in UTF-8; zsh stores A9 as 83 89 (0xA9 ^ 0x20 = 0x89).
        let stored = b": 1767225600:0;echo caf\xC3\x83\x89\n";
        let entries = parse(&stored[..]).unwrap();
        assert_eq!(entries[0].raw, "echo café");
    }
}
