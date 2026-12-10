//! Shell aliases, read from rc files or from the output of the `alias` command.

use std::collections::HashMap;

use crate::cmdparse::{self, Dialect};

#[derive(Debug, Default, Clone)]
pub struct Aliases {
    map: HashMap<String, String>,
}

impl Aliases {
    /// Parses the output of running `alias` in zsh (`name=value`) or bash (`alias name='value'`).
    pub fn from_dump(text: &str) -> Self {
        let mut aliases = Self::default();
        aliases.add_dump(text);
        aliases
    }

    /// Adds `alias name=value` definitions found in a shell rc file such as `.zshrc`, and
    /// wrapper functions, which count like aliases (see [`Aliases::add_functions`]).
    pub fn add_rc(&mut self, text: &str) {
        self.add(text, false);
        self.add_functions(text);
    }

    /// Adds definitions from the output of the `alias` command.
    pub fn add_dump(&mut self, text: &str) {
        self.add(text, true);
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Adds functions that wrap a single command and pass their arguments along, like
    /// `kc() { kubectl --context=prod "$@"; }`. They behave like aliases, so `kc get pods`
    /// counts as `kubectl get`. Functions that do more than that are left alone.
    fn add_functions(&mut self, text: &str) {
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let Some((name, rest)) = function_header(line) else {
                continue;
            };
            // The body runs to the matching `}`: on the same line, or on a line of its own.
            let body = match rest.trim_end().strip_suffix('}') {
                Some(body) => body.to_string(),
                None => {
                    let mut body = vec![rest.to_string()];
                    let mut closed = false;
                    for line in lines.by_ref().take(MAX_FUNCTION_LINES) {
                        if line.trim_start().starts_with('}') {
                            closed = true;
                            break;
                        }
                        body.push(line.to_string());
                    }
                    if !closed {
                        continue;
                    }
                    body.join("\n")
                }
            };
            if let Some(value) = wrapped_command(&body) {
                self.map.insert(name.to_string(), value);
            }
        }
    }

    /// In an rc file only `alias …` lines count, since `name=value` there sets a variable.
    fn add(&mut self, text: &str, bare_definitions: bool) {
        for line in text.lines() {
            for words in cmdparse::split(line, Dialect::Posix) {
                let mut words = words.as_slice();
                while let Some((first, rest)) = words.split_first()
                    && matches!(first.as_str(), "then" | "do" | "else" | "{")
                {
                    words = rest;
                }
                let definitions = match words.split_first() {
                    Some((first, rest)) if first == "alias" => {
                        // `alias -g` (global) and `alias -s` (suffix) aliases work differently.
                        if rest.iter().any(|w| w == "-g" || w == "-s") {
                            continue;
                        }
                        rest
                    }
                    Some(_) if bare_definitions && words.len() == 1 => words,
                    _ => continue,
                };
                for definition in definitions {
                    if let Some((name, value)) = definition.split_once('=')
                        && is_alias_name(name)
                        && !value.trim().is_empty()
                    {
                        self.map.insert(name.to_string(), value.to_string());
                    }
                }
            }
        }
    }
}

/// Longest function body read when looking for wrappers.
const MAX_FUNCTION_LINES: usize = 50;

/// `name() {…`, `function name {…`, or `function name() {…` → the name and what follows `{`.
fn function_header(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let (keyword, line) = match line.strip_prefix("function ") {
        Some(rest) => (true, rest.trim_start()),
        None => (false, line),
    };
    let end = line.find(|c: char| c.is_whitespace() || c == '(' || c == '{')?;
    let (name, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let (parens, rest) = match rest.strip_prefix("()") {
        Some(rest) => (true, rest.trim_start()),
        None => match rest.strip_prefix('(') {
            Some(rest) => (true, rest.trim_start().strip_prefix(')')?.trim_start()),
            None => (false, rest),
        },
    };
    let body = rest.strip_prefix('{')?;
    ((keyword || parens) && is_alias_name(name) && !name.contains(['$', '(', ')', '\'', '"']))
        .then_some((name, body))
}

/// The command a wrapper function runs, without the `"$@"` it passes along; `None` unless the
/// body is exactly one command ending in `$@` or `$*`.
fn wrapped_command(body: &str) -> Option<String> {
    let mut commands = cmdparse::split(body, Dialect::Posix)
        .into_iter()
        .filter(|words| !words.is_empty());
    let words = commands.next()?;
    if commands.next().is_some() {
        return None;
    }
    let (last, command) = words.split_last()?;
    if command.is_empty() || !matches!(last.as_str(), "$@" | "${@}" | "$*" | "${*}") {
        return None;
    }
    Some(
        command
            .iter()
            .map(|w| cmdparse::quote(w))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn is_alias_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(|c: char| c.is_whitespace() || c == '/' || c == '=')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rc_files() {
        let mut aliases = Aliases::default();
        aliases.add_rc(
            "export EDITOR=vim\nalias ll='ls -l' la=\"ls -a\"\n  alias g=git # short\nFOO=bar\nalias -g G='| grep'\nif true; then alias k=kubectl; fi\n",
        );
        assert_eq!(aliases.get("ll"), Some("ls -l"));
        assert_eq!(aliases.get("la"), Some("ls -a"));
        assert_eq!(aliases.get("g"), Some("git"));
        assert_eq!(aliases.get("k"), Some("kubectl"));
        assert_eq!(aliases.get("FOO"), None);
        assert_eq!(aliases.get("G"), None);
        assert_eq!(aliases.len(), 4);
    }

    #[test]
    fn reads_wrapper_functions() {
        let mut aliases = Aliases::default();
        aliases.add_rc(
            r#"
kubecontrol() {
    kubectl --context=${CONTEXT} $@
}
function gcm { git commit -m "$@"; }
function dc() {
  docker compose "$@"
}
mkcd() { mkdir -p "$1" && cd "$1"; }
greet() {
    echo hi
}
two() {
    git fetch
    git status "$@"
}
alias k='kubecontrol'
"#,
        );
        assert_eq!(
            aliases.get("kubecontrol"),
            Some("kubectl '--context=${CONTEXT}'")
        );
        assert_eq!(aliases.get("gcm"), Some("git commit -m"));
        assert_eq!(aliases.get("dc"), Some("docker compose"));
        assert_eq!(aliases.get("mkcd"), None, "does more than wrap");
        assert_eq!(aliases.get("greet"), None, "doesn't pass arguments");
        assert_eq!(aliases.get("two"), None, "runs two commands");
        assert_eq!(aliases.get("k"), Some("kubecontrol"));
    }

    #[test]
    fn wrapper_functions_expand_into_commands_and_subcommands() {
        let mut aliases = Aliases::default();
        aliases.add_rc(
            "kubecontrol() {\n    kubectl --context=${CONTEXT} $@\n}\nalias k='kubecontrol'\nalias kp='CONTEXT=prod kubecontrol '\n",
        );
        for line in ["k get pods", "kp logs -f api", "kubecontrol describe pod x"] {
            let commands = cmdparse::parse(line, Dialect::Posix, &aliases);
            assert_eq!(commands.len(), 1, "{line}");
            assert_eq!(commands[0].program, "kubectl", "{line}");
        }
        let get = cmdparse::parse("k get pods", Dialect::Posix, &aliases);
        assert_eq!(get[0].subcommand.as_deref(), Some("get"));
        let logs = cmdparse::parse("kp logs -f api", Dialect::Posix, &aliases);
        assert_eq!(logs[0].subcommand.as_deref(), Some("logs"));
    }

    #[test]
    fn reads_alias_command_output() {
        let aliases = Aliases::from_dump(
            "gst='git status'\nalias gco='git checkout'\nq='echo '\\''hi'\\'''\n",
        );
        assert_eq!(aliases.get("gst"), Some("git status"));
        assert_eq!(aliases.get("gco"), Some("git checkout"));
        assert_eq!(aliases.get("q"), Some("echo 'hi'"));
    }
}
