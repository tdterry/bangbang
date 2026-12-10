use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;

use bangbang::agents::pricing::Pricing;
use bangbang::agents::{self, AgentLog};
use bangbang::aliases::Aliases;
use bangbang::config::{self, Config};
use bangbang::render::checklist::{self, Item};
use bangbang::render::{ColorLevel, ThemeName, live, text};
use bangbang::scan::{self, Found, Only};
use bangbang::sources::{self, History, Locations, Shell, display_path};
use bangbang::stats::{self, Report};

/// Your year in the shell, re-run. !!
///
/// Reads your shell history (and, if you say so, your coding agents' logs) and recaps your
/// year: top commands, top subcommands, and more. Everything stays on your machine.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Year to recap. Defaults to the current year.
    #[arg(long)]
    year: Option<i16>,

    /// Recap only your shell history, or only your coding agents.
    #[arg(long, value_enum)]
    only: Option<Only>,

    /// Print the whole report at once instead of playing it as a slideshow. This is the
    /// default when output isn't a terminal.
    #[arg(long = "static")]
    static_output: bool,

    /// Start the slideshow playing on its own, moving on SECONDS (default 4) after each card
    /// settles. Pressing `a` in the slideshow does the same. Moving by hand stops it.
    #[arg(long, value_name = "SECONDS", num_args = 0..=1, default_missing_value = "4",
          conflicts_with_all = ["static_output", "json"])]
    autoplay: Option<f32>,

    /// Play the slideshow without animations: each card appears finished.
    #[arg(long, conflicts_with_all = ["static_output", "json"])]
    no_animation: bool,

    /// Print the stats as JSON.
    #[arg(long)]
    json: bool,

    /// Read this history file instead of finding them automatically. Repeatable. Skips the
    /// saved choices from `bangbang setup`.
    #[arg(long = "file", value_name = "PATH")]
    files: Vec<PathBuf>,

    /// Format of the --file history files. Guessed from their contents when omitted.
    #[arg(long, value_enum, requires = "files")]
    format: Option<Shell>,

    /// Read aliases from the output of the `alias` command (`-` for stdin), e.g.
    /// `alias | bangbang --aliases -`. Repeatable.
    #[arg(long, value_name = "PATH")]
    aliases: Vec<PathBuf>,

    /// Count aliases as typed instead of expanding them.
    #[arg(long)]
    no_aliases: bool,

    /// How many entries each top list shows.
    #[arg(long, default_value_t = 10, value_name = "N")]
    top: usize,

    /// Color theme.
    #[arg(long, value_enum, default_value_t = ThemeName::Neon)]
    theme: ThemeName,

    /// Draw with plain ASCII instead of box-drawing and block characters, for old consoles
    /// and fonts that lack them.
    #[arg(long)]
    ascii: bool,

    /// Turn off colors. Setting NO_COLOR does the same.
    #[arg(long)]
    no_color: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Choose which shell histories and coding-agent logs go into your recap. Your answers
    /// are saved for next time.
    Setup,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let tz = TimeZone::system();
    let year = cli.year.unwrap_or_else(|| ZonedDateTime::now().year());
    let locations = Locations::from_env();
    let home = locations.home.clone();
    let interactive = io::stdout().is_terminal() && io::stdin().is_terminal();

    if let Some(Command::Setup) = cli.command {
        return setup(&cli, &locations, &tz, interactive);
    }
    // Never stop to ask when the output is going to a script.
    let Some((histories, agent_logs)) =
        choose_sources(&cli, &locations, &tz, interactive && !cli.json)?
    else {
        return Ok(());
    };

    // Agents first: the shell side also counts the span their logs cover, to compare.
    let agents = if agent_logs.is_empty() {
        None
    } else {
        // Prices can be overridden next to the config file.
        let pricing = match config::path(&locations, |key| std::env::var_os(key)) {
            Some(path) => Pricing::with_overrides(&path.with_file_name("pricing.toml"))?,
            None => Pricing::embedded(),
        };
        let logs: Vec<&AgentLog> = agent_logs.iter().collect();
        Some(agents::build(
            &logs,
            &agents::Options {
                year,
                tz: tz.clone(),
                home: home.as_deref(),
                pricing: &pricing,
                now: jiff::Timestamp::now(),
                top: cli.top,
            },
        ))
    };
    // Compare over the span the agents' commands are known for.
    let window = agents.as_ref().and_then(|a| a.transcript_span);
    let shell = if histories.is_empty() {
        None
    } else {
        let mut histories = histories;
        sources::mark_duplicates(&mut histories);
        let aliases = load_aliases(&cli, home.as_deref())?;
        Some(stats::build(
            &histories,
            &aliases,
            &stats::Options {
                year,
                tz: tz.clone(),
                top: cli.top,
                home: home.clone(),
                command_exists: Some(on_path),
                window,
            },
        ))
    };
    let crossover = match (&shell, &agents) {
        (Some(shell), Some(agents)) => stats::crossover::build(shell, agents),
        _ => None,
    };
    let report = Report {
        year,
        shell,
        agents,
        crossover,
    };

    if !cli.json && !cli.static_output && interactive {
        return live::run(
            &report,
            &live::Options {
                level: color_level(cli.no_color),
                ascii: cli.ascii,
                theme: cli.theme,
                tz: &tz,
                autoplay: cli.autoplay.is_some(),
                autoplay_delay: std::time::Duration::from_secs_f32(
                    cli.autoplay.unwrap_or(4.0).clamp(0.0, 3600.0),
                ),
                animate: !cli.no_animation,
            },
        )
        .context("could not run the animated recap; try --static");
    }

    let output = if cli.json {
        serde_json::to_string_pretty(&report)? + "\n"
    } else {
        text::render(
            &report,
            &text::Options {
                level: color_level(cli.no_color),
                ascii: cli.ascii,
                theme: cli.theme,
                columns: terminal_columns(),
                tz: &tz,
            },
        )
    };
    write_stdout(&output)
}

/// Everything found on this machine, in checklist order: shell histories, then agent logs.
struct Scan {
    histories: Vec<History>,
    agent_logs: Vec<AgentLog>,
    found: Vec<Found>,
}

fn scan(locations: &Locations, tz: &TimeZone) -> Scan {
    let mut histories = Vec::new();
    for (path, shell) in sources::discover(locations, |key| std::env::var_os(key)) {
        match sources::load(&path, shell) {
            Ok(history) => histories.push(history),
            Err(err) => eprintln!("bangbang: skipping {}: {err}", path.display()),
        }
    }
    let agent_logs = agents::discover(locations, |key| std::env::var_os(key));
    let home = locations.home.as_deref();
    let found = histories
        .iter()
        .map(|h| Found::shell(h, home, tz))
        .chain(agent_logs.iter().map(|log| Found::agent(log, home, tz)))
        .collect();
    Scan {
        histories,
        agent_logs,
        found,
    }
}

/// The histories and agent logs to recap: the `--file`s if given, else what was found, as
/// chosen in the checklist (asked about only for sources not seen before) and saved.
/// `None` means the checklist was cancelled.
fn choose_sources(
    cli: &Cli,
    locations: &Locations,
    tz: &TimeZone,
    can_ask: bool,
) -> Result<Option<(Vec<History>, Vec<AgentLog>)>> {
    if !cli.files.is_empty() {
        if cli.only == Some(Only::Agents) {
            bail!("--file reads shell history, so it can't be combined with --only agents");
        }
        return Ok(Some((load_files(cli)?, Vec::new())));
    }

    let Scan {
        histories,
        agent_logs,
        found,
    } = scan(locations, tz);
    if found.is_empty() {
        bail!(
            "no shell history or agent logs found. Point bangbang at a history file with --file PATH."
        );
    }

    let config_path = config::path(locations, |key| std::env::var_os(key));
    let mut config = match &config_path {
        Some(path) => Config::load(path)?,
        None => Config::default(),
    };
    let new = scan::undecided(&found, &config);
    if let (true, false, Some(path)) = (can_ask, new.is_empty(), &config_path) {
        let first_time = config.sources.is_empty();
        let (title, intro) = if first_time {
            (
                "What goes in your recap?",
                "Here's what bangbang found on this computer. Pick what to include; nothing leaves this machine.",
            )
        } else {
            (
                "Found something new",
                "These weren't here last time. Include them in your recap?",
            )
        };
        let items = new.iter().map(|f| Item::new(f, true)).collect();
        let Some(choices) =
            checklist::run(items, checklist_options(cli, title, intro, path, locations))
                .context("could not show the checklist; try `bangbang --static`")?
        else {
            return Ok(None);
        };
        for (found, choice) in new.iter().zip(choices) {
            config.sources.insert(found.key.clone(), choice);
        }
        config.save(path)?;
    }

    let selected = scan::selected(&found, &config, cli.only);
    let (shell_chosen, agents_chosen) = selected.split_at(histories.len());
    let histories: Vec<History> = histories
        .into_iter()
        .zip(shell_chosen)
        .filter_map(|(h, &keep)| keep.then_some(h))
        .collect();
    let agent_logs: Vec<AgentLog> = agent_logs
        .into_iter()
        .zip(agents_chosen)
        .filter_map(|(log, &keep)| keep.then_some(log))
        .collect();
    if histories.is_empty() && agent_logs.is_empty() {
        bail!(match cli.only {
            Some(Only::Shell) =>
                "no shell history is selected. Run `bangbang setup` to choose some.",
            Some(Only::Agents) => {
                "no coding-agent logs are selected. Run `bangbang setup` to include them."
            }
            None => "nothing is selected to recap. Run `bangbang setup` to choose.",
        });
    }
    Ok(Some((histories, agent_logs)))
}

/// `bangbang setup`: the checklist for everything found, then save.
fn setup(cli: &Cli, locations: &Locations, tz: &TimeZone, interactive: bool) -> Result<()> {
    if !interactive {
        bail!("`bangbang setup` asks its questions in a terminal; run it in one");
    }
    let path = config::path(locations, |key| std::env::var_os(key))
        .context("can't tell where to save settings; set BANGBANG_CONFIG to a file path")?;
    let mut config = Config::load(&path)?;
    let Scan { found, .. } = scan(locations, tz);
    if found.is_empty() {
        bail!("no shell history or agent logs found on this computer");
    }
    let items = found
        .iter()
        .map(|f| Item::new(f, config.choice(&f.key).unwrap_or(true)))
        .collect();
    let opts = checklist_options(
        cli,
        "What goes in your recap?",
        "Pick what to include; nothing leaves this machine.",
        &path,
        locations,
    );
    match checklist::run(items, opts).context("could not show the checklist")? {
        Some(choices) => {
            for (found, choice) in found.iter().zip(choices) {
                config.sources.insert(found.key.clone(), choice);
            }
            config.save(&path)?;
            println!(
                "Saved to {}.",
                display_path(&path, locations.home.as_deref())
            );
        }
        None => println!("Nothing changed."),
    }
    Ok(())
}

fn checklist_options(
    cli: &Cli,
    title: &str,
    intro: &str,
    config_path: &Path,
    locations: &Locations,
) -> checklist::Options {
    checklist::Options {
        level: color_level(cli.no_color),
        ascii: cli.ascii,
        theme: cli.theme,
        title: title.to_string(),
        intro: intro.to_string(),
        saved_to: Some(display_path(config_path, locations.home.as_deref())),
    }
}

/// The `--file` histories, read as `--format` or as their contents suggest.
fn load_files(cli: &Cli) -> Result<Vec<History>> {
    cli.files
        .iter()
        .map(|path| {
            let shell = match cli.format {
                Some(shell) => shell,
                None => sources::sniff(path)
                    .with_context(|| format!("can't read {}", path.display()))?
                    .with_context(|| {
                        format!(
                            "can't tell which shell wrote {}; pass --format (zsh, bash, fish, pwsh, atuin, or nushell)",
                            path.display()
                        )
                    })?,
            };
            sources::load(path, shell).with_context(|| format!("can't read {}", path.display()))
        })
        .collect()
}

/// Aliases defined in the usual rc files, plus any `--aliases` files.
fn load_aliases(cli: &Cli, home: Option<&Path>) -> Result<Aliases> {
    let mut aliases = Aliases::default();
    if cli.no_aliases {
        return Ok(aliases);
    }
    let mut rc_files = Vec::new();
    if let Some(zdotdir) = std::env::var_os("ZDOTDIR") {
        rc_files.push(PathBuf::from(zdotdir).join(".zshrc"));
    }
    if let Some(home) = home {
        for name in [
            ".zshrc",
            ".bashrc",
            ".bash_profile",
            ".bash_aliases",
            ".aliases",
            ".zsh_aliases",
        ] {
            rc_files.push(home.join(name));
        }
    }
    for path in rc_files {
        if let Ok(text) = std::fs::read_to_string(&path) {
            aliases.add_rc(&text);
        }
    }
    for path in &cli.aliases {
        let text = if path.as_os_str() == "-" {
            let mut text = String::new();
            io::stdin()
                .read_to_string(&mut text)
                .context("can't read aliases from stdin")?;
            text
        } else {
            std::fs::read_to_string(path)
                .with_context(|| format!("can't read aliases from {}", path.display()))?
        };
        aliases.add_dump(&text);
    }
    Ok(aliases)
}

/// Whether `name` is an executable on `PATH`, trying Windows' `PATHEXT` extensions too.
fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let extensions: Vec<String> = std::env::var("PATHEXT")
        .map(|e| e.split(';').map(str::to_lowercase).collect())
        .unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        dir.join(name).is_file()
            || extensions
                .iter()
                .any(|ext| dir.join(format!("{name}{ext}")).is_file())
    })
}

fn color_level(no_color: bool) -> ColorLevel {
    if no_color {
        return ColorLevel::None;
    }
    // Honors NO_COLOR, FORCE_COLOR, and whether stdout is a terminal.
    match supports_color::on(supports_color::Stream::Stdout) {
        Some(level) if level.has_16m => ColorLevel::TrueColor,
        Some(level) if level.has_256 => ColorLevel::Ansi256,
        Some(_) => ColorLevel::Basic,
        None => ColorLevel::None,
    }
}

/// The width to draw at: `$COLUMNS` when set, else the terminal's width, else 80.
fn terminal_columns() -> u16 {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .or_else(|| {
            ratatui::crossterm::terminal::size()
                .ok()
                .map(|(columns, _)| columns)
        })
        .filter(|&c| c > 0)
        .unwrap_or(80)
}

/// Writes to stdout, quietly stopping if the reader goes away (`bangbang | head`).
fn write_stdout(output: &str) -> Result<()> {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}
