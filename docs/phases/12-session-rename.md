# Phase 12 — Session rename

**Done.**

- `src/app.rs`: `Mode::Rename(RenameState { index, buffer })`; `ctrl+r` opens
  rename for the focused session (prefills with the current name); typing
  appends (max 60 chars), backspace deletes, Enter commits, Esc cancels.
  `commit_rename` trims the name, rejects empty, updates `spec.name`,
  rebuilds `rally.sessions`, and saves `rally.json`.
- `src/ui.rs`: centered rename overlay ("rename session — enter save ·
  esc cancel"); sidebar footer adds `ctrl+r rename`.
- `README.md`: keys table + feature line mention `ctrl+r`.
- `tests/rename_tests.rs`: 3 tests (prefill+commit persists via
  `Rally::load_at`, esc cancels, empty name rejected).
- Tests: `cargo test` — 28 passing (25 + 3).
