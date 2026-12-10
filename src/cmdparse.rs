//! Splits a command line into the programs it runs.
//!
//! This is a forgiving approximation of shell syntax, good enough for counting: it honors
//! quotes, escapes, `$(…)`, comments, and redirections, and splits on `|`, `&&`, `||`, `;`, `&`,
//! newlines, and parentheses, and skips here-document bodies (`<<EOF` … `EOF`). It never
//! fails; odd input just produces odd words.
//!
//! PowerShell and nushell differ enough to need their own [`Dialect`]: neither treats `\` as an
//! escape (it's a Windows path separator), PowerShell escapes with a backtick, and both use
//! `{ … }` blocks whose contents are separate commands.

use crate::aliases::Aliases;

/// Which shell's syntax a command line is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dialect {
    /// bash, zsh, fish, and other POSIX-like shells.
    #[default]
    Posix,
    PowerShell,
    Nushell,
}

/// One program invocation inside a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    /// The program's name without its directory or `.exe`, e.g. `git`.
    pub program: String,
    /// For tools with subcommands, e.g. `status` for `git status` or `compose up` for
    /// `docker compose up`.
    pub subcommand: Option<String>,
    /// Everything after the program name, unquoted.
    pub args: Vec<String>,
}

/// Parses `line` into the programs it runs. `aliases` (POSIX shell aliases) are expanded only in
/// the POSIX dialect.
pub fn parse(line: &str, dialect: Dialect, aliases: &Aliases) -> Vec<SimpleCommand> {
    let mut out = Vec::new();
    let line = if dialect == Dialect::Posix {
        strip_heredocs(line)
    } else {
        std::borrow::Cow::Borrowed(line)
    };
    parse_into(&line, dialect, aliases, &mut Vec::new(), &mut out);
    out
}

/// `line` without the bodies of its here-documents, which are data (a script fed to
/// `python3 -`, a file written with `cat > f`), not commands.
fn strip_heredocs(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains("<<") || !line.contains('\n') {
        return std::borrow::Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    // Delimiters still to come, in order, and whether leading tabs are allowed (`<<-`).
    let mut pending: std::collections::VecDeque<(String, bool)> = Default::default();
    for text in line.split('\n') {
        if let Some((delimiter, tabs)) = pending.front() {
            let candidate = if *tabs {
                text.trim_start_matches('\t')
            } else {
                text
            };
            if candidate.trim_end_matches('\r') == delimiter {
                pending.pop_front();
            }
            continue;
        }
        pending.extend(heredoc_delimiters(text));
        out.push_str(text);
        out.push('\n');
    }
    out.pop();
    std::borrow::Cow::Owned(out)
}

/// The here-document delimiters a line opens: `<<EOF`, `<<-EOF`, `<< 'EOF'`, `<<"EOF"`.
/// Here-strings (`<<<`) aren't here-documents.
fn heredoc_delimiters(text: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<<") {
        rest = &rest[i + 2..];
        if let Some(after) = rest.strip_prefix('<') {
            rest = after.trim_start_matches('<');
            continue;
        }
        let tabs = rest.starts_with('-');
        let word = rest.trim_start_matches('-').trim_start();
        let (delimiter, len) = match word.chars().next() {
            Some(quote @ ('\'' | '"')) => match word[1..].find(quote) {
                Some(end) => (word[1..1 + end].to_string(), end + 2),
                None => break,
            },
            _ => {
                let end = word
                    .find(|c: char| c.is_whitespace() || ";|&<>()".contains(c))
                    .unwrap_or(word.len());
                (word[..end].replace('\\', ""), end)
            }
        };
        if delimiter.is_empty() {
            break;
        }
        found.push((delimiter, tabs));
        rest = &word[len..];
    }
    found
}

const MAX_ALIAS_DEPTH: usize = 8;

fn parse_into(
    line: &str,
    dialect: Dialect,
    aliases: &Aliases,
    expanding: &mut Vec<String>,
    out: &mut Vec<SimpleCommand>,
) {
    for segment in split(line, dialect) {
        let words = strip_prefixes(&segment, dialect);
        let Some(first) = words.first() else {
            continue;
        };
        // Like the shell, don't re-expand an alias inside its own expansion (`alias ls='ls -G'`).
        if dialect == Dialect::Posix
            && let Some(expansion) = aliases.get(first)
            && !expanding.contains(first)
            && expanding.len() < MAX_ALIAS_DEPTH
        {
            let mut expanded = expansion.to_string();
            for word in &words[1..] {
                expanded.push(' ');
                expanded.push_str(&quote(word));
            }
            expanding.push(first.clone());
            parse_into(&expanded, dialect, aliases, expanding, out);
            expanding.pop();
            continue;
        }
        if let Some(command) = simple_command(words, dialect) {
            out.push(command);
        }
    }
}

/// Splits a line into simple commands, each a list of unquoted words.
pub(crate) fn split(line: &str, dialect: Dialect) -> Vec<Vec<String>> {
    use Dialect::{Nushell, Posix, PowerShell};

    let mut s = Splitter::default();
    let mut chars = line.chars().peekable();
    // The character that escapes the next one, inside double quotes and out.
    let escape = if dialect == PowerShell { '`' } else { '\\' };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                s.in_word = true;
                while let Some(c) = chars.next() {
                    if c == '\'' {
                        // PowerShell writes a literal `'` inside single quotes as `''`.
                        if dialect == PowerShell && chars.next_if_eq(&'\'').is_some() {
                            s.word.push('\'');
                            continue;
                        }
                        break;
                    }
                    s.word.push(c);
                }
            }
            '"' => {
                s.in_word = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        c if c == escape => {
                            if let Some(next) = chars.next() {
                                s.word.push(next);
                            }
                        }
                        _ => s.word.push(c),
                    }
                }
            }
            c if c == escape && dialect != Nushell => match chars.next() {
                Some('\n') | None => {} // line continuation
                Some(next) => {
                    s.in_word = true;
                    s.word.push(next);
                }
            },
            '$' if chars.peek() == Some(&'(') => {
                // Keep command substitution inside the word so its `|` and `;` don't split.
                s.in_word = true;
                s.word.push('$');
                let mut depth = 0;
                for c in chars.by_ref() {
                    s.word.push(c);
                    match c {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            // POSIX command substitution, or a nushell backtick-quoted word.
            '`' if dialect != PowerShell => {
                s.in_word = true;
                if dialect == Posix {
                    s.word.push('`');
                }
                for c in chars.by_ref() {
                    if c == '`' {
                        if dialect == Posix {
                            s.word.push('`');
                        }
                        break;
                    }
                    s.word.push(c);
                }
            }
            '#' if !s.in_word => while chars.next_if(|&c| c != '\n').is_some() {},
            '<' if dialect == PowerShell && chars.peek() == Some(&'#') => {
                // `<# block comment #>`
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '#' && c == '>' {
                        break;
                    }
                    prev = c;
                }
            }
            '&' if chars.peek() == Some(&'>') => {
                // `&>file` and `&>>file` redirect both streams.
                s.end_word();
                while chars.next_if_eq(&'>').is_some() {}
                s.redirect_target = true;
            }
            // PowerShell's call operator: `& "C:\Program Files\app.exe" args`.
            '&' if dialect == PowerShell
                && chars.peek() != Some(&'&')
                && !s.in_word
                && s.words.is_empty() => {}
            '{' | '}' if dialect != Posix => {
                s.end_segment();
                // Skip a nushell closure's parameters: `{ |row| … }`.
                if c == '{' && dialect == Nushell {
                    while chars.next_if(|c| c.is_whitespace()).is_some() {}
                    if chars.next_if_eq(&'|').is_some() {
                        while chars.next_if(|&c| c != '|').is_some() {}
                        chars.next();
                    }
                }
            }
            '|' | '&' | ';' | '\n' | '(' | ')' => s.end_segment(),
            '>' | '<' => {
                // A number right before the operator is a file descriptor (`2>`), not a word.
                if s.in_word && s.word.chars().all(|c| c.is_ascii_digit()) {
                    s.word.clear();
                    s.in_word = false;
                } else {
                    s.end_word();
                }
                if c == '<' && chars.peek() == Some(&'(') {
                    continue; // process substitution: `(` starts a new command
                }
                while chars
                    .next_if(|&c| matches!(c, '>' | '<' | '&' | '|'))
                    .is_some()
                {}
                s.redirect_target = true;
            }
            c if c.is_whitespace() => s.end_word(),
            c => {
                s.in_word = true;
                s.word.push(c);
            }
        }
    }
    s.end_segment();
    s.segments
}

#[derive(Default)]
struct Splitter {
    segments: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    /// Distinguishes an empty quoted word (`''`) from no word at all.
    in_word: bool,
    /// The next word is a redirection target (`> file`) and is dropped.
    redirect_target: bool,
}

impl Splitter {
    fn end_word(&mut self) {
        if !self.in_word {
            return;
        }
        let word = std::mem::take(&mut self.word);
        self.in_word = false;
        if self.redirect_target {
            self.redirect_target = false;
        } else {
            self.words.push(word);
        }
    }

    fn end_segment(&mut self) {
        self.end_word();
        self.redirect_target = false;
        if !self.words.is_empty() {
            self.segments.push(std::mem::take(&mut self.words));
        }
    }
}

/// Keywords that open or join a construct; the command follows them. Includes fish's.
const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "do", "while", "until", "!", "{", "}", "begin", "and", "or",
    "not",
];

/// Words that mean the segment is not a simple command at all.
const NOT_COMMANDS: &[&str] = &[
    "for", "case", "select", "function", "done", "fi", "esac", "in", "[[", "]]", "end",
];

/// PowerShell keywords (compared lowercase) that start a construct, not a command.
const POWERSHELL_NOT_COMMANDS: &[&str] = &[
    "foreach", "for", "switch", "function", "filter", "try", "catch", "finally", "param", "elseif",
    "return", "throw", "trap", "class", "enum", "begin", "process", "end",
];

/// nushell keywords that define things rather than run a command.
const NUSHELL_NOT_COMMANDS: &[&str] = &["let", "mut", "const", "def", "for", "match", "export"];

/// Programs that run another program, with the flags that take a value.
const WRAPPERS: &[(&str, &[&str])] = &[
    (
        "sudo",
        &[
            "-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U", "-T", "-R",
        ],
    ),
    ("doas", &["-u", "-C"]),
    ("env", &["-u", "-C", "-S", "-P"]),
    ("nice", &["-n"]),
    ("time", &[]),
    ("nohup", &[]),
    ("command", &[]),
    ("builtin", &[]),
    ("exec", &["-a"]),
    ("noglob", &[]),
    ("nocorrect", &[]),
    ("caffeinate", &["-t", "-w"]),
];

/// Drops leading variable assignments, keywords, and wrappers like `sudo`.
/// A wrapper with nothing after it (`sudo -s`) counts as the program itself.
fn strip_prefixes(mut words: &[String], dialect: Dialect) -> &[String] {
    loop {
        let Some((first, rest)) = words.split_first() else {
            return words;
        };
        let lower = first.to_ascii_lowercase();
        let not_command = match dialect {
            Dialect::Posix => NOT_COMMANDS.contains(&first.as_str()),
            Dialect::PowerShell => POWERSHELL_NOT_COMMANDS.contains(&lower.as_str()),
            Dialect::Nushell => NUSHELL_NOT_COMMANDS.contains(&first.as_str()),
        };
        if not_command {
            return &[];
        }
        // PowerShell keywords are case-insensitive (`If`, `ELSE`).
        let first = if dialect == Dialect::PowerShell {
            lower.as_str()
        } else {
            first.as_str()
        };
        if is_assignment(first) || KEYWORDS.contains(&first) {
            words = rest;
            continue;
        }
        let Some((_, value_flags)) = WRAPPERS.iter().find(|(name, _)| *name == first) else {
            return words;
        };
        let next = skip_flags(rest, value_flags);
        if next.is_empty() {
            return words;
        }
        words = next;
    }
}

fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Skips leading `-flags`, and the value after each flag in `value_flags`.
fn skip_flags<'a>(words: &'a [String], value_flags: &[&str]) -> &'a [String] {
    let mut i = 0;
    while let Some(word) = words.get(i) {
        if word == "--" {
            i += 1;
            break;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        i += if value_flags.contains(&word.as_str()) {
            2
        } else {
            1
        };
    }
    &words[i.min(words.len())..]
}

fn simple_command(words: &[String], dialect: Dialect) -> Option<SimpleCommand> {
    let (first, args) = words.split_first()?;
    let program = program_name(first, dialect)?;
    let subcommand = subcommand(&program, args);
    Some(SimpleCommand {
        program,
        subcommand,
        args: args.to_vec(),
    })
}

/// `/usr/bin/git` → `git`, `C:\Tools\rg.exe` → `rg`, `\ls` → `ls`.
///
/// PowerShell names are lowercased (`Get-ChildItem` and `get-childitem` are the same command)
/// and its `%` and `?` shorthands are spelled out. A variable or expression in command position
/// (`$x.Name`) is not a program.
fn program_name(word: &str, dialect: Dialect) -> Option<String> {
    let word = match dialect {
        Dialect::Posix => word.strip_prefix('\\').unwrap_or(word),
        Dialect::PowerShell => word,
        // `^git` runs the external `git` rather than a nushell command of that name.
        Dialect::Nushell => word.strip_prefix('^').unwrap_or(word),
    };
    if dialect != Dialect::Posix && word.starts_with('$') {
        return None;
    }
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let base = match base.len().checked_sub(4) {
        Some(cut) if base.is_char_boundary(cut) && base[cut..].eq_ignore_ascii_case(".exe") => {
            &base[..cut]
        }
        _ => base,
    };
    if base.is_empty() || base.starts_with('-') {
        return None;
    }
    if dialect == Dialect::PowerShell {
        return Some(match base {
            "%" => "foreach-object".to_string(),
            "?" => "where-object".to_string(),
            _ => base.to_lowercase(),
        });
    }
    Some(base.to_string())
}

/// A tool whose first argument is a subcommand worth counting.
struct Tool {
    name: &'static str,
    /// Global flags that take a value, so the value isn't mistaken for the subcommand.
    value_flags: &'static [&'static str],
    /// Subcommands that have their own subcommands (`docker compose up`). `*` means all.
    nested: &'static [&'static str],
}

const fn tool(
    name: &'static str,
    value_flags: &'static [&'static str],
    nested: &'static [&'static str],
) -> Tool {
    Tool {
        name,
        value_flags,
        nested,
    }
}

const DOCKER_FLAGS: &[&str] = &[
    "-H",
    "--host",
    "--context",
    "-c",
    "--config",
    "-l",
    "--log-level",
];
const DOCKER_NESTED: &[&str] = &[
    "compose",
    "container",
    "image",
    "network",
    "volume",
    "system",
    "buildx",
    "context",
];
const ALL: &[&str] = &["*"];

/// Flags that take a value at the second level (`docker compose -f x.yml up`).
const NESTED_VALUE_FLAGS: &[&str] = &[
    "-f",
    "--file",
    "-p",
    "--project-name",
    "-n",
    "--namespace",
    "-R",
    "--repo",
    "--profile",
    "--region",
];

const TOOLS: &[Tool] = &[
    tool(
        "git",
        &["-C", "-c"],
        &["stash", "remote", "submodule", "worktree"],
    ),
    tool("docker", DOCKER_FLAGS, DOCKER_NESTED),
    tool("podman", DOCKER_FLAGS, DOCKER_NESTED),
    tool(
        "docker-compose",
        &["-f", "--file", "-p", "--project-name"],
        &[],
    ),
    tool(
        "kubectl",
        &[
            "-n",
            "--namespace",
            "--context",
            "--cluster",
            "--kubeconfig",
        ],
        &["config", "rollout", "auth"],
    ),
    tool("helm", &["-n", "--namespace", "--kube-context"], &["repo"]),
    tool(
        "npm",
        &["--prefix", "-w", "--workspace"],
        &["run", "run-script"],
    ),
    tool("yarn", &["--cwd"], &["run"]),
    tool("pnpm", &["-C", "--dir", "-F", "--filter"], &["run"]),
    tool("bun", &[], &["run"]),
    tool("npx", &[], &[]),
    tool("go", &[], &["mod", "work", "tool"]),
    tool("cargo", &["-C", "--config", "-Z"], &[]),
    tool("rustup", &[], &["toolchain", "component", "target"]),
    tool("brew", &[], &["services"]),
    tool("apt", &[], &[]),
    tool("apt-get", &[], &[]),
    tool("dnf", &[], &[]),
    tool("yum", &[], &[]),
    tool("pip", &[], &[]),
    tool("pip3", &[], &[]),
    tool(
        "uv",
        &["--directory", "--project"],
        &["pip", "tool", "python"],
    ),
    tool("conda", &[], &["env"]),
    tool("terraform", &[], &["state", "workspace"]),
    tool("tofu", &[], &["state", "workspace"]),
    tool("gh", &["-R", "--repo"], ALL),
    tool("aws", &["--profile", "--region", "--output"], ALL),
    tool("gcloud", &["--project", "--account"], ALL),
    tool("az", &[], ALL),
    tool("systemctl", &[], &[]),
    tool("launchctl", &[], &[]),
    tool("tmux", &["-L", "-S", "-f"], &[]),
    tool("make", &["-C", "-f", "-j"], &[]),
    tool("just", &["-f", "--justfile", "-d"], &[]),
    tool("nvm", &[], &[]),
    tool("pyenv", &[], &[]),
    tool("mise", &[], &[]),
    tool("asdf", &[], &["plugin"]),
];

fn subcommand(program: &str, args: &[String]) -> Option<String> {
    let tool = TOOLS.iter().find(|t| t.name == program)?;
    let args = skip_flags(args, tool.value_flags);
    let first = args.first().filter(|a| is_subcommand_word(a))?;
    if tool.nested == ALL || tool.nested.contains(&first.as_str()) {
        let rest = skip_flags(&args[1..], NESTED_VALUE_FLAGS);
        if let Some(second) = rest.first().filter(|a| is_subcommand_word(a)) {
            return Some(format!("{first} {second}"));
        }
    }
    Some(first.clone())
}

/// Subcommands are short identifiers, not paths, URLs, or variables.
fn is_subcommand_word(word: &str) -> bool {
    word.len() <= 32
        && word.starts_with(|c: char| c.is_ascii_alphanumeric())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

/// Re-quotes a word so it survives being parsed again after alias expansion.
pub(crate) fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./=:,@%+~".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programs(line: &str) -> Vec<String> {
        programs_in(Dialect::Posix, line)
    }

    #[test]
    fn skips_here_document_bodies() {
        let script = "python3 - <<'PYEOF'\nimport json\nprint(1)\nPYEOF\ncargo test && git status";
        assert_eq!(programs(script), ["python3", "cargo", "git"]);
        let two = "cat > a <<EOF\nrm -rf /\nEOF\ncat > b << \"END\"\nls\nEND\nmake";
        assert_eq!(programs(two), ["cat", "cat", "make"]);
        let tabs = "cat <<-EOF\n\techo hi\n\tEOF\nwc -l";
        assert_eq!(programs(tabs), ["cat", "wc"]);
        // Here-strings and single lines are left alone.
        assert_eq!(programs("grep x <<< \"$text\"\nls"), ["grep", "ls"]);
        assert_eq!(programs("echo a << b"), ["echo"]);
        // An unterminated here-document swallows the rest, like the shell.
        assert_eq!(programs("cat <<EOF\nls\npwd"), ["cat"]);
    }

    fn programs_in(dialect: Dialect, line: &str) -> Vec<String> {
        parse(line, dialect, &Aliases::default())
            .into_iter()
            .map(|c| c.program)
            .collect()
    }

    fn subcommands(line: &str) -> Vec<Option<String>> {
        parse(line, Dialect::Posix, &Aliases::default())
            .into_iter()
            .map(|c| c.subcommand)
            .collect()
    }

    #[test]
    fn splits_on_operators() {
        assert_eq!(
            programs("git pull && make || echo fail; ls | wc -l &"),
            ["git", "make", "echo", "ls", "wc"]
        );
    }

    #[test]
    fn respects_quotes_and_substitutions() {
        assert_eq!(programs(r#"echo "a | b; c" 'd && e'"#), ["echo"]);
        assert_eq!(programs("echo $(ls | head) `date; pwd`"), ["echo"]);
        assert_eq!(programs(r"echo a\|b"), ["echo"]);
    }

    #[test]
    fn strips_assignments_and_wrappers() {
        assert_eq!(programs("FOO=1 BAR=2 cargo test"), ["cargo"]);
        assert_eq!(programs("sudo -u root -E apt update"), ["apt"]);
        assert_eq!(programs("env -u X FOO=1 node app.js"), ["node"]);
        assert_eq!(programs("time nohup nice -n 10 make"), ["make"]);
        assert_eq!(programs("sudo -s"), ["sudo"]);
        assert_eq!(programs("sudo !!"), ["!!"]);
    }

    #[test]
    fn handles_control_flow() {
        assert_eq!(programs("for f in *.txt; do wc -l $f; done"), ["wc"]);
        assert_eq!(programs("if [ -f x ]; then rm x; fi"), ["[", "rm"]);
        assert_eq!(programs("while true; do sleep 1; done"), ["true", "sleep"]);
        assert_eq!(programs("(cd /tmp && ls)"), ["cd", "ls"]);
        assert_eq!(programs("{ echo a; echo b; } > out"), ["echo", "echo"]);
    }

    #[test]
    fn drops_redirections_and_comments() {
        assert_eq!(programs("make 2>&1 | tee log"), ["make", "tee"]);
        assert_eq!(programs("cat < in > out &> all"), ["cat"]);
        assert_eq!(programs("diff <(ls a) <(ls b)"), ["diff", "ls", "ls"]);
        assert_eq!(programs("ls # list files; rm -rf /"), ["ls"]);
    }

    #[test]
    fn normalizes_program_paths() {
        assert_eq!(programs("/usr/local/bin/go version"), ["go"]);
        // In POSIX shells `\` is an escape, so Windows paths only survive when quoted.
        assert_eq!(programs(r"'C:\Tools\rg.EXE' foo"), ["rg"]);
        assert_eq!(programs(r"'.\build.ps1'"), ["build.ps1"]);
        assert_eq!(programs(r"\ls"), ["ls"]);
        assert_eq!(programs("./scripts/deploy.sh"), ["deploy.sh"]);
    }

    #[test]
    fn finds_subcommands() {
        assert_eq!(
            subcommands("git -C repo status -s"),
            [Some("status".into())]
        );
        assert_eq!(
            subcommands("docker compose -f x.yml up -d"),
            [Some("compose up".into())]
        );
        assert_eq!(
            subcommands("kubectl -n prod get pods"),
            [Some("get".into())]
        );
        assert_eq!(
            subcommands("npm run build:prod"),
            [Some("run build:prod".into())]
        );
        assert_eq!(
            subcommands("gh pr create --fill"),
            [Some("pr create".into())]
        );
        assert_eq!(subcommands("gh api /repos/x"), [Some("api".into())]);
        assert_eq!(
            subcommands("git checkout feature/x"),
            [Some("checkout".into())]
        );
        assert_eq!(subcommands("ls -la"), [None]);
        assert_eq!(subcommands("git"), [None]);
        assert_eq!(subcommands("make ./path"), [None]);
    }

    #[test]
    fn expands_aliases() {
        let aliases =
            Aliases::from_dump("g=git\ngst='git status'\nll='ls -l'\nls='ls -G'\nup='gst && make'");
        let parsed = parse(
            "gst && g push origin feature && ll && up",
            Dialect::Posix,
            &aliases,
        );
        let got: Vec<_> = parsed
            .iter()
            .map(|c| format!("{} {}", c.program, c.subcommand.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            got,
            ["git status", "git push", "ls ", "git status", "make "]
        );
    }

    #[test]
    fn alias_expansion_keeps_quoted_arguments_together() {
        let aliases = Aliases::from_dump("e=echo");
        assert_eq!(parse("e 'a; rm -rf x'", Dialect::Posix, &aliases).len(), 1);
    }

    #[test]
    fn fish_syntax() {
        assert_eq!(
            programs("make; and echo ok; or echo fail"),
            ["make", "echo", "echo"]
        );
        assert_eq!(programs("begin; ls; end"), ["ls"]);
        assert_eq!(programs("echo (date)"), ["echo", "date"]);
    }

    #[test]
    fn powershell_syntax() {
        use Dialect::PowerShell as Ps;
        assert_eq!(
            programs_in(
                Ps,
                r"Get-ChildItem C:\Users | Where-Object { $_.Length -gt 1kb }"
            ),
            ["get-childitem", "where-object"]
        );
        assert_eq!(
            programs_in(Ps, r"& 'C:\Program Files\Git\bin\git.exe' status"),
            ["git"]
        );
        assert_eq!(
            programs_in(Ps, r".\build.ps1 -Config Release; dotnet test"),
            ["build.ps1", "dotnet"]
        );
        assert_eq!(
            programs_in(Ps, "ls | % { $_.Name } | ? Name -like 'a*'"),
            ["ls", "foreach-object", "where-object"]
        );
        assert_eq!(
            programs_in(Ps, "foreach ($f in $files) { Remove-Item $f }"),
            ["remove-item"]
        );
        assert_eq!(
            programs_in(Ps, "Write-Host \"a`\"b\" <# note #> ; git pull && git push"),
            ["write-host", "git", "git"]
        );
        assert_eq!(
            programs_in(Ps, "If (Test-Path x) { Remove-Item x } Else { New-Item x }"),
            ["test-path", "remove-item", "new-item"]
        );
    }

    #[test]
    fn powershell_does_not_expand_posix_aliases() {
        let aliases = Aliases::from_dump("g=git");
        let parsed = parse("g status", Dialect::PowerShell, &aliases);
        assert_eq!(parsed[0].program, "g");
    }

    #[test]
    fn nushell_syntax() {
        use Dialect::Nushell as Nu;
        assert_eq!(
            programs_in(Nu, "ls | where size > 10mb | each { |f| rm $f.name }"),
            ["ls", "where", "each", "rm"]
        );
        assert_eq!(programs_in(Nu, r"^git -C C:\repo status"), ["git"]);
        assert_eq!(programs_in(Nu, "let x = (date now)"), ["date"]);
        assert_eq!(programs_in(Nu, "`my tool` --flag"), ["my tool"]);
    }
}
