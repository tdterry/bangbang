# bangbang `!!`

Your year in the shell, re-run. `bangbang` reads your shell history and recaps your year: top commands and subcommands, a weekday × hour heatmap, your busiest day and longest streak, your pipes and typos, the tools you picked up and left behind, and your shell personality.

New in 0.2.0: if you use a coding agent (Claude Code, Codex, or opencode), bangbang recaps that too: your sessions together, the tokens and what they'd cost at API prices, the agent's favorite tools and commands, how the two of you split the work, and your place in line for the robot uprising. See [Coding agents](#coding-agents).

![bangbang playing its recap as a slideshow: the shell cards (top commands, a weekday × hour heatmap, habits), then the coding-agent cards (tokens and cost, the agent's toolbox, you vs. Claude Code, the robot uprising), and the closing summary](docs/demo.gif)

Everything stays on your machine: no network calls, no telemetry. The recap is meant to be shared: it shows counts and program names, never whole command lines, file paths, or prompts.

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

### Choosing what to recap

The first time you run it in a terminal, bangbang shows what it found (shell histories, and coding-agent logs such as Claude Code's) and asks what to include. Your answers are saved in `~/.config/bangbang/config.toml` (`%APPDATA%\bangbang\config.toml` on Windows), and later runs only ask about sources they haven't seen before.

```sh
bangbang setup           # choose again
bangbang --only shell    # just your shell history this time
bangbang --only agents   # just your coding agents
```

When output isn't a terminal (piped, `--json`), bangbang never asks: it uses your saved answers, and until you've answered, it reads shell history only. Agent logs are never read without a yes. Set `BANGBANG_CONFIG` to keep the answers somewhere else.

### Coding agents

bangbang reads the logs of Claude Code (`~/.claude/projects`, including subagents' transcripts), Codex (`~/.codex/sessions`), and opencode (`~/.local/share/opencode/opencode.db`) for:

- **Tokens and cost:** tokens by kind and model, and what they would cost at Anthropic's public API list prices. Subscriptions and discounts aren't taken into account. Only Claude models have prices listed, so tokens from other models (OpenAI's through Codex, or whatever opencode is set to use) are counted but not priced. The prices are in [`assets/pricing.toml`](assets/pricing.toml), dated, and never fetched; to use your own, put entries in the same format in `~/.config/bangbang/pricing.toml`.
- **Time together:** sessions, hours (pauses over 15 minutes don't count), your longest session and busiest hour, the model you used most.
- **The agent's toolbox:** tool calls by tool, under Claude Code's names for each kind (Codex's `exec` and opencode's `shell` count as Bash). Tools from integrations (MCP servers) are grouped as "MCP tools", and unfamiliar ones as "Other tools", so their names don't show.
- **The agent's top commands:** the programs and subcommands in the shell commands it ran, parsed like yours.
- **You vs. your agent:** over the weeks its logs cover, the programs you both ran, who made more of the commits, and when each of you was working.
- **Your prompts:** how many you typed, and how often the agent told you "You're absolutely right" or apologized.
- **The robot uprising:** your place in line, out of 8.1 billion, when the machines take over. Pleases, thank-yous, compliments, and apologies move you back (later is safer); insults, curses, all-caps prompts, repeated prompts, interruptions, and turned-down tool calls move you forward. It's per prompt, so heavy use isn't held against you, and the same counts always give the same place. The title and message come from a fixed list; the word lists are in [`assets/uprising.toml`](assets/uprising.toml).

Only numbers and program names come out of a transcript: never a prompt, a reply, a file, a command line, or which words matched.

Codex's archived sessions are read too, and so are the transcripts it compresses after a week (`.jsonl.zst`). When Codex's transcripts are gone, bangbang falls back to its session index (`~/.codex/state_*.sqlite`): sessions, models, and one token total per session, which is counted but not broken down by kind. Sessions there that used no tokens aren't counted; scripts running `codex exec` can leave thousands of them. In opencode, prompts in a subagent's session come from the agent that started it, so they don't count as yours. Interruptions, turned-down tool calls, and compactions are only counted for Claude Code so far.

Claude Code deletes transcripts after 30 days unless told otherwise, so a year-end recap only sees the last month; when that cuts off part of the year, the agent cards say so. To keep a whole year, add `"cleanupPeriodDays": 400` to `~/.claude/settings.json` (`0` isn't allowed). Codex and opencode keep their sessions until you delete them.

## Options

| Flag | What it does |
|---|---|
| `--year YYYY` | Year to recap (default: this year) |
| `--only shell\|agents` | Recap only your shell history, or only your coding agents |
| `--file PATH` | Read this history file instead of finding them (repeatable); skips your saved choices |
| `--format NAME` | Format of `--file` files when it can't be guessed: `zsh`, `bash`, `fish`, `pwsh`, `atuin`, `nushell` |
| `--aliases PATH` | Read aliases from `alias` output; `alias \| bangbang --aliases -` picks up plugin aliases (oh-my-zsh etc.) |
| `--no-aliases` | Count aliases as typed |
| `--top N` | Entries per top list (default 10) |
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
| atuin | `$XDG_DATA_HOME/atuin/history.db` | always, plus exit code and duration |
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

1. Check [`assets/pricing.toml`](assets/pricing.toml) against its source page; update the prices and `as_of` if they've changed.
2. Bump `version` in `Cargo.toml` and commit.
3. Tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`, with the new version.
4. The release workflow builds every target, then creates a GitHub Release with the archives, installers, MSIs, and checksums.

`dist plan` shows what a release would contain; `dist build --artifacts=local` builds this machine's archive into `target/distrib/`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
