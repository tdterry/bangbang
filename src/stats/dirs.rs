//! Where you worked: directories commands ran in (when a source records them) and the places
//! you `cd`'d to.

use std::collections::HashMap;

use serde::Serialize;

use super::{Counted, Options, Ranked, rank};

#[derive(Debug, Default, Serialize)]
pub struct Directories {
    /// Where commands ran, from sources that record it (atuin, nushell's SQLite history).
    pub worked_in: Vec<Ranked>,
    /// Where you `cd`'d to, as typed: relative targets like `src` stay relative.
    pub cd_targets: Vec<Ranked>,
    /// Every `cd`, `pushd`, `z`, … counted, including the ones below.
    pub cd_count: usize,
    /// `cd ..` and friends: trips back up the tree.
    pub parent_jumps: usize,
}

/// Commands that change directory. PowerShell names are already lowercase.
const CD_COMMANDS: &[&str] = &["cd", "pushd", "chdir", "z", "zi", "j", "set-location"];

pub(super) fn build(counted: &[Counted], opts: &Options) -> Directories {
    let mut worked_in: HashMap<String, usize> = HashMap::new();
    let mut with_cwd = 0;
    let mut targets: HashMap<String, usize> = HashMap::new();
    let mut cd_count = 0;
    let mut parent_jumps = 0;

    for c in counted {
        if let Some(cwd) = c.cwd {
            with_cwd += 1;
            *worked_in.entry(tidy(cwd, opts)).or_default() += 1;
        }
        for command in &c.commands {
            if !CD_COMMANDS.contains(&command.program.as_str()) {
                continue;
            }
            cd_count += 1;
            let target = command
                .args
                .iter()
                .find(|a| !a.starts_with('-') || *a == "-")
                .map_or("~", String::as_str);
            if target == "-" {
                continue; // back to the previous directory, wherever that was
            }
            if is_parent(target) {
                parent_jumps += 1;
                continue;
            }
            *targets.entry(tidy(target, opts)).or_default() += 1;
        }
    }

    Directories {
        worked_in: rank(
            worked_in
                .into_iter()
                .map(|(d, n)| (d, n, with_cwd))
                .collect(),
            opts.top,
        ),
        cd_targets: rank(
            targets.into_iter().map(|(d, n)| (d, n, cd_count)).collect(),
            opts.top,
        ),
        cd_count,
        parent_jumps,
    }
}

/// `..`, `../..`, `..\..`: only steps up (or `.`).
fn is_parent(path: &str) -> bool {
    path.split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .all(|p| p == ".." || p == ".")
        && path.contains("..")
}

/// Shortens a path for display: `~` for home, no trailing slash, and with `private`, only the
/// last component.
fn tidy(path: &str, opts: &Options) -> String {
    let mut path = path.trim_end_matches(['/', '\\']);
    if path.is_empty() {
        path = "/";
    }
    let mut out = if let Some(rest) = path
        .strip_prefix("$HOME")
        .or_else(|| path.strip_prefix("${HOME}"))
    {
        format!("~{rest}")
    } else {
        path.to_string()
    };
    if let Some(home) = &opts.home {
        let home = home.to_string_lossy();
        let home = home.trim_end_matches(['/', '\\']);
        if out == home {
            out = "~".to_string();
        } else if let Some(rest) = out.strip_prefix(home)
            && rest.starts_with(['/', '\\'])
        {
            out = format!("~{rest}");
        }
    }
    if opts.private
        && let Some((_, last)) = out.rsplit_once(['/', '\\'])
        && !last.is_empty()
    {
        out = format!("…/{last}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aliases::Aliases;
    use crate::cmdparse::{self, Dialect};
    use jiff::tz::TimeZone;
    use std::path::PathBuf;

    fn opts(private: bool) -> Options {
        Options {
            year: 2026,
            tz: TimeZone::UTC,
            top: 10,
            home: Some(PathBuf::from("/home/me")),
            private,
            command_exists: None,
        }
    }

    fn counted<'a>(cwd: Option<&'a str>, line: &str, dialect: Dialect) -> Counted<'a> {
        Counted {
            when: None,
            cwd,
            commands: cmdparse::parse(line, dialect, &Aliases::default()),
            ..Default::default()
        }
    }

    #[test]
    fn counts_cd_targets() {
        let c = vec![
            counted(None, "cd ~/work/app && make", Dialect::Posix),
            counted(None, "cd /home/me/work/app/", Dialect::Posix),
            counted(None, "cd $HOME/work/app", Dialect::Posix),
            counted(None, "cd", Dialect::Posix),
            counted(None, "cd ..", Dialect::Posix),
            counted(None, "cd ../..", Dialect::Posix),
            counted(None, "cd -", Dialect::Posix),
            counted(None, "pushd -q /tmp", Dialect::Posix),
            counted(None, r"Set-Location C:\src", Dialect::PowerShell),
        ];
        let dirs = build(&c, &opts(false));
        assert_eq!(dirs.cd_count, 9);
        assert_eq!(dirs.parent_jumps, 2);
        let names: Vec<_> = dirs
            .cd_targets
            .iter()
            .map(|r| (r.name.as_str(), r.count))
            .collect();
        assert_eq!(
            names,
            [("~/work/app", 3), ("/tmp", 1), ("C:\\src", 1), ("~", 1)]
        );
        assert!(dirs.worked_in.is_empty());
    }

    #[test]
    fn counts_recorded_working_directories() {
        let c = vec![
            counted(Some("/home/me/src/app"), "make", Dialect::Posix),
            counted(Some("/home/me/src/app"), "make test", Dialect::Posix),
            counted(Some("/home/me"), "ls", Dialect::Posix),
            counted(None, "ls", Dialect::Posix),
        ];
        let dirs = build(&c, &opts(false));
        assert_eq!(dirs.worked_in[0].name, "~/src/app");
        assert_eq!(dirs.worked_in[0].percent, 66.7);
        assert_eq!(dirs.worked_in[1].name, "~");
    }

    #[test]
    fn private_keeps_only_the_last_component() {
        let o = opts(true);
        assert_eq!(tidy("/home/me/clients/acme/app", &o), "…/app");
        assert_eq!(tidy("/home/me", &o), "~");
        assert_eq!(tidy("src", &o), "src");
        assert_eq!(tidy("/", &o), "/");
    }

    #[test]
    fn home_prefix_needs_a_boundary() {
        assert_eq!(tidy("/home/meg/x", &opts(false)), "/home/meg/x");
    }
}
