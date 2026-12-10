//! Finding and reading shell history files.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::cmdparse::Dialect;

mod bash;
mod fish;
mod nushell;
mod pwsh;
mod sqlite;
mod zsh;

pub use zsh::unmetafy;

/// Where a history came from: a shell, or a history tool like atuin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    /// PowerShell, via PSReadLine's history file.
    #[value(alias = "powershell")]
    Pwsh,
    /// atuin's SQLite database.
    Atuin,
    /// nushell's `history.txt` or `history.sqlite3`.
    #[value(alias = "nu")]
    Nushell,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Shell::Zsh => "zsh",
            Shell::Bash => "bash",
            Shell::Fish => "fish",
            Shell::Pwsh => "pwsh",
            Shell::Atuin => "atuin",
            Shell::Nushell => "nushell",
        }
    }

    /// The syntax its command lines are written in.
    pub fn dialect(self) -> Dialect {
        match self {
            Shell::Pwsh => Dialect::PowerShell,
            Shell::Nushell => Dialect::Nushell,
            Shell::Zsh | Shell::Bash | Shell::Fish | Shell::Atuin => Dialect::Posix,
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
    /// How long the command ran (zsh extended history, atuin, nushell sqlite).
    pub duration: Option<SignedDuration>,
    /// The command's exit status (atuin, nushell sqlite).
    pub exit_code: Option<i32>,
    /// The directory it ran in (atuin, nushell sqlite).
    pub cwd: Option<String>,
    /// Set by [`mark_duplicates`] when another source already recorded this command.
    pub duplicate: bool,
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

/// Parses a text history file in `shell`'s format.
///
/// Entries without a timestamp take the time of the closest earlier entry that has one, since
/// history files are written in order. Entries before the first timestamp keep `time: None`.
///
/// atuin (and nushell's SQLite history) are databases; read them with [`load`].
pub fn parse<R: BufRead>(shell: Shell, reader: R) -> io::Result<Vec<Entry>> {
    let mut entries = match shell {
        Shell::Zsh => zsh::parse(reader)?,
        Shell::Bash => bash::parse(reader)?,
        Shell::Fish => fish::parse(reader)?,
        Shell::Pwsh => pwsh::parse(reader)?,
        Shell::Nushell => nushell::parse(reader)?,
        Shell::Atuin => {
            return Err(io::Error::other(
                "atuin history is a database; read it with sources::load",
            ));
        }
    };
    infer_times(&mut entries);
    Ok(entries)
}

/// Reads and parses the history at `path`, text file or SQLite database.
pub fn load(path: &Path, shell: Shell) -> io::Result<History> {
    let mut file = File::open(path)?;
    let modified = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| Timestamp::try_from(t).ok());
    let entries = if is_sqlite(&mut file)? {
        drop(file);
        let mut entries = sqlite::load(path, shell)?;
        infer_times(&mut entries);
        entries
    } else {
        parse(shell, BufReader::new(File::open(path)?))?
    };
    Ok(History {
        shell,
        path: path.to_path_buf(),
        entries,
        modified,
    })
}

fn is_sqlite(file: &mut File) -> io::Result<bool> {
    let mut magic = [0u8; 16];
    let read = file.read(&mut magic)?;
    Ok(read == magic.len() && &magic == sqlite::MAGIC)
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

/// Guesses which shell wrote a file: from its contents, then its name and folder.
pub fn sniff(path: &Path) -> io::Result<Option<Shell>> {
    let mut file = File::open(path)?;
    if is_sqlite(&mut file)? {
        drop(file);
        return sqlite::sniff(path);
    }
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
        if line.starts_with("- cmd: ") {
            return Ok(Some(Shell::Fish));
        }
    }
    let lower = |p: Option<&std::ffi::OsStr>| {
        p.map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let name = lower(path.file_name());
    let folder = lower(path.parent().and_then(Path::file_name));
    Ok(if name.contains("zsh") || name == ".histfile" {
        Some(Shell::Zsh)
    } else if name.contains("bash") {
        Some(Shell::Bash)
    } else if name.contains("fish") {
        Some(Shell::Fish)
    } else if folder == "psreadline" || name.ends_with("_history.txt") {
        Some(Shell::Pwsh)
    } else if folder == "nushell" {
        Some(Shell::Nushell)
    } else {
        None
    })
}

/// The directories history files live under. Built from the real environment by
/// [`Locations::from_env`]; tests build their own.
#[derive(Debug, Clone, Default)]
pub struct Locations {
    pub home: Option<PathBuf>,
    /// The platform's config directory: `~/Library/Application Support` on macOS,
    /// `%APPDATA%` on Windows, `$XDG_CONFIG_HOME` on Linux. nushell keeps its history here.
    pub config_dir: Option<PathBuf>,
}

impl Locations {
    pub fn from_env() -> Self {
        Self {
            home: std::env::home_dir(),
            config_dir: dirs::config_dir(),
        }
    }
}

/// Finds the history files that exist on this machine.
///
/// `var` looks up environment variables; it is a parameter so tests can supply their own.
/// `$HISTFILE` is only visible when the shell exports it, which most setups don't, so the
/// default locations are always checked as well.
pub fn discover(
    locations: &Locations,
    var: impl Fn(&str) -> Option<OsString>,
) -> Vec<(PathBuf, Shell)> {
    let home = locations.home.as_deref();
    let xdg = |name: &str, fallback: &[&str]| {
        var(name)
            .map(PathBuf::from)
            .or_else(|| home.map(|h| fallback.iter().fold(h.to_path_buf(), |p, f| p.join(f))))
    };
    let data_home = xdg("XDG_DATA_HOME", &[".local", "share"]);
    let config_home = xdg("XDG_CONFIG_HOME", &[".config"]);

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
    if let Some(data) = &data_home {
        candidates.push((data.join("fish").join("fish_history"), Some(Shell::Fish)));
        candidates.push((data.join("atuin").join("history.db"), Some(Shell::Atuin)));
    }

    // PSReadLine keeps one file per host: ConsoleHost_history.txt, plus e.g. the VS Code host's.
    let mut psreadline_dirs = Vec::new();
    if let Some(appdata) = var("APPDATA") {
        psreadline_dirs.push(
            ["Microsoft", "Windows", "PowerShell", "PSReadLine"]
                .iter()
                .fold(PathBuf::from(appdata), |p, f| p.join(f)),
        );
    }
    if let Some(data) = &data_home {
        psreadline_dirs.push(data.join("powershell").join("PSReadLine"));
    }
    for dir in psreadline_dirs {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<_> = read_dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with("_history.txt"))
            })
            .collect();
        files.sort();
        candidates.extend(files.into_iter().map(|p| (p, Some(Shell::Pwsh))));
    }

    for config in [config_home, locations.config_dir.clone()]
        .into_iter()
        .flatten()
    {
        let nu = config.join("nushell");
        candidates.push((nu.join("history.sqlite3"), Some(Shell::Nushell)));
        candidates.push((nu.join("history.txt"), Some(Shell::Nushell)));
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

/// How close two timestamps must be (in seconds) for the same command to count as one run.
const DUPLICATE_WINDOW_SECS: i64 = 2;

/// Marks commands that more than one source recorded, such as zsh's history file and atuin,
/// which both see every command typed in zsh. Returns how many were marked.
///
/// atuin wins ties because it also records the directory and exit status. Only entries with
/// their own timestamp can be matched; entries within one file are never duplicates of each
/// other.
pub fn mark_duplicates(histories: &mut [History]) -> usize {
    let mut order: Vec<usize> = (0..histories.len()).collect();
    order.sort_by_key(|&i| histories[i].shell != Shell::Atuin);

    let mut seen: HashMap<String, Vec<i64>> = HashMap::new();
    let mut marked = 0;
    for i in order {
        let mut added = Vec::new();
        for entry in &mut histories[i].entries {
            let Some(time) = entry.time.filter(|_| !entry.time_inferred) else {
                continue;
            };
            let secs = time.as_second();
            let key = entry.raw.trim();
            let near = |times: &Vec<i64>| {
                times
                    .iter()
                    .any(|&t| (t - secs).abs() <= DUPLICATE_WINDOW_SECS)
            };
            if seen.get(key).is_some_and(near) {
                entry.duplicate = true;
                marked += 1;
            } else {
                added.push((key.to_string(), secs));
            }
        }
        for (key, secs) in added {
            seen.entry(key).or_default().push(secs);
        }
    }
    marked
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

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn discover_finds_every_kind_of_history_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let appdata = dir.path().join("appdata");
        let config = dir.path().join("platform-config");

        write(&home.join(".zsh_history"), ": 1767225600:0;ls\n");
        write(&home.join(".bash_history"), ""); // empty: ignored
        let data = home.join(".local").join("share");
        write(&data.join("fish").join("fish_history"), "- cmd: ls\n");
        let psreadline = ["Microsoft", "Windows", "PowerShell", "PSReadLine"]
            .iter()
            .fold(appdata.clone(), |p, f| p.join(f));
        write(&psreadline.join("ConsoleHost_history.txt"), "dir\n");
        write(
            &psreadline.join("Visual Studio Code Host_history.txt"),
            "dir\n",
        );
        write(&psreadline.join("notes.txt"), "not history\n");
        write(&config.join("nushell").join("history.txt"), "ls\n");

        let histfile = home.join(".zsh_history").into_os_string();
        let appdata_var = appdata.clone().into_os_string();
        let locations = Locations {
            home: Some(home.clone()),
            config_dir: Some(config.clone()),
        };
        let found = discover(&locations, |k| match k {
            "HISTFILE" => Some(histfile.clone()),
            "APPDATA" => Some(appdata_var.clone()),
            _ => None,
        });

        assert_eq!(
            found,
            vec![
                (home.join(".zsh_history"), Shell::Zsh),
                (data.join("fish").join("fish_history"), Shell::Fish),
                (psreadline.join("ConsoleHost_history.txt"), Shell::Pwsh),
                (
                    psreadline.join("Visual Studio Code Host_history.txt"),
                    Shell::Pwsh
                ),
                (config.join("nushell").join("history.txt"), Shell::Nushell),
            ]
        );
    }

    #[test]
    fn sniffs_formats() {
        let dir = tempfile::tempdir().unwrap();
        let check = |name: &str, contents: &str, expected: Option<Shell>| {
            let path = dir.path().join(name);
            write(&path, contents);
            assert_eq!(sniff(&path).unwrap(), expected, "{name}");
        };
        check("a", ": 1767225600:0;ls\n", Some(Shell::Zsh));
        check("b", "#1767225600\nls\n", Some(Shell::Bash));
        check("c", "- cmd: ls\n  when: 1767225600\n", Some(Shell::Fish));
        check("ConsoleHost_history.txt", "dir\n", Some(Shell::Pwsh));
        check("mystery", "ls\n", None);
    }

    fn history(shell: Shell, entries: &[(&str, i64)]) -> History {
        History {
            shell,
            path: PathBuf::new(),
            entries: entries
                .iter()
                .map(|&(raw, secs)| Entry {
                    raw: raw.to_string(),
                    time: ts(secs),
                    ..Entry::default()
                })
                .collect(),
            modified: None,
        }
    }

    #[test]
    fn marks_commands_seen_by_two_sources() {
        let mut histories = vec![
            history(
                Shell::Zsh,
                &[("git status", 100), ("ls", 200), ("git status", 300)],
            ),
            history(Shell::Atuin, &[("git status", 101), ("make", 250)]),
        ];
        assert_eq!(mark_duplicates(&mut histories), 1);
        // atuin keeps its copy; zsh's copy one second earlier is the duplicate.
        assert!(histories[0].entries[0].duplicate);
        assert!(!histories[0].entries[2].duplicate);
        assert!(histories[1].entries.iter().all(|e| !e.duplicate));
    }

    #[test]
    fn repeats_within_one_file_are_not_duplicates() {
        let mut histories = vec![history(Shell::Zsh, &[("ls", 100), ("ls", 100)])];
        assert_eq!(mark_duplicates(&mut histories), 0);
    }
}
