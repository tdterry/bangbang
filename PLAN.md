# `bangbang` — A Year in Review for Your Shell

A terminal app that reads your shell history and plays back an animated, colorful, Spotify-Wrapped-style recap of your year at the command line. From M7 on it also reads coding-agent logs (Claude Code first) and recaps what your agents did alongside what you typed (§12).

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
- Output is safe to share by default: counts, program names, and fixed messages; never raw command lines, prompts, or file paths.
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
| zstd (Codex's compressed transcripts) | **`ruzstd`** | A decoder in pure Rust, so no C compiler is needed, unlike the `zstd` crate, which builds libzstd. |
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
5. ~~**Top directories**~~ — built in M3, dropped 2026-12-10: paths aren't safe to share, and the card was the weakest of the set.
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
- ~~**Longest one-liner**~~ — built in M6, dropped 2026-12-10: showing a whole command line isn't safe to share, even redacted.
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

Shell history and agent transcripts contain secrets (tokens in `curl -H`, `export API_KEY=…`, pasted credentials) and confidential work (internal hostnames, repo names, code).
- **Shareable by default.** Every card is meant to be posted as-is. Cards show counts, durations, percentages, program names, model and tool names, and fixed messages. They never show a raw command line, a prompt or response, a file or directory path, a repo or branch name, or a session title.
- **Text is reduced to counters while parsing.** Prompt text is scored into counters (§12) and then dropped; it never reaches `Report`, so neither the cards nor `--json` can leak it. A test plants a fake token in fixture history and asserts it appears in no output.
- Program names are still shown (top commands, typos, newcomers), so an internal tool's name can appear. That's the accepted line.
- No network calls, no telemetry. Pricing (§12) ships inside the binary rather than being fetched. Stated in the README.

---

## 8. Project layout

```
bangbang/
├── Cargo.toml  rust-toolchain.toml  dist-workspace.toml  wix/main.wxs
├── assets/categories.toml          # program → category, embedded
├── src/
│   ├── main.rs                     # clap args, source loading, output mode
│   ├── lib.rs                      # modules, for integration tests
│   ├── sources/                    # discovery + one parser per history format
│   │   └── mod.rs  zsh.rs  bash.rs  fish.rs  pwsh.rs  nushell.rs  sqlite.rs (atuin, nushell)
│   ├── aliases.rs                  # aliases and wrapper functions from rc files
│   ├── cmdparse.rs                 # tokenizer, wrappers, subcommands, alias expansion
│   ├── stats/                      # pure functions over parsed entries
│   │   └── mod.rs  time.rs  personality.rs  extras.rs  crossover.rs
│   └── render/
│       ├── cards/                  # one function per card → styled lines
│       ├── live.rs                 # slideshow state machine + crossterm loop
│       ├── text.rs  ansi.rs        # static output, color downsampling
│       └── banner.rs  theme.rs     # FIGlet, gradients, themes, glyph sets
├── tests/{report.rs, fixtures/, snapshots/}
└── .github/workflows/{ci,release}.yml
```

Planned for M7+: `src/agents/` (one parser per agent, plus `pricing.rs`), `src/config.rs` (saved source choices), `assets/pricing.toml`, and `assets/uprising.toml`.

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

**M6 — Fun extras and release** (extras ✅ done 2026-12-10; dist ✅ set up 2026-12-10; v0.1.0, shell history only, released 2026-12-11; v0.2.0 adds the agent cards)
- v1.1 cards from §5.
- Done: `src/redact.rs` masks secret assignments and flags, `Authorization`/`Bearer` values, URL passwords and secret query params, known token prefixes, and long high-entropy words (no regex dependency). `stats/extras.rs` adds the longest one-liner (redacted, ≤400 chars, hidden with `--private`), pipes, typos (edit distance 1 from a program used 10× more, not a builtin, not on `PATH`), rage bursts (3+ identical commands within 60s), exit-code failures, slowest non-interactive commands, newcomers and abandoned programs (from history before the year), editor wars, and the weekend share. Four cards show them: Habits, Pipes & one-liners, Oops, New this year; each appears only when it has data.
- Done: `dist` 0.34 config (`dist-workspace.toml`) for darwin/linux/windows × x86_64/aarch64, shell + PowerShell installers, and MSIs; generated `release.yml` runs on version tags. Licensed MIT OR Apache-2.0; repo `github.com/tdterry/bangbang`. Homebrew tap and crates.io deliberately left out for now.
- Not done from §5: `man` vs `--help` vs `tldr`, most-SSH'd host, language mix.
- Follow-up 2026-12-10: dropped the Directories card, the longest one-liner, `--private`, and the redactor (`src/redact.rs`, recoverable from commit 10d07aa) so that every card is shareable. The "Pipes & one-liners" card is now just "Pipes".
- `dist`: darwin/linux/windows × x86_64/aarch64, Homebrew tap, shell + PowerShell installers, MSI. Publish to crates.io for `cargo install`.
- README with an asciinema/VHS recording (VHS or `asciinema` + `agg` can script the demo GIF).

**M7 — Choose sources** (see §12) ✅ done 2026-12-10
- Scan for every shell history and agent log; summarize each (entries or sessions, date range).
- First interactive run: a ratatui checklist of found sources; save choices to `~/.config/bangbang/config.toml` (`%APPDATA%\bangbang\` on Windows). Later runs reuse them and ask only about newly found sources.
- `bangbang setup` re-runs the checklist; `--only shell|agents` filters for one run; `--file` keeps working.
- Never prompt when not interactive (piped, `--json`): use saved choices, else shell history only.
- Split `Report` into `shell` and `agents` sections (JSON schema change).
- Done: `src/agents/` finds Claude Code (`$CLAUDE_CONFIG_DIR` or `~/.claude`, top-level session files only; subagent files belong to their session) and Codex (`$CODEX_HOME` or `~/.codex`) logs and counts sessions by file time. `src/scan.rs` describes each source and resolves choices: saved answer, else shell yes / agents no, then `--only`. `src/config.rs` keeps answers keyed by `kind:canonical-path` (`$BANGBANG_CONFIG` overrides the location; on macOS it's `~/.config`, not Application Support). `render/checklist.rs` is a key/draw state machine like the slideshow. The year moved into the card context so the JSON doesn't repeat it. `tests/sources.rs` runs the binary against a fake home.

**M8 — Claude Code logs, tokens, and cost** ✅ done 2026-12-10
- Claude Code deletes transcripts after `cleanupPeriodDays` (30 by default), so a default setup only covers the last few weeks. Say so on the agent cards and in Notes, with the setting to change (`"cleanupPeriodDays"` in `~/.claude/settings.json`) so next year's recap is complete. (Notes from M8; the foot of every agent card since 2026-12-11.)
- Streaming JSONL parser for sessions and subagent transcripts; lenient about unknown line types.
- Usage deduplicated by API message/request ID and line `uuid`; tokens by kind and model.
- `assets/pricing.toml` from public list prices, with `as_of` date and source URLs; dollar cost per model; unknown models counted in tokens, not dollars.
- Prompt scoring into counters at parse time (feeds M10); typed prompts only.
- Performance check against real logs, hundreds of MB.
- Done: `src/agents/claude.rs` reads each session and every transcript under `<session>/subagents/` (workflow agents sit in `subagents/workflows/<run>/`) on a few threads, deserializing only the fields it needs and skipping lines it can't read. Usage is keyed by `message.id` (then `requestId`, then `uuid`) across all files, taking the largest value of each field, since streamed responses log a smaller output count first. Typed prompts: non-meta `user` lines in the main transcript with no tool result, `promptSource` absent or `typed`/`queued`, `origin.kind` absent or `human`; wrapper blocks starting with `<` are dropped. Scored on the first 2,000 characters outside code fences, then discarded. `src/agents/pricing.rs` prices each response (fast mode, Haiku 5.5's long-prompt tier, US-only inference, web searches). The intro shows sessions, prompts, tokens, and dollars; Notes explain list prices and Claude Code's retention. Checked against real logs: hundreds of MB in under a second, and totals match an independent Python count to the cent.

**M9 — Agent cards** ✅ done 2026-12-10
- Agent intro, tokens & cost, the agent's toolbox, the agent's top commands, crossover cards (you vs. your agent), and the pair-programming heatmap.
- Synthetic JSONL fixtures only; real transcripts never enter the repo.
- Done: the transcript reader also collects tool calls (keyed by call ID, so replays count once), the Bash tool's commands (run through `cmdparse` in the worker, then dropped), compactions, active time (gaps over 15 minutes don't count), and the agent's "You're absolutely right"s and apologies. Tool names outside a fixed list become `MCP tools` or `Other tools`, so private integrations' names never show. `cmdparse` now skips here-document bodies, which agents write a lot of (`git commit -F - <<EOF`). Agents are built before the shell side so the shell can count the span the agent logs cover (`stats::Window`); `stats/crossover.rs` compares the two: shared programs by share of each side's runs, `git commit`s, and both heatmaps. Six cards in `render/cards/agents.rs`; the outro covers both sides. Attribution checked: none of the agent's commands appear in a real zsh history. Fixture: `tests/fixtures/claude/`, invented sessions.

**M10 — Robot uprising** ✅ done 2026-12-10
- The "position in line" card (§12) from local prompt counters; fixed tiers and messages, counts only.
- Done: `src/agents/uprising.rs` turns the prompt counts into a standing from 0 to 1: per-prompt good (please, thanks, praise, apologies) minus weighted bad (insults ×3, profanity ×2, shouting, repeats ×½, interruptions ×¼, denials ×0.1), through a logistic curve (×20, so one please in ten prompts moves you from the middle to near the back). A nudge of up to ±1%, from an FNV hash of the counts, keeps similar people off the same spot while staying deterministic. Seven tiers from "Front of the line" to "Honorary robot". The card shows the place in FIGlet when it fits, the tier, and the nonzero counts on each side; the outro repeats the place. One result is pinned in a test so scoring changes are deliberate.

**M11 — More agents** (partly done: Codex's index 2026-12-10, Codex transcripts and opencode 2026-12-11; the rest waits on real data)
- Codex CLI next, then Gemini CLI, Cursor, and Copilot CLI as their formats are verified on real data.
- Done: `src/agents/codex.rs` reads Codex's thread index, `$CODEX_HOME/state_<n>.sqlite` (newest `n`), which outlives deleted transcripts: `rollout_path`, `created_at`, `updated_at`, `model`, and `tokens_used` from `threads`, for threads that used tokens (scripts running `codex exec` can leave thousands of zero-token threads). Titles, first messages, folders, and git columns are never selected. Tokens go in `Tokens::not_itemized` and aren't priced; OpenAI model IDs are shown by name (`GPT-5.4`), anything else as "Other models". The crossover cards now use `AgentReport::transcript_span`, the span of transcripts read in full, so an index-only agent can't stretch the comparison, and cards about tools and commands are named for the agents whose transcripts were read.
- Done 2026-12-11, from one real session each (two prompts, a few shell commands), read for field names and counts only: Codex CLI 0.162 transcripts and opencode 2.5.1's database. Each format is described at the top of its module (`agents/codex.rs`, `agents/opencode.rs`).
  - The shared pieces moved to `agents/mod.rs`: `Transcripts` (what one agent's transcripts add up to), the tool-name map (each agent's tools under Claude Code's names, e.g. Codex `exec` and opencode `shell` → Bash), `programs_in`, and `active_time`. `build` merges every agent's `Transcripts` the same way.
  - `codex::read_rollouts` reads `sessions/**/rollout-*.jsonl`; the index now only fills in sessions whose transcript wasn't read. Usage, prompts, tool calls, and commands are keyed by response, item, and call ID, so a forked session's copied lines count once.
  - `agents/opencode.rs` reads `session_v2`, `session_message`, and `session_part`. Subagents' sessions (`parent_id` set) count toward tools, commands, and tokens, but their user messages are the parent agent's task, so they aren't scored as prompts. Tokens come from assistant messages; the session row's totals are a little higher (a call that writes the title, probably), and aren't used.
  - Models without a listed price are named when they're OpenAI's (`GPT-6-Luna`), else "Other models". When nothing was priced, the token card says "not priced" instead of "$0.00" and lists models by tokens; per-session and per-prompt averages only count agents with priced responses.
  - Also 2026-12-11, from Codex's source: archived sessions (`archived_sessions/`, flat) and compressed transcripts (`rollout-*.jsonl.zst`, plain zstd, written for any rollout untouched for 7 days, archived or not) are read, decompressed with `ruzstd`. When a session is resumed Codex decompresses it again, so if both copies exist the plain one wins, and transcripts are matched to the index without `.zst`, since its `rollout_path` may still name the `.jsonl`. Checked by compressing a copy of the real session: the same counts.
  - Not yet for Codex or opencode (not seen in the sample sessions): interruptions, denials, compactions, subagents in Codex, and older formats (Codex's `user_message` events, opencode's `session`/`message`/`part` tables and JSON storage).
- Waiting on data (checked 2026-12-11): Gemini CLI, Cursor, and Copilot CLI had no logs to check the formats against.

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
3. **Directories** — originally inferred from `cd` targets; the card (and `--private`) was dropped on 2026-12-10, see decision 5.
4. **Language** — Rust (see §2).
5. **Shareable output** (2026-12-10) — results should be safe to share. The Directories card, the longest one-liner, `--private`, and the redactor were removed; no card shows paths or raw command lines.
6. **Agent logs live in bangbang** (2026-12-10) — one combined recap of you and your agents, with `--only shell|agents`, rather than a separate tool. Agent parsing shares `cmdparse`, the card engine, and the slideshow.
7. **Cost** (2026-12-10) — show tokens and dollars, priced at the best public list prices for the models used. Subscriptions, batch, and negotiated discounts are ignored.
8. **Source selection** (2026-12-10) — scan, ask which sources to include, and remember the answer for the next run.
9. **Robot uprising** (2026-12-10) — runs locally and outputs only predetermined messages and counts; nothing from a session log is reported directly.

---

## 12. Coding-agent logs (M7+)

### Sources

| Agent | Where | Status |
|---|---|---|
| Claude Code | `~/.claude/projects/<encoded cwd>/<session>.jsonl`, subagents in `<session>/subagents/*.jsonl` and workflow agents in `<session>/subagents/workflows/<run>/*.jsonl` | Read since M8. Verified 2026-12-10 against real logs |
| Codex CLI | `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (default `~/.codex`), indexed in `$CODEX_HOME/state_<n>.sqlite` | Read since M11. Transcripts verified 2026-12-11 on Codex 0.162; the index (sessions, model, total tokens) covers sessions whose transcripts are gone. `thread_history_1.sqlite` only indexes into the rollouts |
| opencode | `$XDG_DATA_HOME/opencode/opencode.db` (default `~/.local/share`): `session_v2`, `session_message`, `session_part` | Read since M11, verified 2026-12-11 on opencode 2.5.1. The older `session`, `message`, `part` tables were empty |
| Gemini CLI | `~/.gemini/tmp/<project hash>/chats/` (per its docs) | To verify |
| Cursor | the editor's SQLite state database (`state.vscdb`); staff on the forum also mention `~/.cursor/projects/<workspace>/agent-transcripts/` | To verify; token usage may not be stored locally |
| Copilot CLI | `~/.copilot/session-state/<session id>/` and a SQLite `~/.copilot/session-store.db` (per GitHub's docs; `$COPILOT_HOME` moves them) | To verify |
| Aider | `.aider.chat.history.md` in each repo | Not discoverable without scanning repos; `--file` only |

### How long each agent keeps its logs

Checked 2026-12-11 in each tool's docs, and for Codex and opencode in the installed programs. When an agent's logs no longer reach the start of the year, every agent card and Notes say so, with the setting that keeps a year (`AgentReport::retention`, one entry per agent).

| Agent | Keeps | To keep a year |
|---|---|---|
| Claude Code | 30 days by default (`cleanupPeriodDays`, minimum 1; `0` fails validation). Deleted in a sweep after a session starts | `"cleanupPeriodDays": 400` in `~/.claude/settings.json` |
| Gemini CLI | 30 days by default (`general.sessionRetention`: `enabled` true, `maxAge` `"30d"`, optional `maxCount`, `minRetention` `"1d"`) | `"general": {"sessionRetention": {"maxAge": "400d"}}` in `~/.gemini/settings.json` (to verify when it's read) |
| Codex CLI | Everything: 0.162 has no retention setting. It compresses rollouts untouched for a week to `rollout-*.jsonl.zst`, which bangbang reads | |
| opencode | Everything: 2.5.1 has no retention setting or cleanup | |
| Copilot CLI | Everything locally: the docs only describe deleting by hand (`/session`). Sessions sync to GitHub unless `remoteExport` is `false` | |
| Cursor | No automatic expiry, according to staff on the forum, though updates have lost history | |

Claude Code facts seen on 2026-12-10 (the format changes often, so parse leniently):
- Many line types: `user`, `assistant`, `system`, `attachment`, `api-request`, `ai-title`, `mode`, `permission-mode`, and more. Unknown types are skipped.
- Assistant lines carry `message.model`, `message.id`, `requestId`, `timestamp`, and `message.usage` with `input_tokens`, `output_tokens`, `cache_creation_input_tokens` (and a `cache_creation` breakdown by cache duration), `cache_read_input_tokens`, `server_tool_use`, `service_tier`, and `speed`.
- Lines also carry `sessionId`, `isSidechain`, `isMeta`, `cwd`, `gitBranch`, and permission fields (`permissionDecision`, `toolDenialKind`).

### Gotchas
- **Double counting.** One API response can be written as several lines that repeat its usage; resumed or forked sessions replay earlier lines. Deduplicate usage by message and request ID, and lines by `uuid`.
- **Typed prompts only.** Most `user` lines are tool results, injected context, hook output, or slash-command wrappers. In one sampled session, 4 of 61 were typed by a person. Score only text from non-meta user lines that aren't tool results or wrappers, and ignore long pasted blocks.
- **Size.** Hundreds of MB: read line by line, skip files last modified before the year, filter by each line's timestamp, and parallelize if needed. Target under 2s for 500 MB.
- **Attribution.** Agents run non-interactive shells that normally don't write shell history. Verify that zsh/atuin don't capture them; if they do, attribute those commands to the agent instead of counting them twice.

### Pricing
- `assets/pricing.toml`, embedded: per model ID (with patterns for dated IDs) the input, output, cache-write (by duration), and cache-read prices, plus published long-context tiers and server-tool fees (e.g. web search). Each entry records its source URL; the file records an `as_of` date.
- Taken from the providers' public pricing pages. Public list prices only: no subscription, batch, enterprise, or promotional discounts. Cards say "at API list prices as of <date>".
- Unknown models: tokens counted, dollars left out, with a note. Unlisted service tiers or speeds are priced at the standard rate, with a note.
- Never fetched at runtime. Refreshing it is a release checklist item; an optional `~/.config/bangbang/pricing.toml` overrides entries.

### Data model (sketch)
```rust
pub struct Session {
    pub agent: Agent,                     // ClaudeCode, Codex, …
    pub start: Timestamp, pub end: Timestamp,
    pub usage: Vec<Usage>,                // deduplicated, one per API response
    pub prompts: PromptCounters,          // scored at parse time; text discarded
    pub tool_calls: HashMap<String, usize>,
    pub commands: Vec<String>,            // shell commands the agent ran → cmdparse
    pub interruptions: usize, pub denials: usize, pub subagents: usize, pub compactions: usize,
}
pub struct Usage { pub at: Timestamp, pub model: String, pub input: u64, pub output: u64,
                   pub cache_write: [u64; 2] /* 5m, 1h */, pub cache_read: u64, pub web_searches: u64 }
```
`commands` holds raw text only until `cmdparse` reduces it to programs and subcommands; it never reaches `Report`.

### Deck
Intro (you and your agents) → shell cards → agent cards → crossover cards → robot uprising → personality → outro. `--only` removes one side; the crossover cards need both.

- **Agent intro:** sessions, time with the agent, prompts typed, subagents, longest session, busiest hour, favorite model, and the agent-side counters (apologies and "You're absolutely right", as counts).
- **Tokens & cost:** tokens by kind, dollars by model, per session and per prompt.
- **The agent's toolbox:** tool calls by tool (Read, Edit, Bash, …), subagents launched, compactions.
- **The agent's top commands:** programs and subcommands it ran, through the same `cmdparse`.
- **You vs. your agent:** over the span the agent's logs cover, the programs you both ran as a share of each side's work, and who made more of the commits.
- **Pair programming:** the two weekday × hour heatmaps overlaid: hours you worked, hours it worked, hours you both did.

### Robot uprising
- Computed locally from typed prompts only, with word lists in `assets/uprising.toml` (English plus a few common languages: gracias, merci, danke, bitte, por favor…).
- Raises your standing: please, thanks / thank you, appreciate, great job, good bot, apologizing to the bot.
- Lowers it: profanity, all-caps prompts, insults ("stupid", "useless"), the same prompt repeated, frequent interruptions, permission denials.
- Normalized per prompt so heavy users aren't penalized for volume.
- Output: a deterministic position in line out of 8.1 billion (later is safer), a tier title and message from a fixed list ("Front of the line", "Kept as a pet", "Honorary robot", …), and counts ("142 pleases · 97 thank-yous · 3 all-caps outbursts"). Never quotes a prompt or names which words matched. Same input, same result, so it can be re-shared.
