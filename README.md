# bangbang `!!`

Your year in the shell, re-run. `bangbang` reads your shell history and recaps your year: top commands and subcommands, a weekday × hour heatmap, your busiest day and longest streak, where you worked, your typos and longest one-liner, the tools you picked up and left behind, and your shell personality.

Everything stays on your machine: no network calls, no telemetry. The one place a whole command line is shown (your longest one-liner) masks tokens, passwords, and other secrets first, and `--private` hides it.

## Install

Prebuilt binaries for macOS, Linux, and Windows (x86_64 and ARM) are on the [releases page](https://github.com/tdterry/bangbang/releases), with installers:

```sh
# macOS and Linux
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/tdterry/bangbang/releases/latest/download/bangbang-installer.sh | sh
```

```powershell
# Windows (or grab the .msi from the releases page)
powershell -ExecutionPolicy Bypass -c "irm https://github.com/tdterry/bangbang/releases/latest/download/bangbang-installer.ps1 | iex"
```

Or from source: `cargo install --git https://github.com/tdterry/bangbang`.

## Use

```sh
cargo run --release                  # recap this year as a slideshow
cargo run --release -- --year 2025   # another year
cargo run --release -- --static      # every card at once (the default when piped)
cargo run --release -- --json        # raw stats
```

In the slideshow: `→` / `space` / `enter` next, `←` back, `Home` / `End` first and last, `q` / `Esc` quit. `a` starts autoplay, which stops when you move by hand.

## Options

| Flag | What it does |
|---|---|
| `--year YYYY` | Year to recap (default: this year) |
| `--file PATH` | Read this history file instead of finding them (repeatable) |
| `--format NAME` | Format of `--file` files when it can't be guessed: `zsh`, `bash`, `fish`, `pwsh`, `atuin`, `nushell` |
| `--aliases PATH` | Read aliases from `alias` output; `alias \| bangbang --aliases -` picks up plugin aliases (oh-my-zsh etc.) |
| `--no-aliases` | Count aliases as typed |
| `--top N` | Entries per top list (default 10) |
| `--private` | Show only the last folder of each directory (`…/app`); folders with the same name are counted together |
| `--theme NAME` | Color theme: `neon` (default), `sunset`, `ocean`, `mono` |
| `--ascii` | Plain ASCII instead of box-drawing and block characters, for old consoles and fonts |
| `--static` | Print every card at once instead of the slideshow |
| `--autoplay [SECONDS]` | Start the slideshow playing on its own, SECONDS after each card settles (default 4) |
| `--no-animation` | Play the slideshow without animations: each card appears finished |
| `--json` | Print stats as JSON |
| `--no-color` | No colors (`NO_COLOR` works too). Otherwise colors fit the terminal: 24-bit, 256, or 16 |

## Supported history

Every source found is read, and a command recorded by two of them (say zsh's file and atuin) counts once.

| Source | Where | Timestamps |
|---|---|---|
| zsh | `$HISTFILE`, `$ZDOTDIR/.zsh_history`, `~/.zsh_history`, `~/.histfile` | with `setopt EXTENDED_HISTORY` |
| bash | `~/.bash_history` | with `HISTTIMEFORMAT` set |
| fish | `$XDG_DATA_HOME/fish/fish_history` (default `~/.local/share/…`) | always |
| PowerShell | `%APPDATA%\Microsoft\Windows\PowerShell\PSReadLine\*_history.txt`, or `~/.local/share/powershell/PSReadLine/` on macOS/Linux | never |
| atuin | `$XDG_DATA_HOME/atuin/history.db` | always, plus directory and exit code |
| nushell | `nushell/history.sqlite3` or `history.txt` in `$XDG_CONFIG_HOME` or the platform config folder | SQLite format only |

A history file without timestamps counts toward a year only if it was modified during or after that year.

Aliases are expanded before counting, so `k get pods` counts as `kubectl get`. They're read from `~/.zshrc`, `~/.bashrc`, `~/.bash_profile`, `~/.bash_aliases`, `~/.aliases` and `~/.zsh_aliases`. Functions there that just wrap one command and pass their arguments along (`kc() { kubectl --context=prod "$@"; }`) are expanded the same way. Aliases defined by plugins or sourced files are only found with `--aliases`.

See [PLAN.md](PLAN.md) for what's next.

## Development

```sh
cargo test              # unit + snapshot tests (CI uses cargo nextest run)
cargo insta review      # review changed snapshots (cargo install cargo-insta)
cargo clippy --all-targets -- -D warnings
cargo fmt
```

### Releasing

Releases are built by [dist](https://opensource.axo.dev/cargo-dist/) (`brew install cargo-dist`). Its config is in `dist-workspace.toml`, and `.github/workflows/release.yml` is generated from it, so edit the config and run `dist generate` rather than editing the workflow.

1. Bump `version` in `Cargo.toml` and commit.
2. Tag and push: `git tag v0.1.0 && git push origin v0.1.0`.
3. The release workflow builds every target, then creates a GitHub Release with the archives, installers, MSIs, and checksums.

`dist plan` shows what a release would contain; `dist build --artifacts=local` builds this machine's archive into `target/distrib/`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
