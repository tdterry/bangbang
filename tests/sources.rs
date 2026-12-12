//! Choosing sources: what's found in a home folder, saved choices, and `--only`.
//!
//! Each test runs the real binary against a fake home folder. Output goes to a pipe, so it
//! never stops to ask; the checklist itself is tested in `render::checklist`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use serde_json::Value;

/// 2026-06-01T00:00:00Z.
const JUNE_2026: u64 = 1780272000;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    /// A home folder with a zsh history and two Claude Code sessions, each with one typed
    /// prompt and one response of a million input and a million output tokens.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir };
        home.write(
            ".zsh_history",
            format!(": {JUNE_2026}:0;git status\n: {}:0;ls\n", JUNE_2026 + 60),
        );
        for name in ["one", "two"] {
            let lines = [
                format!(
                    r#"{{"type":"user","timestamp":"2026-06-01T00:00:00Z","uuid":"u-{name}","message":{{"role":"user","content":"please run the tests"}}}}"#
                ),
                format!(
                    r#"{{"type":"assistant","timestamp":"2026-06-01T00:00:05Z","uuid":"a-{name}","message":{{"id":"msg-{name}","model":"claude-opus-5-5","usage":{{"input_tokens":1000000,"output_tokens":1000000}}}}}}"#
                ),
            ];
            home.write(
                &format!(".claude/projects/-work-app/{name}.jsonl"),
                &(lines.join("\n") + "\n"),
            );
        }
        home
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        let june = SystemTime::UNIX_EPOCH + Duration::from_secs(JUNE_2026);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(june)
            .unwrap();
    }

    fn config(&self) -> PathBuf {
        self.path().join("config.toml")
    }

    /// The config key for a source, as bangbang writes it.
    fn key(&self, kind: &str, relative: &str) -> String {
        let path = self.path().join(relative).canonicalize().unwrap();
        format!("{kind}:{}", path.display())
    }

    fn save_choices(&self, choices: &[(String, bool)]) {
        let mut text = String::from("[sources]\n");
        for (key, choice) in choices {
            // TOML basic strings need backslashes (Windows paths) escaped.
            text.push_str(&format!("{:?} = {choice}\n", key));
        }
        fs::write(self.config(), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bangbang"));
        for var in [
            "HISTFILE",
            "ZDOTDIR",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
        ] {
            command.env_remove(var);
        }
        command
            .env("HOME", self.path())
            .env("USERPROFILE", self.path())
            .env("BANGBANG_CONFIG", self.config())
            .env("NO_COLOR", "1")
            .args(["--year", "2026", "--no-aliases"])
            .args(args)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(&[&["--json"], args].concat());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

/// The zsh source in a report, if it's there.
fn zsh_commands(json: &Value) -> Option<u64> {
    json["shell"]["sources"]
        .as_array()?
        .iter()
        .find(|s| s["shell"] == "zsh")?["commands"]
        .as_u64()
}

#[test]
fn agent_logs_wait_for_a_yes() {
    let home = Home::new();
    let json = home.json(&[]);
    assert_eq!(zsh_commands(&json), Some(2));
    assert!(json["agents"].is_null(), "{json:#}");
    assert!(
        !home.config().exists(),
        "nothing is saved without being asked"
    );
}

#[test]
fn saved_choices_are_used() {
    let home = Home::new();
    home.save_choices(&[
        (home.key("claude-code", ".claude/projects"), true),
        (home.key("zsh", ".zsh_history"), true),
    ]);
    let json = home.json(&[]);
    assert_eq!(zsh_commands(&json), Some(2));
    let agents = &json["agents"]["sources"];
    assert_eq!(agents[0]["agent"], "claude-code", "{json:#}");
    assert_eq!(agents[0]["sessions"], 2);
    assert_eq!(
        agents[0]["path"].as_str().unwrap().replace('\\', "/"),
        "~/.claude/projects"
    );
    let a = &json["agents"];
    assert_eq!(a["tokens"]["input"], 2_000_000);
    assert_eq!(a["tokens"]["output"], 2_000_000);
    assert_eq!(a["cost"]["usd"], 48.0, "2 x ($4 + $20) for Opus 5.5");
    assert_eq!(a["models"][0]["name"], "Claude Opus 5.5");
    assert_eq!(a["prompts"]["prompts"], 2);
    assert_eq!(a["prompts"]["please"], 2);
    // Only numbers and known names come out of the transcripts.
    let text = json.to_string();
    assert!(!text.contains("run the tests"), "{text}");
    assert!(!text.contains("msg-one"), "{text}");

    // --only keeps one side.
    let json = home.json(&["--only", "agents"]);
    assert!(json["shell"].is_null());
    assert_eq!(json["agents"]["sources"][0]["sessions"], 2);
    let json = home.json(&["--only", "shell"]);
    assert!(json["agents"].is_null());
    assert_eq!(zsh_commands(&json), Some(2));

    // The text recap lists both.
    let output = home.run(&["--static"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("2 coding-agent sessions · 2 prompts"),
        "{text}"
    );
    assert!(
        text.contains("4M tokens · $48.00 at API list prices"),
        "{text}"
    );
    assert!(text.contains("Claude Code"), "{text}");
    assert!(
        text.contains("Dollar amounts are what the tokens"),
        "{text}"
    );
    assert!(!text.contains("run the tests"), "{text}");
}

#[test]
fn agent_cards_say_when_transcripts_were_deleted() {
    let home = Home::new();
    home.save_choices(&[(home.key("claude-code", ".claude/projects"), true)]);
    let json = home.json(&["--only", "agents"]);
    let retention = &json["agents"]["retention"];
    assert_eq!(retention[0]["agent"], "claude-code", "{json:#}");
    assert_eq!(retention[0]["keep_days"], 30);
    assert_eq!(retention[0]["keep_a_year"], r#""cleanupPeriodDays": 400"#);

    // Every card about the agent says so at its foot, and so do the notes. Dates are
    // local, so the test skips the one in the middle.
    let output = home.run(&["--only", "agents", "--static"]);
    let text = String::from_utf8_lossy(&output.stdout);
    let cards: Vec<&str> = text.split('╭').skip(1).collect();
    let titled = |title: &str| {
        cards
            .iter()
            .find(|c| c.starts_with(&format!(" !! {title} ")))
            .unwrap_or_else(|| panic!("no {title} card in {text}"))
    };
    let why = |line: &str| {
        line.contains("Claude Code's numbers start ")
            && line.contains(": it keeps 30 days of sessions.")
    };
    let how = format!(
        r#"To keep a year, set "cleanupPeriodDays": 400 in ~{s}.claude{s}settings.json."#,
        s = std::path::MAIN_SEPARATOR
    );
    for title in ["YOU AND CLAUDE CODE", "TOKENS & COST"] {
        // One line each, unwrapped.
        let card = titled(title);
        assert!(card.lines().any(why), "{card}");
        assert!(card.lines().any(|l| l.contains(&how)), "{card}");
    }
    let notes = titled("NOTES")
        .split_whitespace()
        .filter(|w| *w != "│")
        .collect::<Vec<_>>()
        .join(" ");
    assert!(why(&notes) && notes.contains(&how), "{notes}");
    assert!(!titled("SEE YOU NEXT YEAR").contains("cleanupPeriodDays"));

    // Kept for long enough: nothing to say.
    home.write(".claude/settings.json", r#"{"cleanupPeriodDays": 400}"#);
    let json = home.json(&["--only", "agents"]);
    assert_eq!(json["agents"]["retention"], serde_json::json!([]));
    let output = home.run(&["--only", "agents", "--static"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains("cleanupPeriodDays"), "{text}");
}

#[test]
fn codex_transcripts_are_read() {
    let home = Home::new();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codex/rollout-2026-06-01T10-00-00-0b1e4c2a.jsonl"
    );
    home.write(
        ".codex/sessions/2026/06/01/rollout-a.jsonl",
        fs::read_to_string(fixture).unwrap(),
    );
    home.save_choices(&[(home.key("codex", ".codex/sessions"), true)]);
    let json = home.json(&["--only", "agents"]);
    let a = &json["agents"];
    assert_eq!(a["sources"][0]["agent"], "codex", "{json:#}");
    assert_eq!(a["sessions"], 1);
    assert_eq!(a["prompts"]["prompts"], 3);
    assert_eq!(a["shell_commands"], 2);
    assert_eq!(a["models"][0]["name"], "GPT-6-Luna");
    let text = json.to_string();
    for private in ["recent commits", "home/me", "main.rs", "Listing"] {
        assert!(!text.contains(private), "{private} in {text}");
    }

    // No model here has a listed price, so there are no dollars to show.
    let output = home.run(&["--only", "agents", "--static"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("3.6K tokens · not priced"), "{text}");
    assert!(text.contains("CODEX'S TOOLBOX"), "{text}");
    assert!(
        !text.contains("$0") && !text.contains("list prices"),
        "{text}"
    );
}

#[test]
fn compressed_and_archived_codex_transcripts_are_read() {
    let home = Home::new();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codex/rollout-2026-06-01T10-00-00-0b1e4c2a.jsonl.zst"
    );
    home.write(
        ".codex/archived_sessions/rollout-a.jsonl.zst",
        fs::read(fixture).unwrap(),
    );
    fs::create_dir_all(home.path().join(".codex/sessions")).unwrap();
    home.save_choices(&[(home.key("codex", ".codex/sessions"), true)]);
    let json = home.json(&["--only", "agents"]);
    let a = &json["agents"];
    assert_eq!(a["sessions"], 1, "{json:#}");
    assert_eq!(a["prompts"]["prompts"], 3);
    assert_eq!(a["shell_commands"], 2);
    assert_eq!(a["tokens"]["input"], 1_300);
}

#[test]
fn explains_what_isnt_selected() {
    let home = Home::new();
    home.save_choices(&[(home.key("zsh", ".zsh_history"), false)]);

    let output = home.run(&["--only", "agents"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bangbang setup"), "{stderr}");

    // Windows runners may have a real PowerShell history this test can't hide.
    if !cfg!(windows) {
        let output = home.run(&["--only", "shell"]);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("no shell history is selected"), "{stderr}");
    }
}

#[test]
fn files_and_setup_have_rules() {
    let home = Home::new();
    let output = home.run(&["--only", "agents", "--file", "x"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--only agents"));

    let output = home.run(&["setup"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("terminal"));
}

#[test]
fn a_broken_config_says_how_to_fix_it() {
    let home = Home::new();
    fs::write(home.config(), "sources = [").unwrap();
    let output = home.run(&["--json"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("delete it to choose again"), "{stderr}");
}
