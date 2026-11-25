# Phase 20 — TUI design: pywal palette, sidebar groups, pane chrome

**Done.**

- `src/theme.rs` — reads `~/.cache/wal/colors` once and maps pywal ANSI slots
  to UI roles (accent, text, muted, green/red/yellow, panel). Falls back to
  ANSI/terminal colors when pywal is absent, so the TUI follows dwm/pywal
  instead of forcing a fixed palette.
- `src/ui.rs` — sidebar now has an accent " sessions " header, sessions grouped
  by machine (`▸ <machine>`), status icons colored by pywal semantics, a divider,
  and muted hints. Main pane has an accent border with a `name · provider` title;
  status bar uses panel background and semantic colors. Wizard, rename and model
  picker are centered modal panels with `Clear` and an accent border.
- `tests/ui_tests.rs` — updated to read content inside the new pane chrome;
  isolated the hint test from locally-detected chats so it stays deterministic.
- `src/lib.rs` — exports the new `theme` module.
- Tests: `cargo test` — 47 passing, 1 ignored (live opencode smoke).
- Verified by launching the release binary in a pty and printing the screen.
