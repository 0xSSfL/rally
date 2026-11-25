# Phase 17 — Rendering verification (test expectation sync)

**Done.**

- Verified with the real release binary driven in a project-local pty example
  (at 24x100 and 24x80): a missing-command provider renders one short error
  line in the main pane, the status bar shows `failed`, and the sidebar hints
  are three short lines — no wrapping or PATH dump.
- `tests/ui_tests.rs`: updated `sidebar_hint_does_not_wrap_mid_word` to expect
  the current three hints (`ctrl+r` rename, `ctrl+p` model, `tab next`), which
  were added by Phases 12 and 14 after the test was written. The stale two-line
  assertion was the only failing test on main.
- Tests: `cargo test` — 40 passing, 1 ignored (live opencode smoke).
