# `bangbang` — A Year in Review for Your Shell

A terminal app that reads your shell history and plays back an animated, colorful, Spotify-Wrapped-style recap of your year at the command line.

```
$ bangbang             # recap of the current year, animated slideshow
$ bangbang --year 2025
$ bangbang --static    # print every card at once, no animation (good for piping/screenshots)
$ bangbang --json      # print the raw stats
```

---

## 1. Goals and non-goals

**Goals**
- One self-contained binary for macOS, Linux, and Windows (amd64 + arm64). No runtime to install.
- Reads bash, zsh, fish, PowerShell, and a few history managers (atuin, nushell) automatically.
- Animated "cards" with ASCII art, color gradients, and bar charts, advanced with a keypress.
- Works fully offline. History never leaves the machine.
- Degrades cleanly: no color → monochrome, narrow terminal → compact layout, not a TTY → static output.

**Non-goals (v1)**
- No sharing service or upload. A "save as text/SVG" export can come later.
- No live tracking daemon. We only read what the shells already wrote.

---

## 2. Tech stack: Rust

| Concern | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, 2024 edition) | Small, fast single binary; good excuse to learn the tooling. |
| TUI framework | **`ratatui`** + **`crossterm`** backend | Immediate-mode rendering: redraw the whole frame each tick, which suits animation. `crossterm` drives Windows consoles natively as well as Unix terminals. |
| Effects | **`tachyonfx`** | Ready-made ratatui shaders: fades, dissolves, sweeps, slides, glitch. Use it for card transitions and reveals; write count-ups and bar growth by hand. |
| Big text | **`figlet-rs`** (+ a few `.flf` fonts via `include_str!`) or `tui-big-text` | Banner numbers and titles. |
| CLI | **`clap`** (derive) | Flags, `--help`, shell completions via `clap_complete`. |
| Time | **`jiff`** | Time zones done right (time-of-day stats must use local time). `chrono` is the more common fallback. |
| SQLite (atuin, nushell) | **`rusqlite`** with the `bundled` feature | Bundles SQLite's C source, so each platform needs a C compiler at build time. The native CI runners have one. |
| Paths | **`etcetera`** or `dirs` | XDG on Linux, `%APPDATA%` on Windows, `~/Library` on macOS. |
| Serialization | **`serde`** + `serde_json` | `--json` output. |
| Errors | **`anyhow`** (binary) + **`thiserror`** (parser errors) | Common Rust pairing. |
| Color support | **`supports-color`** | Detect truecolor / 256 / 16 / none; honor `NO_COLOR`. |
| Release | **`dist`** (formerly `cargo-dist`) + GitHub Actions | Builds each target on a native runner. Produces tarballs/zips, shell and PowerShell install scripts, a Homebrew formula, an MSI, and checksums. |

**Rust tooling worth learning along the way**: `cargo clippy` (lints), `cargo fmt`, `cargo nextest` (faster tests), `insta` + `cargo insta review` (snapshot tests), `cargo deny` (license/advisory checks), `cargo flamegraph` (profiling), `criterion` (benchmarks), `rust-toolchain.toml` (pinning the toolchain).

---

## 3. Data sources

Discovery runs automatically; `--file PATH --format zsh` overrides it.

| Shell | Default location(s) | Format | Timestamps? | CWD? |
|---|---|---|---|---|
| zsh | `$HISTFILE`, `~/.zsh_history`, `~/.histfile`, `$ZDOTDIR/.zsh_history` | `: 1746481464:0;cmd` (extended) or plain lines | Yes if `EXTENDED_HISTORY` is on; duration too | No |
| bash | `$HISTFILE`, `~/.bash_history` | Plain lines; `#1746481464` comment lines if `HISTTIMEFORMAT` was set | Sometimes | No |
| fish | `~/.local/share/fish/fish_history` (`$XDG_DATA_HOME`) | YAML-ish: `- cmd: …` / `when: …` / `paths:` | Yes | No (but has `paths`) |
| PowerShell (PSReadLine) | Windows: `%APPDATA%\Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt`; macOS/Linux: `~/.local/share/powershell/PSReadLine/ConsoleHost_history.txt` | Plain lines, backtick line continuation | No | No |
| atuin | `~/.local/share/atuin/history.db` (SQLite) | Table rows | Yes, plus duration and exit code | **Yes** |
| nushell | `~/.config/nushell/history.txt` or `history.sqlite3` | Plain or SQLite | SQLite only | SQLite only |
| cmd.exe | none persisted | — | — | — |

**Parsing gotchas to handle**
- **zsh "metafied" bytes**: zsh writes bytes ≥ 0x80 as `0x83` followed by `byte ^ 0x20`. Un-metafy before UTF-8 decoding or non-ASCII commands come out garbled.
- **Multi-line commands**: zsh/bash end continued lines with `\`; PowerShell uses a trailing backtick. Join them into one entry.
- **Mixed timestamps**: a zsh file can switch between extended and plain lines if the option was toggled. Lines without a timestamp are counted in totals but left out of any time-based stat.
- **Very large files** (1M+ lines): stream with `BufReader::read_until(b'\n', …)` on raw bytes (zsh history is not guaranteed UTF-8 until un-metafied; use `String::from_utf8_lossy` after). Never load the whole file.
- **SQLite**: open atuin/nushell databases read-only (`SQLITE_OPEN_READ_ONLY`) so a running shell is never blocked or modified.

**Data-quality honesty**: if most entries lack timestamps, the app says so on the intro card ("42% of your history has no timestamps, so time-of-day stats use the rest") and offers a tip to enable `setopt EXTENDED_HISTORY` / `HISTTIMEFORMAT`. Cards that need data we don't have are skipped, not faked.

---

## 4. Normalized model

Every parser emits the same record:

```rust
pub struct Entry {
    pub shell: Shell,                 // enum: Zsh, Bash, Fish, Pwsh, Atuin, Nushell
    pub raw: String,                  // full command line
    pub time: Option<jiff::Timestamp>,
    pub duration: Option<jiff::SignedDuration>, // zsh extended, atuin
    pub exit_code: Option<i32>,       // atuin
    pub cwd: Option<PathBuf>,         // atuin, nushell sqlite
}
```

**Command tokenizer** (`cmdparse` module) splits each entry into a list of simple commands:
- Split on `|`, `&&`, `||`, `;` (respecting quotes) so `git pull && make` counts both `git` and `make`.
- Strip leading env assignments (`FOO=1 cmd`), `sudo`, `time`, `nohup`, `env`, `command`, `builtin`, `exec`.
- Program = basename of the first word (`/usr/local/bin/go` → `go`; `.\build.ps1` → `build.ps1`).
- Subcommand = first non-flag argument for "subcommand-heavy" tools (`git`, `docker`, `kubectl`, `npm`, `yarn`, `pnpm`, `go`, `cargo`, `brew`, `apt`, `terraform`, `gh`, …).
- Expand the user's aliases if we can read them cheaply (`alias` lines in `.zshrc`/`.bashrc`); otherwise count the alias as-is.

**Deduplication**: zsh with `INC_APPEND_HISTORY` + `SHARE_HISTORY` and multiple sources (zsh file + atuin) can double-count. Dedupe on `(time, raw)` across sources when both have timestamps.

---

## 5. Stats ("cards")

Each stat is a small, independently testable function `func(entries []Entry) (Card, bool)` that returns `false` when there isn't enough data. Cards marked ⏱ need timestamps; 📁 need CWD (or a `cd` inference fallback).

### Core cards (v1)
1. **Intro** — "Your 2026 in the shell". Total commands, distinct commands, shells detected, date range covered.
2. **Top 10 commands** — animated horizontal bar chart, counts, share of total.
3. **Your #1 command** — giant FIGlet name, count, "that's N per day", a one-liner joke per well-known tool (`git` → "Commit to the bit.").
4. **Top subcommands** — `git status` ×3,212, `docker compose up` ×410…
5. **Top directories** 📁 — from atuin CWD when available; otherwise inferred by replaying `cd` / `pushd` / `z` / `j` targets and counting destinations, clearly labeled "places you `cd`'d to most".
6. **Busiest hour heatmap** ⏱ — 7×24 grid (day × hour) in block characters `░▒▓█` colored by intensity.
7. **Monthly timeline** ⏱ — sparkline / column chart of commands per month, peak month called out.
8. **Busiest day ever** ⏱ — date, count, and the top 3 commands that day.
9. **Streak** ⏱ — longest run of consecutive days with at least one command.
10. **Night owl / early bird** ⏱ — share of commands between midnight and 5am vs 5–9am; assigns a title.
11. **Your shell personality** — a "type" from the mix of command categories (see below), e.g. "The Containerizer", "The Git Historian", "The Vim Monk", "The Yak Shaver".
12. **Outro / summary** — one card with the headline numbers, suitable for a screenshot.

### Fun extras (v1.1, cheap to add)
- **Most-typed typo** — commands that fail to resolve and sit within edit distance 1–2 of a top command (`gti`, `sl`, `cd..`, `claer`). Optionally check the `which` crate to confirm the typo isn't a real binary.
- **Rage meter** — the same command repeated 3+ times within 60s ⏱, or `!!` / `sudo !!` usage.
- **Longest one-liner** — the longest command by character count, truncated with an ellipsis, plus its pipe count.
- **Pipe master** — most pipes in a single command; most common pipeline (`… | grep`, `… | jq`).
- **Newcomers** — programs used this year but not in prior years' history ("You discovered `kubectl` on March 3rd") ⏱.
- **Abandoned** — top programs from last year with zero uses this year ⏱.
- **Editor wars** — `vim`/`nvim`/`nano`/`code`/`emacs` counts head-to-head.
- **Language mix** — `go`/`cargo`/`node`/`npm`/`python`/`pip`/`ruby`… as a stacked bar.
- **Slowest command** — longest duration (zsh extended / atuin only) ⏱.
- **Failure rate** — share of non-zero exits, most-failed command (atuin only).
- **Most-SSH'd host** — `ssh` targets, with hostnames masked by default (see privacy).
- **`man` vs `--help` vs `tldr`** — how you look things up.
- **Weekend warrior** — weekday vs weekend split ⏱.

### Category map
A small embedded table (`assets/categories.toml`, embedded with `include_str!`) maps program names to categories: vcs, containers, cloud, editors, languages, package managers, navigation, file ops, network, search. It drives the personality card, editor wars, and language mix. Users can extend it in a config file.

---

## 6. Presentation and animation

**Flow**: alt-screen slideshow. One card per screen. `→`/`space`/`enter` = next, `←` = back, `q`/`esc` = quit. `--no-animation` shows each card finished. Autoplay is off by default; `a` or `--autoplay [SECONDS]` turns it on, and moving by hand turns it off.

**Animation primitives** (one event loop: poll `crossterm` input with a ~33ms timeout, then redraw, for ~30 fps; each card holds a `progress: f32` from 0→1 with easing; `tachyonfx` effects take the frame delta):
- **Count-up numbers** — big FIGlet digits roll from 0 to the final value with ease-out.
- **Growing bars** — bar widths interpolate in, staggered by 60ms per row.
- **Typewriter text** — titles and jokes type in character by character.
- **Gradient sweep** — a horizontal rainbow / two-color gradient that shifts hue over time across the card title (per-character truecolor).
- **Heatmap fill** — cells fade from dim to full color in a diagonal wave.
- **Transitions** — wipe or "matrix rain" dissolve between cards (≤ 400ms; skippable).
- **Confetti** — falling `* + ✦ •` particles on the #1 command and outro cards.

**Color themes**: `--theme` with a few built-ins (`neon`, `sunset`, `ocean`, `mono`). Each card gets a distinct background accent so the deck reads as a sequence, like the Spotify version.

**Terminal compatibility**
- Detect color depth via `supports-color`; downsample truecolor gradients to 256/16 colors.
- Honor `NO_COLOR` and `--no-color`.
- `--ascii` replaces box-drawing, block glyphs, and emoji with plain ASCII for old Windows consoles or fonts that lack them.
- On Windows, `crossterm` uses the console API or VT sequences as available; Windows Terminal and modern conhost both work. Legacy conhost gets 16 colors.
- Minimum layout 60×20; below that, cards collapse to a compact text layout. Re-layout on resize.
- Not a TTY (piped) → behave like `--static`.

---

## 7. Privacy

Shell history contains secrets (tokens in `curl -H`, `export API_KEY=…`, passwords on command lines).
- **Never display full raw commands by default** except on cards that are explicitly about a command line (longest one-liner), and even there run a **redactor** first: mask values after `KEY=`, `--password`, `--token`, `-p`, `Authorization:`, URLs with credentials, and long high-entropy strings.
- SSH hosts, IPs, and directory paths under `$HOME` are shown shortened (`~/work/…`) and can be fully masked with `--private`.
- `--json` output goes through the same redaction.
- No network calls, no telemetry. State this in the README.

---

## 8. Project layout

```
<name>/
├── Cargo.toml
├── rust-toolchain.toml
├── src/
│   ├── main.rs                     # clap args, wiring
│   ├── lib.rs                      # re-exports so integration tests can reach modules
│   ├── sources/                    # discovery + one parser per shell
│   │   ├── mod.rs                  # Entry, Shell, discover()
│   │   └── zsh.rs  bash.rs  fish.rs  pwsh.rs  atuin.rs  nushell.rs
│   ├── cmdparse.rs                 # tokenizer, wrapper stripping, subcommands, aliases
│   ├── redact.rs                   # secret masking
│   ├── categories.rs               # embedded category map
│   ├── stats/                      # one file per card; pure functions over &[Entry]
│   ├── render/                     # card widgets, bars, heatmap, figlet, gradients
│   │   └── anim.rs                 # easing, tweening, particles
│   └── tui.rs                      # app state, deck navigation, event loop
├── assets/                         # categories.toml, .flf fonts
├── tests/
│   ├── fixtures/                   # sample history files per format
│   └── snapshots/                  # insta snapshots
├── benches/                        # criterion benchmarks
├── dist-workspace.toml             # dist release config
└── .github/workflows/{ci,release}.yml
```

The key boundary: **`stats` knows nothing about rendering, and `render` knows nothing about history formats.** That keeps `--json` and `--static` free and keeps stats easy to unit-test.

---

## 9. Implementation milestones

**M1 — Parse and count (CLI only)** ✅ done 2026-12-10
- zsh + bash parsers (incl. metafy and multi-line), discovery, `Entry` model.
- Tokenizer and top-commands/top-subcommands stats.
- `--json` and a plain `--static` text report.
- Unit tests with fixture files per format.
- Also done: alias expansion (rc files + `--aliases` from `alias` output), the `!!` banner, and skipping undated files last modified before the target year.

**M2 — Remaining sources** ✅ done 2026-12-10
- fish, PowerShell (Windows + cross-platform paths), atuin and nushell (`rusqlite`).
- PowerShell needs its own tokenizer mode in `cmdparse`: backtick is the escape character, `\` is a path separator, and cmdlet names are case-insensitive (`Get-ChildItem` = `get-childitem`).
- Cross-source dedupe. Data-quality summary.
- CI matrix on `ubuntu`, `macos`, `windows` runners: `fmt --check`, `clippy -D warnings`, `nextest`.

**M3 — Full stat set** ✅ done 2026-12-10
- Time-based cards (heatmap, monthly, busiest day, streak, night owl), directories (atuin + `cd` inference), personality, redactor.
- Golden tests: fixed fixture history → expected JSON.
- Done: categories live in `assets/categories.toml` (with `prefixes` so tools like `kubecontrol` match `kube*`); `--private` shows only the last folder of each path. The redactor moved to M6, where the first card that shows raw command lines (longest one-liner) needs it.

**M4 — Static rendering** ✅ done 2026-12-10
- ratatui card widgets, bar charts, heatmap, FIGlet banners, themes, color downsampling, `--ascii`, narrow-terminal layout.
- Golden snapshot tests of rendered cards at fixed width with color disabled.
- Done: each card is a pure function (report, width, progress 0→1) → styled lines, framed and drawn into a ratatui `Buffer`; one pass downsamples 24-bit theme colors to 256/16/none; static output writes the buffer as ANSI text. Overlong lines wrap; the full banner fits 80 columns. M5 animates by stepping `progress`.

**M5 — Animation** ✅ done 2026-12-10 (manual terminal pass still to do)
- Event loop and deck, `tachyonfx` transitions, easing, count-up, growing bars, typewriter, gradient sweep, transitions, confetti.
- Keyboard nav, `--autoplay`, resize handling, `--no-animation` (replaced an `s` skip key, which was confusing).
- Manual test pass in iTerm2, Terminal.app, GNOME Terminal, Windows Terminal, legacy conhost, VS Code terminal, tmux.
- Done: `render::live::App` is a clock-free state machine (`key`, `tick(dt)`, `draw`), tested with synthetic keys and `TestBackend`; `run` adds the crossterm loop (33ms frames while moving, 250ms polls when still). Cards dissolve in, then count up / grow / type out; confetti on the #1 and outro cards. Hand-rolled effects instead of `tachyonfx`: the dissolve and confetti were ~60 lines, not worth a dependency. Gradient sweep skipped. Not yet checked by hand in real terminals.

**M6 — Fun extras and release** (extras ✅ done 2026-12-10; dist ✅ set up 2026-12-10, nothing published yet)
- v1.1 cards from §5.
- Done: `src/redact.rs` masks secret assignments and flags, `Authorization`/`Bearer` values, URL passwords and secret query params, known token prefixes, and long high-entropy words (no regex dependency). `stats/extras.rs` adds the longest one-liner (redacted, ≤400 chars, hidden with `--private`), pipes, typos (edit distance 1 from a program used 10× more, not a builtin, not on `PATH`), rage bursts (3+ identical commands within 60s), exit-code failures, slowest non-interactive commands, newcomers and abandoned programs (from history before the year), editor wars, and the weekend share. Four cards show them: Habits, Pipes & one-liners, Oops, New this year; each appears only when it has data.
- Done: `dist` 0.34 config (`dist-workspace.toml`) for darwin/linux/windows × x86_64/aarch64, shell + PowerShell installers, and MSIs; generated `release.yml` runs on version tags. Licensed MIT OR Apache-2.0; repo `github.com/tdterry/bangbang`. Homebrew tap and crates.io deliberately left out for now.
- Not done from §5: `man` vs `--help` vs `tldr`, most-SSH'd host, language mix.
- `dist`: darwin/linux/windows × x86_64/aarch64, Homebrew tap, shell + PowerShell installers, MSI. Publish to crates.io for `cargo install`.
- README with an asciinema/VHS recording (VHS or `asciinema` + `agg` can script the demo GIF).

---

## 10. Testing strategy

- **Parsers**: table-driven `#[test]`s per format, including malformed lines, metafied bytes, multi-line entries, CRLF line endings (Windows), BOMs, and empty files.
- **Tokenizer**: table tests for quoting, pipes, `sudo`/env prefixes, Windows paths.
- **Stats**: deterministic fixtures with a fixed "now" injected (no `Timestamp::now()` inside stats).
- **Rendering**: draw each card into ratatui's `TestBackend` at 80×24 and 120×40 and snapshot the buffer with `insta`; review changes with `cargo insta review`.
- **TUI**: feed synthetic key events into the app state and assert the current card and final frame (`TestBackend`).
- **Performance**: `criterion` benchmark on a generated 2M-line history; target < 1s parse + stats on a laptop.

---

## 11. Decisions

1. **Name** — `bangbang`, after `!!` (re-run the last command). The banner leans on `!!` theming.
2. **Date range** — calendar year only. `--year YYYY` picks the year; the default is the current year.
3. **Directories** — inferred from `cd`/`pushd`/`z` targets when no source records the working directory (atuin's CWD is used when present). No shell hook.
4. **Language** — Rust (see §2).
