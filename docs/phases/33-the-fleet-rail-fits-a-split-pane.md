# Phase 33 — The fleet rail fits a split pane (feat/ocd-replace)

**Done.** `ctrl+x e` did nothing at all in a 92-column pane — the common case
of a tmux split. The rail's width gate compared the terminal against
`rail_width() + 64`; `rail_width()` is already clamped to the terminal, so the
threshold was really 42 + 64 = **106 columns**, and `fleet.focus` returns
`false` below it with no message.

- `crates/rally-tui/src/app/fleet.rs`: `fleet_rail()` now asks for
  `SESSION_SIDEBAR_WIDTH + SESSION_CONTENT_MIN_WIDTH` = **42 + 44 = 86**
  columns — the rail at its preferred width beside a readable transcript.
  Comparing against the clamped `rail_width()` was the bug: it lets the rail
  shrink to nothing and still "fit".
- `crates/rally-tui/src/app/fleet_tests.rs`: new
  `fleet_rail_fits_a_ninety_two_column_pane` (exactly the pane size that broke)
  plus the existing `fleet_rail_still_needs_width` (80 columns stays hidden).
- `docs/ENVIRONMENTS.md`: the rail section states the 86-column minimum and
  that below it the chord is silently ignored.
- Tests: `cargo test -p rally-tui --lib fleet` — 17 passed, 0 failed.
- NOT committed/pushed — pending human validation.
