# Phase 16 — Fix error rendering (short errors, no PATH dump)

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
- Tests: `cargo test` — 39 passing, 1 ignored (live opencode smoke).
- Reproduced with a missing-command provider: before the fix the error
  wrapped across 9 lines and overflowed the status bar; after it is one
  short line.
- Rebased onto main through Phase 15; sidebar hints now include the `ctrl+r`
  rename and `ctrl+p` model hints from those phases.
