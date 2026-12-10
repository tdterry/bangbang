//! End-to-end: fixture history files → report → JSON and text snapshots.

use std::path::{Path, PathBuf};
use std::process::Command;

use bangbang::aliases::Aliases;
use bangbang::render::{ColorLevel, Painter, text};
use bangbang::sources::{self, Shell};
use bangbang::stats::{self, Options, Report};
use jiff::tz::TimeZone;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn report(files: &[(&str, Shell)], top: usize) -> Report {
    let histories: Vec<_> = files
        .iter()
        .map(|(name, shell)| sources::load(&fixture(name), *shell).unwrap())
        .collect();
    let aliases = Aliases::from_dump(&std::fs::read_to_string(fixture("aliases.txt")).unwrap());
    stats::build(
        &histories,
        &aliases,
        &Options {
            year: 2026,
            tz: TimeZone::UTC,
            top,
            home: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
        },
    )
}

fn plain_text(report: &Report, columns: usize) -> String {
    text::render(
        report,
        &Painter::new(ColorLevel::None),
        &TimeZone::UTC,
        columns,
    )
}

#[test]
fn zsh_and_bash_report() {
    let report = report(
        &[("zsh_history", Shell::Zsh), ("bash_history", Shell::Bash)],
        10,
    );
    insta::assert_snapshot!(
        "zsh_and_bash_json",
        serde_json::to_string_pretty(&report).unwrap()
    );
    insta::assert_snapshot!("zsh_and_bash_text", plain_text(&report, 80));
}

#[test]
fn narrow_terminal_uses_compact_layout() {
    let report = report(&[("zsh_history", Shell::Zsh)], 3);
    insta::assert_snapshot!("narrow_text", plain_text(&report, 60));
}

#[test]
fn untimed_bash_history_explains_itself() {
    let report = report(&[("bash_history_untimed", Shell::Bash)], 5);
    let text = plain_text(&report, 80);
    assert!(text.contains("5 commands have no timestamps"), "{text}");
    assert!(text.contains("HISTTIMEFORMAT"), "{text}");
}

#[test]
fn cli_prints_json_for_a_given_file() {
    let output = Command::new(env!("CARGO_BIN_EXE_bangbang"))
        .args(["--json", "--year", "2026", "--no-aliases", "--file"])
        .arg(fixture("bash_history"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["totals"]["commands"], 5);
    assert_eq!(json["sources"][0]["shell"], "bash");
}

#[test]
fn cli_asks_for_a_format_it_cannot_guess() {
    let output = Command::new(env!("CARGO_BIN_EXE_bangbang"))
        .arg("--file")
        .arg(fixture("aliases.txt"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--format"));
}
