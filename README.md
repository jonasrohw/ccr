<h1 align="center">ccr — CLI Code Resume</h1>

<p align="center">
  <em>One TUI session picker across every CLI coding assistant you use.</em>
</p>

<p align="center">
  <a href="https://github.com/jonasrohw/ccr/releases/latest"><img src="https://img.shields.io/github/v/release/jonasrohw/ccr" alt="Latest release"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/crates/l/ccr?style=flat-square&labelColor=black" alt="License"></a>
  <a href="./Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.89-informational?style=flat-square&labelColor=black" alt="MSRV"></a>
</p>

<p align="center">
  <strong>Supported:</strong> Claude Code · Codex · Gemini CLI · OpenCode · Antigravity CLI
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/brevity1swos/ccr/main/assets/demo.gif" alt="ccr demo — multi-tool session picker, nickname, filter" width="100%">
</p>

## What it does

Scans every supported tool's session store, ranks each session by last
activity, and resumes the one you pick — in its original working directory,
with its original session ID, via the right CLI.

Each row's subtitle is the **last** user message in that session, so you see
what you were working on most recently — not how the chat opened. Press `n`
on any row to add a yellow nickname; nicknamed rows expand to a third line
that keeps the auto-derived title visible (dim) for context, and the
nickname is searched by `/` too.

```
┌─ ccr — 211 sessions  (2 possibly live) ──────────────────────────────────┐
│ Sessions                              │ Preview                          │
│ ▶ [claude] api-service        12m ago │ nick:    panic hotfix            │
│     panic hotfix                      │ tool:    claude                  │
│     actually let's also add a regr…   │ cwd:     ~/projects/api-service  │
│   [codex]  web-app         1h ● live  │ last:    2026-05-23 14:00  (12m) │
│     use exponential backoff capped…   │ msgs:    47                      │
│   [gemini] cli-tool             3d    │ id:      a1b2c3d4-5e6f-…         │
│     update the migration guide se…    │                                  │
│   [claude] docs-site            1w    │ ── initial prompt ──             │
│     tighten the intro paragraph a…    │ ❯ the API panics on empty input  │
│                                       │                                  │
│                                       │ ── recent turns ──               │
│                                       │ ❯ the panic reproduces only when │
│                                       │   the body is empty              │
│                                       │                                  │
│                                       │ ◆ Let me add a None check in the │
│                                       │   request parser.                │
└──────────────────────────────────────────────────────────────────────────┘
  ↑↓/jk · Enter resume · b bookmark · n nickname · / filter · ? help · q
```

Top row is **nicknamed** — `panic hotfix` shows in yellow, the auto-derived
last-message title stays visible underneath in dim gray. Rows without a
nickname are two lines (tags + auto-title), the same as before.

If a selected session is already running elsewhere (detected via `pgrep`,
matching only processes that carry the id as a resume argument —
`--resume <id>` / `-r <id>` / `resume <id>`), a confirmation modal appears before spawning
a second attachment:

```
        ┌─ Confirm resume ──────────────────────────────────────┐
        │ ⚠  Session may already be running                     │
        │                                                       │
        │ tool:    claude                                       │
        │ session: a1b2c3d4-5e6f-7890-abcd-…                    │
        │ cwd:     ~/projects/web-app                           │
        │                                                       │
        │ matching processes:                                   │
        │ 42318 claude --resume a1b2c3d4-5e6f-…                 │
        │                                                       │
        │ Resuming may interleave writes and corrupt session.   │
        │                                                       │
        │ [y] resume anyway    [n] cancel                       │
        └───────────────────────────────────────────────────────┘
```

## Install

Install this fork on macOS or Linux (arm64 or x86_64) with curl and a POSIX shell.

```sh
curl -fsSL https://github.com/jonasrohw/ccr/releases/latest/download/install.sh | sh
```

The installer checks SHA-256 and the version before moving the binary into
`~/.local/bin`. Add that directory to your PATH or pass `CCR_INSTALL_DIR=/path/to/bin`
to `sh`.

Starting with 0.4.1, the installed picker and session commands check this
fork for a newer release before each interactive launch. When one is available,
`ccr` shows both versions and asks `Update now? [y/N]`.

- **Yes** downloads the version shown, verifies its SHA-256 and version, and
  runs the same command with the new binary.
- **No** or **Enter** continues with the installed version. The next interactive
  launch checks again.

Offline checks and failed downloads leave the current command usable. No
session data is sent to GitHub. Pipes, redirected input or output, help,
version output and Cargo's build directory skip the check.

Use `ccr update` to install directly, including when upgrading from 0.3.1
or 0.4.0. Set `CCR_NO_AUTO_UPDATE=1` to skip the startup check.

To build this fork from a checkout, run `cargo install --locked --path .`.

To publish a release, bump the package version in `Cargo.toml` and `Cargo.lock`,
then push the matching `vX.Y.Z` tag to `jonasrohw/ccr`. GitHub Actions tests all
four builds before publishing the binaries, installer and checksums together.

## Use

```sh
ccr
```

| Key         | Action                                  |
|-------------|-----------------------------------------|
| `↑` / `k`   | up                                      |
| `↓` / `j`   | down                                    |
| `g` / `Home`| jump to top                             |
| `G` / `End` | jump to bottom                          |
| `PgUp/Dn`   | page up/down (10 rows)                  |
| `/`         | focus the search bar — space-separated keywords (all must match) across title, cwd, tool, nickname, or full-history content |
| `Enter`     | resume selected session (live-checked)  |
| `o` / `→`   | open in… — continue this conversation in another tool |
| `y`         | yank last user prompt to the clipboard  |
| `v`         | open session in [agx] (timeline viewer) |
| `b`         | toggle bookmark (★ marker, persisted)   |
| `n`         | set / edit / clear session nickname (yellow label) |
| `?` / `F1`  | help overlay                            |
| `q` / `Esc` | quit                                    |

`ccr` never captures the mouse, so click-drag text selection works with
your terminal's native copy-paste anywhere in the picker. `y` is the
shortcut for the common case: it copies the selected row's last user
prompt (full text, not the truncated title) to the system clipboard via
`pbcopy` / `wl-copy` / `xclip` / `xsel`.

## Open in another tool

Pick a session, press `o` (or `→`), and choose a different tool from the
modal: ccr converts the full conversation into a prompt and launches that
tool's CLI in the session's original working directory —
`claude "<transcript>"`, `codex "<transcript>"`, `gemini "<transcript>"`,
or `opencode --prompt "<transcript>"`. The receiving tool starts a **new**
session that carries the old one's context, which is exactly what you want
when a conversation has run out of road in one tool (or one model) and
should continue in another. Transcripts longer than ~48k characters are
trimmed from the oldest end (with a note saying so), so the prompt always
fits every platform's argv limit. Enter still resumes in the original
tool, unchanged.

[agx]: https://github.com/brevity1swos/agx

The search bar sits above the session list and is always visible: press `/`
to focus it, type space-separated keywords, and the list narrows live — every
keyword must match somewhere, each in any field, so `claude panic` finds
Claude sessions about a panic and `codex api retry` keeps only Codex
sessions mentioning both terms. `Enter` applies and returns to the list,
`Esc` clears the query; pressing `/` again keeps the current query so it
can be refined. The bar shows the match count while a query is active.

Keyword search covers every user and assistant message of each session, with no
length limit. Tool calls and their output are not searched. The text is kept in
an index at `~/.ccr/index.db`, so a launch only reads what the tools wrote since
the last one; the first launch reads every session once. To measure it on your
own sessions, run
`cargo test --release bench_search -- --ignored --nocapture`.

On `Enter`, `ccr` runs a live-check first: `pgrep` prefilters processes that
mention the id, then only those carrying it as a resume argument
(`--resume <id>` / `-r <id>` / `resume <id>`, fused `--resume=<id>` too) count as live — an editor or
`tail -f` with the session file open does not. If a match is found, a
confirmation modal warns before spawning a second attachment (which would
interleave JSONL writes and corrupt the session). Otherwise it execs the
tool's resume command with the session's original `cwd`.

## CLI subcommands

| Command              | Action                                                 |
|----------------------|--------------------------------------------------------|
| `ccr resume <id>`    | resume a session directly by id, skipping the picker (`--force` to override the live-session guard) |
| `ccr list`           | plain-text dump of all sessions (tool id date title)   |
| `ccr path <id>`      | absolute path to session file (pipes well)             |
| `ccr show <id>`      | raw file contents (same as `cat $(ccr path <id>)`)     |
| `ccr export <id>`    | full-turn markdown dump (or `--format json`)           |
| `ccr stats`          | totals, per-tool, per-project, 30-day activity histogram |

`ccr resume <id>` runs the same live-check as the TUI: if the session looks
like it is already open elsewhere (a process carries the id as a resume
argument) it refuses, since a second attachment interleaves JSONL writes and
corrupts the session. Pass `--force` to resume anyway. The id is any id from
`ccr list`. On success the resumed tool's exit code is propagated; a refusal
or any error exits 1.

`ccr` never modifies your session files. If you want to delete one, delete
it where its tool stored it (`~/.claude/projects/...`, `~/.codex/sessions/...`,
`~/.gemini/tmp/...`, or `~/.local/share/opencode/`).

## Environment variables

| Variable              | Purpose                                                    |
|-----------------------|------------------------------------------------------------|
| `CCR_CLAUDE_DIR`      | Full path to Claude's `projects/` dir                      |
| `CLAUDE_CONFIG_DIR`   | Claude Code's native override; `ccr` appends `projects`    |
| `CCR_CODEX_DIR`       | Full path to Codex's `sessions/` dir                       |
| `CCR_GEMINI_DIR`      | Full path to Gemini's `~/.gemini` root                     |
| `CCR_OPENCODE_DIR`    | Full path to OpenCode's data dir (holds `opencode.db`)     |
| `CCR_ANTIGRAVITY_DIR` | Full path to Antigravity CLI's `~/.gemini/antigravity-cli` root |
| `CCR_BOOKMARKS_FILE`  | Override the `~/.ccr/bookmarks.json` location              |
| `CCR_NICKNAMES_FILE`  | Override the `~/.ccr/nicknames.json` location              |
| `CCR_INDEX_FILE`      | Override the `~/.ccr/index.db` location                    |
| `CCR_NO_AUTO_UPDATE`  | Set to skip the startup release check and prompt          |

## How it works

Each backend knows where its tool stores sessions and how to resume one.

| Tool | Storage | Resume invocation |
|------|---------|-------------------|
| Claude Code | `~/.claude/projects/<encoded-cwd>/<uuid>.jsonl`         | `claude --resume <uuid>` (cwd set)   |
| Codex       | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`          | `codex resume <uuid>` (cwd set)      |
| Gemini CLI  | `~/.gemini/tmp/<project>/chats/session-*.json` + `projects.json` | `gemini --resume <N>` — ccr looks up the 1-based index at runtime via `gemini --list-sessions` |
| OpenCode    | `~/.local/share/opencode/opencode.db` (SQLite, v2)      | `opencode --session <id>` (cwd set)  |
| Antigravity CLI | `~/.gemini/antigravity-cli/conversation_summaries.db` + `conversations/<id>.db` | `agy --conversation <id>` (cwd set) |

Antigravity support targets the `agy` CLI SQLite store. Install `agy` on your PATH.
Sessions include user and assistant text for preview, search, export, and cross-tool
handoff; tool steps and thinking are excluded. Databases are opened read-only.
`ccr show <id>` prints step rows as JSONL with hex-encoded protobuf payloads.
Legacy encrypted `.pb` files and IDE-only sessions are not supported. The protobuf
layout is based on the installed CLI format and may change in future versions.

OpenCode v2 keeps every session in one SQLite database that its background
service writes continuously (WAL mode). `ccr` never opens the live database:
each read works on a throwaway snapshot copy (WAL sidecar first, then the db)
that is deleted right after, so the store stays strictly read-only at rest
and no lock is ever taken against a running OpenCode. `ccr path <id>` for an
OpenCode session prints the db path; `ccr show <id>` dumps its raw message
rows as JSONL instead of catting binary.

For each session `ccr` extracts:

- `cwd` — working directory the session was started in
- title — **last** user message in the session, truncated to 80 chars (so the
  list shows what you were working on most recently, not how the chat opened)
- `last_activity` — most recent turn timestamp (drives the sort and the `● live` flag)
- `message_count` — user + assistant turns only
- first prompt and the last 12 turns, rendered in the right pane (as many as fit,
  newest always visible)

`ccr` never modifies your session files. It stores local session data in
`~/.ccr/bookmarks.json` (when you press `b`), `~/.ccr/nicknames.json`
(when you press `n`), and `~/.ccr/index.db`. The index holds a copy of your
conversation text, readable only by you. Sessions you delete leave it on the next
launch, and the file itself can be deleted at any time.

## Adding a backend

A backend is any type that implements:

```rust
pub trait Backend: Send + Sync {
    fn name(&self) -> &'static str;
    fn scan(&self, index: &Index) -> Result<Vec<Session>>;
    fn resume(&self, s: &Session) -> std::process::Command;
    fn open_with_prompt(&self, cwd: &Path, prompt: &str) -> std::process::Command;
    fn all_turns(&self, s: &Session) -> Result<Vec<Turn>>;  // for ccr export

    // Optional overrides with useful defaults:
    fn running(&self, s: &Session) -> Vec<String>;   // default: id-as-resume-arg pgrep match
    fn show(&self, s: &Session) -> Result<String>;   // default: cat the origin file
}
```

Register it in `backends::all()` and sessions surface in the shared TUI with a
`[tool]` tag in the left column.

## Links

- [Fork releases](https://github.com/jonasrohw/ccr/releases)
- [Upstream ccr](https://github.com/brevity1swos/ccr)
- [Changelog](./CHANGELOG.md)

## License

MIT
