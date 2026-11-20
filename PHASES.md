# Rally — Phase Log

Rally: one fast app for all your coding agents (Rust + ratatui TUI).

This file tracks the project's progress phase by phase, so any future
session can pick up exactly where we left off.

## How to continue

1. `cd rally` (repo: https://github.com/0xSSfL/rally, branch `main`)
2. `cat AGENTS.md` — rules for working on this project (worktrees,
   phase-per-functionality, one PR per feature)
3. `cat context.md` — full project context: original vision, design
   decisions, status, key files, roadmap
4. `git pull` (if there are remote changes)
5. Pick a phase from `PHASES.md`
6. Run tests: `cargo test`
7. Build and run: `cargo build --release && ./target/release/rally`

Config lives in `~/.config/rally/` (not in the repo).

Everything we work on stays documented in the repo — see the phase log
(`PHASES.md`), the workflow rules (`AGENTS.md`) and the user docs
(`README.md`) — so the project can be continued from any machine or place.

---

## Phase 0 — Planning & scaffolding

**Done.**

- Decided: TUI (not GUI), Rust + ratatui, started in `~/Work/rally`.
- Design: providers are either `cli` (a command run in a pty, ssh-able) or
  `api` (OpenAI-compatible HTTP chat in-app). Machines come from
  `~/.ssh/config`. Built-in providers: opencode, codex, claude.
- Environment: cargo 1.100, Node 22 (unused), dwm running; claude/codex/opencode
  exist locally (spawning them from the TUI works — we saw the live OpenCode
  pane render).

## Phase 1 — Core model, config, machines

**Done.**

- `src/models.rs`: `Provider` (Cli{command,env} | Api{base_url, api_key_env,
  model}), `Machine` (Local | Ssh), `SessionSpec`, `Session` runtime,
  `SessionStatus` (Running/Idle/Failed/Disconnected).
- `src/ssh_config.rs`: parse `~/.ssh/config` → machines (scrap, scraping,
  zsync, AI, vocallremote-*, ...).
- `src/providers.rs`: built-ins + user `providers.json` merge.
- `src/config.rs`: `~/.config/rally/{rally.json, providers.json,
  machines.json}`; default sessions = local CLI sessions for opencode/codex/claude.
- Tests: config roundtrip, providers merge, ssh parsing, ssh→machines mapping.

## Phase 2 — Local CLI sessions (pty + emulation)

**Done.**

- `src/pty_session.rs`: `spawn_cli_session` — portable-pty, reader thread,
  vt100 emulator (2000-row scrollback), writer, master for resize.
- Remote sessions spawn `ssh -tt host 'cd <cwd>; exec <cmd>'`.
- UI renders the terminal bottom-aligned; typing goes to the pane.
- Tests: shell quoting, ssh args, remote command building, pty spawn +
  screen readback ("rally-ok"), exit-status polling, missing-binary failure.

## Phase 3 — API backend (OpenAI-compatible)

**Done.**

- `src/api.rs`: `stream_chat` — POST `{base_url}/chat/completions`, SSE
  streaming (`data:` parsing, `[DONE]`, SSE error extraction), non-SSE JSON
  fallback, bearer auth from env.
- API sessions in the app: composer chat (`› text` + Enter), log of
  user/assistant messages, status Running/Idle/Failed.
- API key read from environment (`api_key_env`) — rally never stores keys.

## Phase 4 — TUI core

**Done.**

- `src/app.rs`: session state, focus cycling (Tab/Shift+Tab), key routing
  (Cli → pane bytes; Api → composer), new-session wizard
  (Machine → Provider → Cwd → Confirm), create/close sessions, persists
  `rally.json`, kills CLI children on quit.
- `src/ui.rs`: sidebar (sessions, focus highlight, status icons), main pane
  (terminal emulation or chat log + composer), status bar, wizard overlay.
- `src/tui.rs`: raw mode + event loop (25ms poll), resize handling.
- `src/main.rs`: TUI + `--list`, `--providers`, `--machines`, `--version`.
- Smoke tested: TUI draws; live OpenCode pane renders; `ctrl+q` quits;
  children killed on shutdown; wizard flow creates sessions.

## Phase 5 — Polish + first GitHub push

**Done.**

- Fixed: Enter on CLI pane now reaches the pane.
- Quit rules: `ctrl+q` always; `q` quits when nothing is focused.
- Spawn failure shows the error message in the pane area.
- Example `providers.json` written on first run ("gpt" API provider +
  "my-editor" CLI provider example).
- `cargo test`: 22 passing (6 unit + 16 integration).
- Pushed to https://github.com/0xSSfL/rally (private, branch `main`).

## Phase 6 — Agent workflow: AGENTS.md (rules + this work)

**Done.**

- Added `AGENTS.md` — project overview, setup, and the workflow rules:
  - **Worktree rule:** before making changes, create a worktree inside the
    project (`git worktree add wt/<feature> -b feat/<feature>`) and work in
    `wt/<feature>`; `wt/` dirs are ignored (`.gitignore`).
  - **Phase rule:** when a functionality is finished — `cargo test` all
    pass → add a full completed phase entry to `PHASES.md` (next free phase
    number, name, what was done, files changed, tests done) → commit → push
    → `gh pr create` (one PR per feature).
  - **Continuity rule:** everything that matters stays documented in the
    repo — the phase log (`PHASES.md`), workflow rules (`AGENTS.md`), user
    docs (`README.md`) — so the project continues from any machine or place.
- Updated "How to continue" in `PHASES.md` to mention `AGENTS.md` first.
- Added `/wt/` to `.gitignore`.
- Tests: `cargo test` — 22 passing (same as Phase 5: 6 unit + 4 app + 5
  config + 3 pty + 4 ssh_config).

## Phase 7 — Import opencode.json providers (API providers from opencode)

**Done.**

- `src/providers.rs`: `import_opencode_providers_from_text` — parse the
  opencode provider map (`~/.config/opencode/opencode.json`): entries with
  `settings.baseURL` + env var (`env[0]`) become rally API providers
  (`ProviderKind::Api`). Model = `settings.model` or first of `models`
  keys. Providers without env/baseURL/model are skipped.
- `src/providers.rs`: `import_opencode_providers` — reads the file.
- `src/config.rs`: `Rally::load_at` merges imported providers; rally's own
  `providers.json` still wins on id conflicts.
- Tests: `providers.rs` unit tests — parser: imports (baseURL+env+model),
  skips (no env / no baseURL / no model / invalid JSON / empty).
- Tests: `cargo test` — 24 passing (8 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Note: rally calls `<base_url>/chat/completions`; opencode's baseURLs are
  OpenAI-compatible, so they work as-is.

## Phase 8 — context.md — Full context doc, linked from AGENTS.md

**Done.**

- Added `context.md` — the full picture: original vision (user's words),
  design decisions, current status (per PHASES.md), key files, and how to
  continue.
- `AGENTS.md` links to it first: "read `context.md` — full context,
  read it before starting."
- `PHASES.md` "How to continue" mentions `context.md` (step 3).

## Phase 9 — Next (planned, not started)

Pick the next item when you continue — in priority order:

1. **Remote API sessions** — API chats could run on SSH machines, not just local.
2. **Session rename** (`ctrl+r`) — rename a session in the sidebar.
3. **Attach to running agents** — on servers, rally could notice an existing
   agent process instead of always spawning new ones.
4. **Teams/architect** — spawn several agents (mixed machines) to work in
   parallel on one project.
5. **Scrollback navigation** — page up/down in CLI panes (vt100 scrollback).
6. **Import opencode.json providers** — read `~/.config/opencode/opencode.json`
   and offer its API providers in the provider picker.
7. **UI-interaction tests** — wizard flow test, key-routing tests, typed-input
   tests in the pty.
8. **Docs polish** — README improvements.
9. **Status refresh polish** — heartbeat/`Disconnected` handling for remote panes.

---

### How we validated

- `cargo test` — 22 tests (unit: api parser, ssh args, shell quoting;
  integration: ssh config parse, config roundtrips, pty spawn + screen
  readback, app session lifecycle, key routing).
- TUI smoke via a Python pty driver: draws UI, live OpenCode pane, ctrl+q exit,
  children killed on shutdown.
- Release build clean (`cargo build --release`).
