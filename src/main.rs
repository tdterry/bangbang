use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;

use bangbang::aliases::Aliases;
use bangbang::render::{ColorLevel, ThemeName, live, text};
use bangbang::sources::{self, History, Locations, Shell};
use bangbang::stats;

/// Your year in the shell, re-run. !!
///
/// Reads your shell history and recaps your year: top commands, top subcommands, and more.
/// Everything stays on your machine.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Year to recap. Defaults to the current year.
    #[arg(long)]
    year: Option<i16>,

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

    /// Read this history file instead of finding them automatically. Repeatable.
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

    /// Show only the last part of each directory (`…/app` instead of `~/clients/acme/app`).
    #[arg(long)]
    private: bool,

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

fn main() -> Result<()> {
    let cli = Cli::parse();
    let tz = TimeZone::system();
    let year = cli.year.unwrap_or_else(|| ZonedDateTime::now().year());
    let locations = Locations::from_env();
    let home = locations.home.clone();

    let mut histories = load_histories(&cli, &locations)?;
    sources::mark_duplicates(&mut histories);
    let aliases = load_aliases(&cli, home.as_deref())?;
    let report = stats::build(
        &histories,
        &aliases,
        &stats::Options {
            year,
            tz: tz.clone(),
            top: cli.top,
            home,
            private: cli.private,
            command_exists: Some(on_path),
        },
    );

    let interactive = io::stdout().is_terminal() && io::stdin().is_terminal();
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

fn load_histories(cli: &Cli, locations: &Locations) -> Result<Vec<History>> {
    let explicit = !cli.files.is_empty();
    let found = if explicit {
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
                Ok((path.clone(), shell))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        sources::discover(locations, |key| std::env::var_os(key))
    };
    if found.is_empty() {
        bail!("no shell history found. Point bangbang at a history file with --file PATH.");
    }

    let mut histories = Vec::new();
    for (path, shell) in found {
        match sources::load(&path, shell) {
            Ok(history) => histories.push(history),
            Err(err) if explicit => {
                return Err(err).with_context(|| format!("can't read {}", path.display()));
            }
            Err(err) => eprintln!("bangbang: skipping {}: {err}", path.display()),
        }
    }
    Ok(histories)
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
