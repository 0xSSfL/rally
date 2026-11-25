# Phase 4 — TUI core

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
