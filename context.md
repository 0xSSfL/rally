# context.md — rally project context

Full context for anyone starting work on rally. Read this first:
`AGENTS.md` has the workflow rules, `PHASES.md` is the phase log.

## What rally is

One fast TUI for all your coding agents (Rust + ratatui). Goal: tmux-like,
fast, one app that connects all your agents — locally and on your servers.

## Original vision (the request that started this project)

> "I want to build a project: a TUI or GUI, fast, that has all my agents:
> opencode, codex, claude code and others — connect all my agents in one
> platform. My agents don't exist locally; I have different servers, and
> every server has their own agents. I want to add agents/providers via
> API, like we did with opencode."

## Design decisions

- **TUI, not GUI.** Ratatui + portable-pty + vt100. The release build
  starts fast.
- **Providers:**
  - `cli` — runs a coding CLI in a terminal pane (local or over SSH).
  - `api` — OpenAI-compatible HTTP chat (`<base_url>/chat/completions`,
    SSE streaming) — same shape as opencode.json API providers.
- **Machines:** seeded from `~/.ssh/config` (scrap, scraping, AI,
  vocallremote-*, ...). Extra machines in `~/.config/rally/machines.json`.
- **Config:** `~/.config/rally/{providers.json, machines.json, rally.json}`.
  Config lives outside the repo (not in the GitHub repo).
- **Built-in CLI providers:** opencode, codex, claude. opencode.json
  API providers are imported automatically (Phase 7).
- **Sessions:** sidebar of agents; `tab`/`shift+tab` cycles focus; typing
  goes to the focused CLI pane; API sessions chat in-app via the composer
  (`› text` + Enter).
- **Remote sessions:** rally spawns `ssh -tt host 'cd <cwd>; exec <cmd>'`
  — the agent runs on the server.
- **Remote API sessions:** the chat runs on the machine — rally spawns
  `ssh -T host rally api-relay --base-url <base_url> --model <model>
  --key-env <api_key_env>` (the HTTP call + generation happen on the
  machine). `rally api-relay` reads one message per line from stdin and
  prints streamed tokens to stdout.
- **rally.json** is updated when sessions are created/closed.

## Status

- Done: Phases 0–12 (see PHASES.md).
- Phase 13 (Next): scrollback navigation in CLI panes; the full roadmap is in
  PHASES.md ("Next (planned)").

## Key files

- `src/app.rs` — state, wizard, key routing, session create/close
- `src/pty_session.rs` — spawn CLI sessions (portable-pty + vt100 emulator)
- `src/api.rs` — OpenAI-compatible API backend (SSE streaming)
- `src/ui.rs` — sidebar, main pane, status bar, wizard overlay
- `src/config.rs` — rally.json / providers.json / machines.json + opencode.json import
- `src/providers.rs` — provider registry + opencode.json import
- `src/ssh_config.rs` — parse `~/.ssh/config`
- `src/models.rs`, `src/util.rs`, `src/tui.rs`
- `tests/` — 24 tests (unit + integration)

## How to continue

```
cd rally
cat AGENTS.md      # workflow rules
cat context.md     # full context (vision, decisions, status, files, roadmap)
cat PHASES.md      # phase log + roadmap ("Next")
git pull
```

Per AGENTS.md: before making changes, create a worktree inside the project
(`git worktree add wt/<feature> -b feat/<feature>`), work there, and when a
functionality is finished: full phase entry in PHASES.md → commit → push →
`gh pr create` (one PR per feature), then clean up the worktree.

## Notes

- rally calls `<base_url>/chat/completions` for API providers; opencode
  providers are OpenAI-compatible, so their baseURLs work as-is.
- Built-in sessions are created for opencode/codex/claude on local startup
  (`App::new_at` / `Rally::load_at`).
- Repo: https://github.com/0xSSfL/rally
