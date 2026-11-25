# Phase 13 — Scrollback navigation

**Done.**

- `src/models.rs`: `CliState.scrollback` — the vt100 scrollback offset; 0 =
  live view.
- `src/app.rs`: `pgup`/`pgdn` in `normal_key` (page = term height − 2, min 1);
  any other key returns to the live view when scrolled; `pub fn clamp_scrollback`;
  `scroll_focused`, `reset_scrollback`.
- `src/pty_session.rs`: new `CliState` literals initialize `scrollback: 0`.
- `src/ui.rs`: status bar shows `scrollback +N` in yellow when scrolled.
- `README.md`: `pgup`/`pgdn` keys row.
- `tests/scrollback_tests.rs`: 2 tests (clamp math; PageUp scrolls, typing resets).
- Tests: `cargo test` — 30 passing (28 + 2).
