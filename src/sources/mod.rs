//! Finding and reading shell history files.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

mod bash;
mod zsh;

pub use zsh::unmetafy;

/// The shell that wrote a history file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    Zsh,
    Bash,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Shell::Zsh => "zsh",
            Shell::Bash => "bash",
        }
    }
}

/// One command line as the shell recorded it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    /// The full command line. Multi-line commands keep their newlines.
    pub raw: String,
    /// When the command ran, if known.
    pub time: Option<Timestamp>,
    /// True when `time` was copied from the previous entry because this one had none.
    pub time_inferred: bool,
    /// How long the command ran (zsh extended history only).
    pub duration: Option<SignedDuration>,
}

/// Every entry read from one history file.
#[derive(Debug, Clone)]
pub struct History {
    pub shell: Shell,
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    /// When the file was last written. Bounds the dates of entries that have no timestamp.
    pub modified: Option<Timestamp>,
}

impl History {
    /// Whether any entry in the file carries a timestamp.
    pub fn has_timestamps(&self) -> bool {
        self.entries.iter().any(|e| e.time.is_some())
    }
}

/// Parses history in `shell`'s format.
///
/// Entries without a timestamp take the time of the closest earlier entry that has one, since
/// history files are written in order. Entries before the first timestamp keep `time: None`.
pub fn parse<R: BufRead>(shell: Shell, reader: R) -> io::Result<Vec<Entry>> {
    let mut entries = match shell {
        Shell::Zsh => zsh::parse(reader)?,
        Shell::Bash => bash::parse(reader)?,
    };
    infer_times(&mut entries);
    Ok(entries)
}

/// Reads and parses the history file at `path`.
pub fn load(path: &Path, shell: Shell) -> io::Result<History> {
    let file = File::open(path)?;
    let modified = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| Timestamp::try_from(t).ok());
    let entries = parse(shell, BufReader::new(file))?;
    Ok(History {
        shell,
        path: path.to_path_buf(),
        entries,
        modified,
    })
}

fn infer_times(entries: &mut [Entry]) {
    let mut last = None;
    for entry in entries {
        match entry.time {
            Some(t) => last = Some(t),
            None => {
                if let Some(t) = last {
                    entry.time = Some(t);
                    entry.time_inferred = true;
                }
            }
        }
    }
}

/// Guesses which shell wrote a file from its first few kilobytes, then from its name.
pub fn sniff(path: &Path) -> io::Result<Option<Shell>> {
    let mut head = Vec::new();
    File::open(path)?.take(8192).read_to_end(&mut head)?;
    let text = String::from_utf8_lossy(&head);
    for line in text.lines() {
        if zsh::is_extended_header(line) {
            return Ok(Some(Shell::Zsh));
        }
        if bash::timestamp_line(line).is_some() {
            return Ok(Some(Shell::Bash));
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Ok(if name.contains("zsh") || name == ".histfile" {
        Some(Shell::Zsh)
    } else if name.contains("bash") {
        Some(Shell::Bash)
    } else {
        None
    })
}

/// Finds the history files that exist on this machine.
///
/// `var` looks up environment variables; it is a parameter so tests can supply their own.
/// `$HISTFILE` is only visible when the shell exports it, which most setups don't, so the
/// default locations are always checked as well.
pub fn discover(
    home: Option<&Path>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Vec<(PathBuf, Shell)> {
    let mut candidates: Vec<(PathBuf, Option<Shell>)> = Vec::new();
    if let Some(histfile) = var("HISTFILE") {
        candidates.push((PathBuf::from(histfile), None));
    }
    if let Some(zdotdir) = var("ZDOTDIR") {
        candidates.push((
            PathBuf::from(zdotdir).join(".zsh_history"),
            Some(Shell::Zsh),
        ));
    }
    if let Some(home) = home {
        candidates.push((home.join(".zsh_history"), Some(Shell::Zsh)));
        candidates.push((home.join(".histfile"), Some(Shell::Zsh)));
        candidates.push((home.join(".bash_history"), Some(Shell::Bash)));
    }

    let mut seen = Vec::new();
    let mut found = Vec::new();
    for (path, shell) in candidates {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.contains(&key) {
            continue;
        }
        let shell = match shell {
            Some(shell) => shell,
            None => match sniff(&path) {
                Ok(Some(shell)) => shell,
                _ => continue,
            },
        };
        seen.push(key);
        found.push((path, shell));
    }
    found
}

/// Shortens a path under `home` to start with `~`.
pub fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Reads lines as raw bytes, without the line ending, and drops a UTF-8 byte order mark.
///
/// History files are not guaranteed to be valid UTF-8 (zsh's in particular), so callers decode
/// each line themselves.
pub(crate) struct Lines<R> {
    reader: R,
    first: bool,
}

impl<R: BufRead> Lines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            first: true,
        }
    }

    pub(crate) fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut buf = Vec::new();
        if self.reader.read_until(b'\n', &mut buf)? == 0 {
            return Ok(None);
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        if self.first {
            self.first = false;
            if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
                buf.drain(..3);
            }
        }
        Ok(Some(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64) -> Option<Timestamp> {
        Some(Timestamp::from_second(secs).unwrap())
    }

    #[test]
    fn infers_missing_times_from_the_previous_entry() {
        let input = "plain-before\n: 1767225600:0;dated\nplain-after\n";
        let entries = parse(Shell::Zsh, input.as_bytes()).unwrap();
        assert_eq!(entries[0].time, None);
        assert_eq!(entries[1].time, ts(1767225600));
        assert!(!entries[1].time_inferred);
        assert_eq!(entries[2].time, ts(1767225600));
        assert!(entries[2].time_inferred);
    }

    #[test]
    fn strips_bom_and_crlf() {
        let input = b"\xEF\xBB\xBFls -la\r\ngit status\r\n";
        let entries = parse(Shell::Bash, &input[..]).unwrap();
        let raws: Vec<_> = entries.iter().map(|e| e.raw.as_str()).collect();
        assert_eq!(raws, ["ls -la", "git status"]);
    }

    #[test]
    fn display_path_uses_tilde() {
        let home = Path::new("/home/me");
        assert_eq!(
            display_path(&home.join(".zsh_history"), Some(home)),
            format!("~{MAIN_SEPARATOR}.zsh_history")
        );
        assert_eq!(display_path(Path::new("/etc/x"), Some(home)), "/etc/x");
    }

    #[test]
    fn discover_finds_existing_files_once() {
        let dir = std::env::temp_dir().join(format!("bangbang-discover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".zsh_history"), ": 1767225600:0;ls\n").unwrap();
        std::fs::write(dir.join(".bash_history"), "").unwrap(); // empty: ignored
        let histfile = dir.join(".zsh_history").into_os_string();

        let found = discover(Some(&dir), |k| (k == "HISTFILE").then(|| histfile.clone()));
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(found, vec![(dir.join(".zsh_history"), Shell::Zsh)]);
    }
}
