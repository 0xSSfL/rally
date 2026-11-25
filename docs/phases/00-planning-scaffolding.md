# Phase 0 — Planning & scaffolding

**Done.**

- Decided: TUI (not GUI), Rust + ratatui, started in `~/Work/rally`.
- Design: providers are either `cli` (a command run in a pty, ssh-able) or
  `api` (OpenAI-compatible HTTP chat in-app). Machines come from
  `~/.ssh/config`. Built-in providers: opencode, codex, claude.
- Environment: cargo 1.100, Node 22 (unused), dwm running; claude/codex/opencode
  exist locally (spawning them from the TUI works — we saw the live OpenCode
  pane render).
