# Phase 18 — Alternate screen (no stale shell content)

**Done.**

- `src/tui.rs`: enter crossterm's alternate screen on startup and clear it
  before the first draw; leave it and disable raw mode on exit. Shell output
  from before rally started is no longer visible behind the TUI (the user's
  screenshot showed old `cargo build`/`ls` lines bleeding through).
- `tests/alt_screen_tests.rs`: pty regression test — seeds a vt100 screen with
  a stale-content marker, launches the real binary, and asserts the marker is
  gone and the alternate screen is active.
- Tests: `cargo test` — 41 passing, 1 ignored (live opencode smoke).
