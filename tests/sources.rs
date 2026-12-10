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
    /// A home folder with a zsh history and two Claude Code sessions.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir };
        home.write(
            ".zsh_history",
            &format!(": {JUNE_2026}:0;git status\n: {}:0;ls\n", JUNE_2026 + 60),
        );
        for name in ["-work-app/one.jsonl", "-work-app/two.jsonl"] {
            home.write(&format!(".claude/projects/{name}"), "{}\n");
        }
        home
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, name: &str, text: &str) {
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
    assert!(text.contains("2 coding-agent sessions"), "{text}");
    assert!(text.contains("Claude Code"), "{text}");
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
