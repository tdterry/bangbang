//! nushell's plain-text history (`history.txt`): one command per line, no timestamps.
//!
//! reedline, nushell's line editor, writes a newline inside a command as the literal `<\n>`.
//! nushell's SQLite history is read by the `sqlite` module.

use std::io::{self, BufRead};

use super::{Entry, Lines};

const NEWLINE_ESCAPE: &str = "<\\n>";

pub(super) fn parse<R: BufRead>(reader: R) -> io::Result<Vec<Entry>> {
    let mut lines = Lines::new(reader);
    let mut entries = Vec::new();
    while let Some(bytes) = lines.next_line()? {
        let line = String::from_utf8_lossy(&bytes);
        if line.trim().is_empty() {
            continue;
        }
        entries.push(Entry {
            raw: line.replace(NEWLINE_ESCAPE, "\n"),
            ..Entry::default()
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_newlines() {
        let entries = parse("ls\nif true {<\\n>  print hi<\\n>}\n".as_bytes()).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].raw, "if true {\n  print hi\n}");
    }
}
