# Phase 21 — Server switcher (ctrl+s)

**Done.**

- `src/app.rs`: `active_machine: Option<String>` filter; `Mode::MachinePicker`
  with `ctrl+s`; picker lists "All servers" plus every machine, starts on the
  current one; Enter selects and focuses the first visible session, Esc
  cancels. `visible_indices()` and `focus_cycle()` now respect the filter so
  `tab` only cycles the selected server's sessions/chats.
- `src/ui.rs`: picker overlay with accent chrome; sidebar shows the active
  server and `ctrl+s all` hint; hints updated (`ctrl+p model · ctrl+s server`).
- `tests/machine_tests.rs`: 2 tests (picker opens and filters, tab cycles only
  visible and "All servers" restores). `tests/alt_screen_tests.rs` now waits
  for the alternate screen instead of a fixed sleep (removed flake).
- `tests/ui_tests.rs`: hint assertion updated for the new key.
- Tests: `cargo test` — 49 passing, 1 ignored (live opencode smoke).
