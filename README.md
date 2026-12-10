# bangbang `!!`

Your year in the shell, re-run. `bangbang` reads your shell history and recaps your year: top commands, top subcommands, and more. Everything stays on your machine.

```sh
cargo run --release                  # recap this year
cargo run --release -- --year 2025   # another year
cargo run --release -- --json        # raw stats
```

## Options

| Flag | What it does |
|---|---|
| `--year YYYY` | Year to recap (default: this year) |
| `--file PATH` | Read this history file instead of finding them (repeatable) |
| `--format zsh\|bash` | Format of `--file` files, when it can't be guessed |
| `--aliases PATH` | Read aliases from `alias` output; `alias \| bangbang --aliases -` picks up plugin aliases (oh-my-zsh etc.) |
| `--no-aliases` | Count aliases as typed |
| `--top N` | Entries per top list (default 10) |
| `--json` | Print stats as JSON |
| `--no-color` | No colors (`NO_COLOR` works too) |

## Supported history

- **zsh**: `$HISTFILE`, `$ZDOTDIR/.zsh_history`, `~/.zsh_history`, `~/.histfile`. Timestamps need `setopt EXTENDED_HISTORY`.
- **bash**: `~/.bash_history`. Timestamps need `HISTTIMEFORMAT` set.

fish, PowerShell, atuin, and nushell are coming next. See [PLAN.md](PLAN.md).

## Development

```sh
cargo test              # unit + snapshot tests
cargo insta review      # review changed snapshots (cargo install cargo-insta)
cargo clippy --all-targets -- -D warnings
cargo fmt
```
