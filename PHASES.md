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

## Phase 9 — Remote API sessions (API chats run on SSH machines)

**Done.**

- `src/api.rs`: `stream_chat` takes an `emit: impl FnMut(ApiChunk)` callback
  instead of a channel; added `run_api_relay(base_url, model, key_env)` —
  the relay used on machines (reads one message per line from stdin,
  runs the chat on the machine, prints streamed tokens to stdout).
- `src/pty_session.rs`: extracted `spawn_in_pty(argv, cwd, env, label)`;
  added `spawn_remote_api_session(ssh, api_config)` — spawns
  `ssh -T host rally api-relay --base-url <base_url> --model <model>
  --key-env <api_key_env>`.
- `src/app.rs`: `create_session` / `load_runtime_sessions` — a session is
  a remote API session when `provider.kind == Api && !machine.is_local()`;
  keys route to the ssh pane (the relay); status = process status.
- `src/main.rs`: `rally api-relay` subcommand (usage: `--base-url`,
  `--model`, `--key-env`).
- Tests: same suite (24 passing).
- Functional check: against a mock OpenAI-compatible server —
  `rally api-relay --base-url http://127.0.0.1:8123/v1 --model m --key-env
  FAKE_TEST_KEY` streamed the SSE reply ("hi from relay") back from the
  server.
- Note: rally must be installed on the machine (it runs there); the key
  env var must exist on the machine (the HTTP call happens there).

## Phase 10 — Docs sync

**Done.**

- Corrected stale docs: test count 22 → 24 in `AGENTS.md`, main checkout
  path `~/Work/rally` → `~/work/personal/rally`, and `context.md` status
  (Phases 0–10 done).
- Pruned the roadmap: removed "Remote API sessions" (Phase 9) and
  "Import opencode.json providers" (Phase 7), which were already shipped.
- Added `docs/superpowers/plans/2026-11-20-rally-phases-10-16.md` — the
  implementation plan for the remaining phases.
- Tests: `cargo test` — 24 passing (8 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).

## Phase 11 — Remote shell environment (agents on servers)

**Done.**

- `src/pty_session.rs`: remote CLI sessions now run through a login shell:
  `ssh host "bash -lc '<cd …; exec cmd>'"`. Previously `ssh host
  'cd …; exec cmd'` ran a non-interactive, non-login shell, so `~/.profile`
  was not sourced and agents installed in `~/.local/bin` /
  `~/.opencode/bin` were "not found" (reproduced on `scraping`:
  `exec: codex: not found`; with `bash -lc` it resolves and runs).
- Note: shell functions/aliases from `.bashrc` are not loaded; put extra
  flags in the provider `command` explicitly.
- Tests: `cargo test` — 25 passing (9 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Verified on `scraping` inside a real pty: `codex --version` and
  `opencode --version` both work through the exact command rally builds.

## Phase 12 — Fix error rendering (short errors, no PATH dump)

**Done.**

- `src/pty_session.rs`: a missing executable no longer dumps the whole
  PATH into the error (`No viable candidates found in PATH "…"`). Spawn
  failures now say `command not found in PATH`; other spawn errors keep
  only their first line.
- `src/ui.rs`: failed-session errors are collapsed to one line and
  truncated to the pane width, so they cannot wrap across the screen;
  the sidebar hint is split into two short lines that fit the 30-column
  sidebar instead of wrapping mid-word.
- `src/models.rs`: the status bar shows a short `failed` label instead of
  the full error message (the full message stays in the pane).
- Added `tests/ui_tests.rs` — 3 rendering regression tests using ratatui's
  `TestBackend` to render the app at a fixed size (spawn error is short,
  long error stays on one line, sidebar hints do not wrap).
- Tests: `cargo test` — 28 passing (9 unit + 4 app + 5 config + 3 pty +
  4 ssh_config + 3 ui).
- Reproduced with a missing-command provider: before the fix the error
  wrapped across 9 lines and overflowed the status bar; after it is one
  short line.

## Phase 13 — Next (planned, not started)

Pick the next item when you continue — in priority order:

1. **Session rename** (`ctrl+r`) — rename a session in the sidebar.
2. **Scrollback navigation** — page up/down in CLI panes (vt100 scrollback).
3. **UI-interaction tests** — wizard flow test, key-routing tests, typed-input
   tests in the pty.
4. **Attach to running agents (tmux)** — notice agents running inside tmux on
   local/SSH machines and attach instead of spawning new ones.
5. **Teams/architect** — spawn several agents (mixed machines) from a team
   definition to work in parallel on one project.
6. **Status refresh polish** — heartbeat/`Disconnected` handling for remote panes.
7. **Docs polish** — README improvements.

---

### How we validated

- `cargo test` — 28 tests (unit: api parser, ssh args, shell quoting;
  integration: ssh config parse, config roundtrips, pty spawn + screen
  readback, app session lifecycle, key routing, UI rendering).
- TUI smoke via a Python pty driver: draws UI, live OpenCode pane, ctrl+q exit,
  children killed on shutdown.
- Release build clean (`cargo build --release`).
