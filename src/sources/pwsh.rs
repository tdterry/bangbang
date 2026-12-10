//! PowerShell history from PSReadLine: one command per line, no timestamps.
//!
//! A multi-line command is written with a backtick at the end of every line but its last.

use std::io::{self, BufRead};

use super::{Entry, Lines};

pub(super) fn parse<R: BufRead>(reader: R) -> io::Result<Vec<Entry>> {
    let mut lines = Lines::new(reader);
    let mut entries = Vec::new();
    let mut pending: Option<String> = None;

    while let Some(bytes) = lines.next_line()? {
        let line = String::from_utf8_lossy(&bytes);
        let mut command = match pending.take() {
            Some(mut command) => {
                command.push('\n');
                command.push_str(&line);
                command
            }
            None => line.into_owned(),
        };
        if command.ends_with('`') {
            command.pop();
            pending = Some(command);
            continue;
        }
        push(&mut entries, command);
    }
    if let Some(command) = pending {
        push(&mut entries, command);
    }
    Ok(entries)
}

fn push(entries: &mut Vec<Entry>, raw: String) {
    if !raw.trim().is_empty() {
        entries.push(Entry {
            raw,
            ..Entry::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_backtick_continuations() {
        let input = "Get-ChildItem\r\nGet-Process |`\r\n  Sort-Object CPU`\r\n\r\ngit status\r\n";
        let entries = parse(input.as_bytes()).unwrap();
        let raws: Vec<_> = entries.iter().map(|e| e.raw.as_str()).collect();
        assert_eq!(
            raws,
            [
                "Get-ChildItem",
                "Get-Process |\n  Sort-Object CPU\n",
                "git status"
            ]
        );
        assert!(entries.iter().all(|e| e.time.is_none()));
    }
}
