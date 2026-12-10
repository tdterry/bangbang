//! Masks secrets in command lines before they're shown or written out.
//!
//! History is full of things that shouldn't end up in a screenshot: `export GITHUB_TOKEN=…`,
//! `curl -H "Authorization: Bearer …"`, `mysql --password=…`, `https://user:pass@host`. The
//! redactor works word by word and errs toward masking: anything that looks like a key
//! (long, random-looking, or following a secret-sounding name) becomes `***`.

pub const MASK: &str = "***";

/// Words that make the value after them secret, matched case-insensitively as substrings
/// of a variable name, flag, or query parameter.
const SECRET_NAMES: &[&str] = &[
    "token",
    "secret",
    "passw",
    "pwd",
    "apikey",
    "api_key",
    "api-key",
    "auth",
    "cred",
    "session",
    "cookie",
    "private",
    "signature",
    "sig",
    "access_key",
    "access-key",
    "client_secret",
];

/// Prefixes of well-known token formats, masked whatever their length.
const TOKEN_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "sk-",
    "sk_live_",
    "pk_live_",
    "AKIA",
    "ASIA",
    "AIza",
    "eyJ",
];

/// Returns `line` with secrets replaced by [`MASK`].
pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    // The next word is a secret: it follows `--password`, `Authorization:`, `Bearer`, …
    let mut mask_next = false;
    for (word, space) in words(line) {
        let (open, core, close) = unquote(word);
        let lower = core.to_ascii_lowercase();
        let masked = if mask_next && !core.is_empty() {
            mask_next = matches!(lower.as_str(), "bearer" | "basic" | "token");
            if mask_next {
                core.to_string()
            } else {
                MASK.to_string()
            }
        } else {
            mask_next = is_secret_flag(&lower) || lower == "authorization:" || lower == "bearer";
            if open.is_empty() && core.contains('=') {
                // `NAME='value'`: the quotes belong to the value, so mask them with it.
                let masked = redact_word(word);
                out.push_str(&masked);
                out.push_str(space);
                continue;
            }
            redact_word(core)
        };
        out.push_str(open);
        out.push_str(&masked);
        out.push_str(close);
        out.push_str(space);
    }
    out
}

/// Splits `line` into words, each with the whitespace after it.
fn words(line: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = line;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let gap = after
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(after.len());
        let (space, next) = after.split_at(gap);
        rest = next;
        Some((word, space))
    })
}

/// Splits surrounding quotes off a word: `"abc"` → (`"`, `abc`, `"`).
fn unquote(word: &str) -> (&str, &str, &str) {
    let quotes: &[char] = &['"', '\''];
    let core = word.trim_start_matches(quotes);
    let open = &word[..word.len() - core.len()];
    let inner = core.trim_end_matches(quotes);
    let close = &core[inner.len()..];
    (open, inner, close)
}

fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // `sig` alone is too short to match inside other words like `design`.
    SECRET_NAMES.iter().any(|s| {
        if *s == "sig" {
            name == "sig"
        } else {
            name.contains(s)
        }
    })
}

/// `--password`, `--api-key`, `-token`; not `--password=x`, which carries its own value.
fn is_secret_flag(word: &str) -> bool {
    word.starts_with('-') && !word.contains('=') && is_secret_name(word.trim_start_matches('-'))
}

/// Masks the secret parts of a single word.
fn redact_word(word: &str) -> String {
    if word.contains("://") {
        return redact_url(word);
    }
    // `NAME=value`, `--flag=value`, `-H=Authorization:…`
    if let Some((name, value)) = word.split_once('=')
        && !value.is_empty()
    {
        if is_secret_name(name.trim_start_matches('-')) {
            return format!("{name}={MASK}");
        }
        let (open, inner, close) = unquote(value);
        return format!("{name}={open}{}{close}", redact_word(inner));
    }
    if looks_like_key(word) {
        return MASK.to_string();
    }
    word.to_string()
}

/// `https://user:pass@host/p?token=x&page=2` → `https://user:***@host/p?token=***&page=2`.
fn redact_url(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let authority = match authority.rsplit_once('@') {
        Some((userinfo, host)) => match userinfo.split_once(':') {
            Some((user, _)) => format!("{user}:{MASK}@{host}"),
            None if looks_like_key(userinfo) => format!("{MASK}@{host}"),
            None => format!("{userinfo}@{host}"),
        },
        None => authority.to_string(),
    };
    let path = match path.split_once('?') {
        Some((path, query)) => {
            let params: Vec<String> = query
                .split('&')
                .map(|param| match param.split_once('=') {
                    Some((name, _)) if is_secret_name(name) => format!("{name}={MASK}"),
                    Some((name, value)) if looks_like_key(value) => format!("{name}={MASK}"),
                    _ => param.to_string(),
                })
                .collect();
            format!("{}?{}", mask_path_keys(path), params.join("&"))
        }
        None => mask_path_keys(path),
    };
    format!("{scheme}://{authority}{path}")
}

/// Masks key-like segments of a URL path, such as webhook tokens.
fn mask_path_keys(path: &str) -> String {
    path.split('/')
        .map(|seg| if looks_like_key(seg) { MASK } else { seg })
        .collect::<Vec<_>>()
        .join("/")
}

/// True for words that look like API keys or tokens: a known token prefix, or a long run of
/// mixed letters and digits with high entropy. Paths, words, and version numbers don't count.
fn looks_like_key(word: &str) -> bool {
    if TOKEN_PREFIXES
        .iter()
        .any(|p| word.starts_with(p) && word.len() >= p.len() + 8)
    {
        return true;
    }
    if word.len() < 20 || word.contains(['/', '\\', '.', ':', ',', '~']) {
        return false;
    }
    let keyish = word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '=' | '_' | '-'));
    // Hyphenated names like `aarch64-unknown-linux-gnu` are made of short words; keys have
    // a long unbroken run.
    let Some(run) = word.split(['-', '_']).max_by_key(|s| s.len()) else {
        return false;
    };
    let digits = run.chars().filter(char::is_ascii_digit).count();
    let letters = run.chars().filter(char::is_ascii_alphabetic).count();
    keyish && run.len() >= 16 && digits >= 2 && letters >= 4 && entropy(run) >= 3.5
}

/// Shannon entropy in bits per character.
fn entropy(word: &str) -> f64 {
    let mut counts = std::collections::HashMap::new();
    for c in word.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    let len = word.chars().count() as f64;
    counts
        .values()
        .map(|&n| {
            let p = n as f64 / len;
            -p * p.log2()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(input: &str, expected: &str) {
        assert_eq!(redact(input), expected, "redacting {input:?}");
    }

    #[test]
    fn masks_secret_assignments() {
        check(
            "export GITHUB_TOKEN=abc123 EDITOR=vim",
            "export GITHUB_TOKEN=*** EDITOR=vim",
        );
        check(
            "AWS_SECRET_ACCESS_KEY=x aws s3 ls",
            "AWS_SECRET_ACCESS_KEY=*** aws s3 ls",
        );
        check("DB_PASSWORD='hunter2' make", "DB_PASSWORD=*** make");
        check("PATH=$PATH:/opt/bin", "PATH=$PATH:/opt/bin");
    }

    #[test]
    fn masks_secret_flags() {
        check("mysql --password=hunter2 db", "mysql --password=*** db");
        check("mysql --password hunter2 db", "mysql --password *** db");
        check("vault login -token s.abcdef", "vault login -token ***");
        check("mkdir -p a/b", "mkdir -p a/b");
        check("ssh -p 2222 host", "ssh -p 2222 host");
    }

    #[test]
    fn masks_authorization_headers() {
        check(
            r#"curl -H "Authorization: Bearer abc.def.ghi" https://api.example.com/v1"#,
            r#"curl -H "Authorization: Bearer ***" https://api.example.com/v1"#,
        );
        check(
            "curl -H 'Authorization: token abc123' x",
            "curl -H 'Authorization: token ***' x",
        );
        check(
            "curl -H 'Authorization: xyz' x",
            "curl -H 'Authorization: ***' x",
        );
    }

    #[test]
    fn masks_url_credentials_and_query_secrets() {
        check(
            "git clone https://me:s3cret@github.com/org/repo.git",
            "git clone https://me:***@github.com/org/repo.git",
        );
        check(
            "curl 'https://x.io/a?api_key=123&page=2'",
            "curl 'https://x.io/a?api_key=***&page=2'",
        );
        check(
            "curl https://hooks.slack.com/services/T0ABC/B0DEF/aB3dE5fG7hJ9kL1mN3pQ5rS7",
            "curl https://hooks.slack.com/services/T0ABC/B0DEF/***",
        );
        check(
            "open https://example.com/docs",
            "open https://example.com/docs",
        );
    }

    #[test]
    fn masks_token_shaped_words() {
        check(
            "gh auth login --with-token ghp_abcdefghijklmnop",
            "gh auth login --with-token ***",
        );
        check("echo ghp_1234567890abcdefghij", "echo ***");
        check("echo sk-proj-a1B2c3D4e5F6g7H8", "echo ***");
        check("docker pull a8f3k2m9x7q1w5e4r6t0y2u8", "docker pull ***");
    }

    #[test]
    fn leaves_ordinary_words_alone() {
        for line in [
            "git commit -m 'fix the thing'",
            "kubectl get pods -n kube-system",
            "cargo build --release --target aarch64-unknown-linux-gnu",
            "cd ~/work/some-long-directory-name-2026",
            "ls /usr/local/lib/python3.12/site-packages",
            "npm install @types/node@20.11.5",
            "grep -rn designer src",
        ] {
            check(line, line);
        }
    }

    #[test]
    fn keeps_spacing() {
        check("a  b\tc", "a  b\tc");
        check("", "");
    }
}
