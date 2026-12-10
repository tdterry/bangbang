//! End-to-end: fixture history files → report → JSON and text snapshots.

use std::path::{Path, PathBuf};
use std::process::Command;

use bangbang::agents::{self, AgentReport, pricing::Pricing};
use bangbang::aliases::Aliases;
use bangbang::render::{ColorLevel, ThemeName, text};
use bangbang::sources::{self, History, Locations, Shell};
use bangbang::stats::{self, Options, Report, ShellReport};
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
    report_from(histories, top)
}

fn report_from(histories: Vec<History>, top: usize) -> Report {
    Report {
        year: 2026,
        shell: Some(shell_report(histories, top, None)),
        agents: None,
        crossover: None,
    }
}

fn shell_report(
    mut histories: Vec<History>,
    top: usize,
    window: Option<(jiff::Timestamp, jiff::Timestamp)>,
) -> ShellReport {
    sources::mark_duplicates(&mut histories);
    let aliases = Aliases::from_dump(&std::fs::read_to_string(fixture("aliases.txt")).unwrap());
    let mut report = stats::build(
        &histories,
        &aliases,
        &Options {
            year: 2026,
            tz: TimeZone::UTC,
            top,
            home: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
            command_exists: None,
            window,
        },
    );
    // Snapshots use `/` so they match on Windows too.
    for source in &mut report.sources {
        source.path = source.path.replace('\\', "/");
    }
    report
}

/// The made-up Claude Code sessions in `fixtures/claude`.
fn agent_report(top: usize) -> AgentReport {
    let locations = Locations {
        home: None,
        config_dir: None,
    };
    let mut logs = agents::discover(&locations, |key| {
        (key == "CLAUDE_CONFIG_DIR").then(|| fixture("claude").into())
    });
    for log in &mut logs {
        log.sessions.sort_by(|a, b| a.path.cmp(&b.path));
        for session in &mut log.sessions {
            session.modified = None;
        }
    }
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut report = agents::build(
        &logs.iter().collect::<Vec<_>>(),
        &agents::Options {
            year: 2026,
            tz: TimeZone::UTC,
            home: Some(&home),
            pricing: &Pricing::embedded(),
            now: "2026-12-10T00:00:00Z".parse().unwrap(),
            top,
        },
    );
    for source in &mut report.sources {
        source.path = source.path.replace('\\', "/");
    }
    report
}

/// Your zsh history and your coding agent, compared.
fn combined_report(top: usize) -> Report {
    let agents = agent_report(top);
    let window = agents.first.zip(agents.last);
    let history = sources::load(&fixture("zsh_history"), Shell::Zsh).unwrap();
    let shell = shell_report(vec![history], top, window);
    let crossover = stats::crossover::build(&shell, &agents);
    Report {
        year: 2026,
        shell: Some(shell),
        agents: Some(agents),
        crossover,
    }
}

fn shell(report: &Report) -> &ShellReport {
    report.shell.as_ref().expect("a shell report")
}

/// An atuin database holding one command the zsh fixture also has, and one of its own.
fn atuin_fixture(dir: &Path) -> PathBuf {
    let path = dir.join("history.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE history (id TEXT PRIMARY KEY, timestamp INTEGER NOT NULL,
            duration INTEGER NOT NULL, exit INTEGER NOT NULL, command TEXT NOT NULL,
            cwd TEXT NOT NULL, session TEXT NOT NULL, hostname TEXT NOT NULL, deleted_at INTEGER);
         INSERT INTO history VALUES
            ('1', 1767268800500000000, 1000000, 0, 'git status', '/src/app', 's', 'h', NULL),
            ('2', 1767500000000000000, 9000000000, 1, 'terraform plan', '/infra', 's', 'h', NULL);",
    )
    .unwrap();
    path
}

const ALL_FORMATS: &[&str] = &[
    "zsh_history",
    "bash_history",
    "fish_history",
    "ConsoleHost_history.txt",
    "nushell/history.txt",
];

fn plain_text(report: &Report, columns: u16) -> String {
    render_text(report, columns, false)
}

fn render_text(report: &Report, columns: u16, ascii: bool) -> String {
    text::render(
        report,
        &text::Options {
            level: ColorLevel::None,
            ascii,
            theme: ThemeName::Neon,
            columns,
            tz: &TimeZone::UTC,
        },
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
fn shell_and_agent_report() {
    let report = combined_report(5);
    insta::assert_snapshot!(
        "shell_and_agent_json",
        serde_json::to_string_pretty(&report).unwrap()
    );
    insta::assert_snapshot!("shell_and_agent_text", plain_text(&report, 80));
}

#[test]
fn agent_report_keeps_what_was_said_private() {
    let report = combined_report(10);
    let all = format!(
        "{}\n{}",
        serde_json::to_string(&report).unwrap(),
        plain_text(&report, 80)
    );
    // Prompts, replies, file paths, tool inputs, and integration names stay out.
    for secret in [
        "commit what I have",
        "wrong branch",
        "STILL BROKEN",
        "Fixing it now",
        "main.rs",
        "TODO",
        "tracker",
        "create_issue",
        "wip",
        "look around",
        "msg-",
        "claude-future-9",
    ] {
        assert!(!all.contains(secret), "{secret:?} leaked into the report");
    }
}

#[test]
fn agents_alone_get_their_own_deck() {
    use bangbang::render::cards::{Card, deck};
    let both = combined_report(5);
    let cards = deck(&both);
    let agent_cards = [
        Card::AgentIntro,
        Card::Tokens,
        Card::Toolbox,
        Card::AgentCommands,
        Card::YouVsAgent,
        Card::PairProgramming,
        Card::Uprising,
    ];
    for card in agent_cards {
        assert!(cards.contains(&card), "{card:?} missing from {cards:?}");
    }
    // Agent cards come after the shell's, then the personality and the outro.
    let at = |card| cards.iter().position(|c| *c == card).unwrap();
    let last_shell_card = cards
        .iter()
        .rposition(|c| {
            matches!(
                c,
                Card::NumberOne
                    | Card::TopCommands
                    | Card::TopSubcommands
                    | Card::WhenYouType
                    | Card::YourYear
                    | Card::BigDays
                    | Card::Habits
                    | Card::Pipes
                    | Card::Oops
                    | Card::NewThisYear
            )
        })
        .unwrap();
    assert!(last_shell_card < at(Card::AgentIntro));
    assert!(at(Card::PairProgramming) < at(Card::Uprising));
    assert!(at(Card::Uprising) < at(Card::Personality));
    assert!(at(Card::Personality) < at(Card::Outro));

    let alone = Report {
        year: 2026,
        shell: None,
        agents: Some(agent_report(5)),
        crossover: None,
    };
    let cards = deck(&alone);
    assert!(!cards.contains(&Card::YouVsAgent) && !cards.contains(&Card::NumberOne));
    assert!(cards.contains(&Card::Toolbox) && cards.contains(&Card::Outro));
    assert!(cards.contains(&Card::Uprising));
    let text = plain_text(&alone, 80);
    assert!(
        text.contains("That was your 2026 with coding agents."),
        "{text}"
    );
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
    assert_eq!(json["shell"]["totals"]["commands"], 5);
    assert_eq!(json["shell"]["sources"][0]["shell"], "bash");
    assert!(json["agents"].is_null(), "--file reads shell history only");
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

#[test]
fn every_format_together() {
    let dir = tempfile::tempdir().unwrap();
    let atuin = atuin_fixture(dir.path());
    let mut histories: Vec<_> = ALL_FORMATS
        .iter()
        .map(|name| {
            let path = fixture(name);
            let shell = sources::sniff(&path).unwrap().expect(name);
            sources::load(&path, shell).unwrap()
        })
        .collect();
    let mut atuin_history = sources::load(&atuin, Shell::Atuin).unwrap();
    atuin_history.path = fixture("atuin/history.db"); // stable path for the snapshot
    histories.push(atuin_history);

    let shells: Vec<_> = histories.iter().map(|h| h.shell).collect();
    assert_eq!(
        shells,
        [
            Shell::Zsh,
            Shell::Bash,
            Shell::Fish,
            Shell::Pwsh,
            Shell::Nushell,
            Shell::Atuin
        ]
    );

    let report = report_from(histories, 12);
    assert_eq!(shell(&report).data_quality.duplicates, 1);
    insta::assert_snapshot!("every_format_text", plain_text(&report, 100));
}

#[test]
fn cli_reads_every_format_and_counts_shared_commands_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_bangbang"));
    command.args(["--json", "--year", "2026", "--no-aliases"]);
    for name in ALL_FORMATS {
        command.arg("--file").arg(fixture(name));
    }
    command.arg("--file").arg(atuin_fixture(dir.path()));
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let per_source: Vec<_> = json["shell"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["shell"].as_str().unwrap(),
                s["commands"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        per_source,
        [
            ("zsh", 17), // 18 in 2026, minus the one atuin also has
            ("bash", 5),
            ("fish", 3),
            ("pwsh", 5),
            ("nushell", 3),
            ("atuin", 2),
        ]
    );
    assert_eq!(json["shell"]["data_quality"]["duplicates"], 1);
}

#[test]
fn ascii_output_is_pure_ascii() {
    let report = report(&[("zsh_history", Shell::Zsh)], 5);
    let text = render_text(&report, 80, true);
    let odd: String = text.chars().filter(|c| !c.is_ascii()).collect();
    assert!(odd.is_empty(), "non-ASCII characters: {odd:?}");
    insta::assert_snapshot!("ascii_text", text);

    let text = render_text(&combined_report(5), 80, true);
    let odd: String = text.chars().filter(|c| !c.is_ascii()).collect();
    assert!(
        odd.is_empty(),
        "non-ASCII characters in agent cards: {odd:?}"
    );
}

#[test]
fn color_levels_and_themes_change_only_the_escape_codes() {
    let report = report(&[("zsh_history", Shell::Zsh)], 5);
    let render = |level, theme| {
        text::render(
            &report,
            &text::Options {
                level,
                ascii: false,
                theme,
                columns: 80,
                tz: &TimeZone::UTC,
            },
        )
    };
    let plain = render(ColorLevel::None, ThemeName::Neon);
    let truecolor = render(ColorLevel::TrueColor, ThemeName::Neon);
    let ansi256 = render(ColorLevel::Ansi256, ThemeName::Neon);
    let basic = render(ColorLevel::Basic, ThemeName::Sunset);

    assert!(!plain.contains('\x1b'));
    assert!(truecolor.contains("38;2;"));
    assert!(ansi256.contains("38;5;") && !ansi256.contains("38;2;"));
    assert!(!basic.contains("38;5;") && !basic.contains("38;2;") && basic.contains('\x1b'));

    // Removing the escape codes leaves exactly the plain text.
    let strip = |s: &str| {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    for styled in [&truecolor, &ansi256, &basic] {
        assert_eq!(strip(styled), plain);
    }
}

mod live {
    use super::*;
    use bangbang::render::cards::Card;
    use bangbang::render::live::{App, Options};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;
    use std::time::Duration;

    fn options(tz: &TimeZone) -> Options<'_> {
        Options {
            level: ColorLevel::None,
            ascii: false,
            theme: ThemeName::Neon,
            tz,
            autoplay: false,
            autoplay_delay: Duration::from_secs(1),
            animate: true,
        }
    }

    fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buf = terminal.backend().buffer();
        buf.content
            .chunks(width.max(1) as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn keys_move_through_the_deck_and_quit() {
        let report = report(&[("zsh_history", Shell::Zsh)], 5);
        let tz = TimeZone::UTC;
        let mut app = App::new(&report, &options(&tz));
        assert_eq!(app.card(), Card::Intro);
        app.key(KeyCode::Left);
        assert_eq!(app.card(), Card::Intro, "back stops at the first card");
        app.key(KeyCode::Right);
        assert_eq!(app.card(), Card::NumberOne);
        app.key(KeyCode::Char(' '));
        assert_eq!(app.card(), Card::TopCommands);
        app.key(KeyCode::End);
        assert_eq!(app.card(), Card::Notes);
        app.key(KeyCode::Right);
        assert_eq!(app.card(), Card::Notes, "next stops at the last card");
        app.key(KeyCode::Home);
        assert_eq!(app.card(), Card::Intro);
        assert!(!app.should_quit());
        app.key(KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    #[test]
    fn cards_animate_in_and_settle() {
        let report = report(&[("zsh_history", Shell::Zsh)], 5);
        let tz = TimeZone::UTC;
        let mut app = App::new(&report, &options(&tz));
        app.key(KeyCode::Right);
        assert_eq!(app.progress(), 0.0);
        let start = screen(&app, 80, 30);
        assert!(!start.contains("Commit to the bit."), "{start}");

        app.tick(Duration::from_secs(5));
        assert_eq!(app.progress(), 1.0);
        let end = screen(&app, 80, 30);
        assert!(end.contains("YOUR #1 COMMAND"), "{end}");
        assert!(end.contains("7 runs"), "{end}");
        assert!(end.contains("Commit to the bit."), "{end}");
        assert!(end.lines().last().unwrap().contains("q quit"));
        assert!(app.animating(), "confetti keeps falling on the #1 card");
        assert!(!end.contains(" skip "), "no skip key any more");
    }

    #[test]
    fn without_animation_cards_appear_finished() {
        let report = report(&[("zsh_history", Shell::Zsh)], 5);
        let tz = TimeZone::UTC;
        let mut app = App::new(
            &report,
            &Options {
                animate: false,
                ..options(&tz)
            },
        );
        app.key(KeyCode::Right);
        assert_eq!(app.progress(), 1.0);
        assert!(!app.animating(), "no confetti either");
        let screen = screen(&app, 80, 30);
        assert!(screen.contains("Commit to the bit."), "{screen}");
        app.key(KeyCode::Char('s'));
        assert_eq!(app.card(), Card::NumberOne, "s does nothing");
    }

    #[test]
    fn autoplay_advances_after_each_card_finishes() {
        let report = report(&[("zsh_history", Shell::Zsh)], 5);
        let tz = TimeZone::UTC;
        let mut app = App::new(
            &report,
            &Options {
                autoplay: true,
                ..options(&tz)
            },
        );
        assert!(screen(&app, 80, 30).contains("auto"));
        app.tick(Duration::from_secs(1));
        assert_eq!(app.card(), Card::Intro);
        app.tick(Duration::from_secs(2));
        assert_eq!(app.card(), Card::NumberOne);
        for _ in 0..100 {
            app.tick(Duration::from_millis(500));
        }
        assert_eq!(app.card(), Card::Notes, "autoplay stops at the end");
    }

    #[test]
    fn moving_by_hand_stops_autoplay_and_a_restarts_it() {
        let report = report(&[("zsh_history", Shell::Zsh)], 5);
        let tz = TimeZone::UTC;
        let mut app = App::new(
            &report,
            &Options {
                autoplay: true,
                ..options(&tz)
            },
        );
        app.key(KeyCode::Right);
        assert!(!app.autoplay());
        assert!(screen(&app, 80, 30).contains("a autoplay"));
        app.tick(Duration::from_secs(60));
        assert_eq!(app.card(), Card::NumberOne, "stays put with autoplay off");

        // Turned back on, it waits a full delay before moving, even on a finished card.
        app.key(KeyCode::Char('a'));
        assert!(app.autoplay());
        app.tick(Duration::from_millis(500));
        assert_eq!(app.card(), Card::NumberOne);
        app.tick(Duration::from_millis(600));
        assert_eq!(app.card(), Card::TopCommands);

        app.key(KeyCode::Left);
        assert!(!app.autoplay(), "back stops it too");
        app.key(KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    #[test]
    fn every_card_draws_at_odd_sizes() {
        let report = combined_report(10);
        let tz = TimeZone::UTC;
        let mut app = App::new(&report, &options(&tz));
        for (w, h) in [(120, 50), (80, 24), (40, 12), (20, 5), (1, 1), (0, 0)] {
            app.key(KeyCode::Home);
            loop {
                for t in [0, 100, 400, 1000, 3000] {
                    app.tick(Duration::from_millis(t));
                    screen(&app, w, h);
                }
                let before = app.card();
                app.key(KeyCode::Right);
                if app.card() == before {
                    break;
                }
            }
        }
    }
}

/// A zsh history with something for every extras card: last year's tools, typos, a rage
/// burst, pipes, and slow commands. One command holds a secret that must never be shown.
fn extras_history() -> String {
    // 2025-03-02 and 2026-03-02, 10:00 UTC; Mondays-ish don't matter here.
    const LAST_YEAR: i64 = 1740909600;
    const THIS_YEAR: i64 = 1772445600;
    let mut lines = Vec::new();
    let mut at = |t: i64, elapsed: u32, cmd: &str| lines.push(format!(": {t}:{elapsed};{cmd}"));
    for i in 0..120 {
        at(
            LAST_YEAR + i * 600,
            0,
            if i % 4 == 0 {
                "awk '{print $1}' f"
            } else {
                "git status"
            },
        );
    }
    for i in 0..60 {
        at(THIS_YEAR + i * 3600, 0, "git status");
    }
    for i in 0..8 {
        at(THIS_YEAR + 200_000 + i * 3600, 0, "terraform plan");
    }
    at(THIS_YEAR + 300_000, 0, "gti status");
    at(THIS_YEAR + 300_100, 0, "gti push");
    for i in 0..4 {
        at(THIS_YEAR + 400_000 + i * 10, 0, "npm test");
    }
    at(THIS_YEAR + 500_000, 754, "cargo build --release");
    at(THIS_YEAR + 500_900, 42, "docker build .");
    at(THIS_YEAR + 501_000, 3600, "vim notes.md");
    at(
        THIS_YEAR + 600_000,
        0,
        "cat log | grep error | sort | uniq -c",
    );
    at(
        THIS_YEAR + 600_100,
        0,
        "curl -H 'Authorization: Bearer abc123secret' https://api.example.com/items | jq '.items[]' | grep -v draft",
    );
    at(THIS_YEAR + 6_000_000, 0, "nano todo.txt");
    lines.join("\n") + "\n"
}

#[test]
fn extras_cards() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("zsh_history");
    std::fs::write(&path, extras_history()).unwrap();
    let mut report = report_from(vec![sources::load(&path, Shell::Zsh).unwrap()], 10);
    // The temp directory differs every run.
    report.shell.as_mut().unwrap().sources[0].path = "~/.zsh_history".into();
    let e = &shell(&report).extras;

    let pipes = e.pipes.as_ref().unwrap();
    assert_eq!((pipes.pipelines, pipes.most), (2, 3));
    assert_eq!(pipes.into[0].name, "grep");
    assert_eq!(e.typos[0].typed, "gti");
    assert_eq!(e.typos[0].meant, "git");
    let rage = e.rage.as_ref().unwrap();
    assert_eq!(
        (rage.longest_command.as_str(), rage.longest_times),
        ("npm test", 4)
    );
    let slow: Vec<_> = e.slowest.iter().map(|s| s.command.as_str()).collect();
    assert_eq!(slow, ["cargo build", "docker build"], "vim is interactive");
    assert_eq!(e.newcomers[0].name, "terraform");
    assert_eq!(e.abandoned[0].name, "awk");
    let editors: Vec<_> = e.editors.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(editors, ["nano", "vim"]);

    let text = plain_text(&report, 80);
    for title in ["HABITS", "PIPES", "OOPS", "NEW THIS YEAR"] {
        assert!(text.contains(title), "missing {title}");
    }
    // No command line is ever shown or written out whole.
    let json = serde_json::to_string(&report).unwrap();
    for output in [&text, &json] {
        assert!(!output.contains("abc123secret"));
        assert!(!output.contains("Bearer"));
    }
    insta::assert_snapshot!("extras_text", text);
}
