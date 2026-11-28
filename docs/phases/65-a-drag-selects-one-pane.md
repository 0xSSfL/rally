# Phase 65 — a mouse drag selects one pane, not the screen (fix/selection-pane-bounds)

**Done.** One report: "when i select a text it's select also the panel and the terminal if they
opened … if i select the chat it's chat, terminal it's terminal." A drag that began in the chat
highlighted and copied the terminal's columns (and the sidebar's, and the rail's), and a drag
inside the terminal swept the chat back.

- **The row rule was written for a two-pane screen, then outlived it.** `Selection::columns`
  computed a middle row's columns as `from = 0, to = u16::MAX` — "everything on this row". When the
  screen really was *rail | chat* that was the right answer; once a terminal, a diff panel or a
  docked sidebar shares the frame, every row between the drag's ends reaches straight through them.
  Phase 50 had already added `Selection::bounds` for the `alt+↑` navigation selection; mouse drags
  still passed `bounds: None`, so they stayed unbounded.
- **A drag now belongs to the pane it started in.** `App::pane_bounds_at(x, y)` answers "which
  region may this drag touch", and `selection_down` stores its answer in `bounds` **once, at
  button-down**. The pointer may cross panes during the drag and the frame's rects may change under
  it, but the drag keeps the pane it began in. `columns()` already clamps both the painted span and
  the extracted text to `bounds`, so the focus may legally run outside and needs no extra clamping.
- **The panes are resolved in a fixed order**, because they overlap on screen:
  1. a dialog is open → `None`. Dialogs are modal and sit above every pane; their text selection
     must keep working across the whole frame, as before;
  2. a right pane is on screen — `terminal_visible().is_some() || active_panel().is_some()` — and
     the point is inside `terminal_rect` → that rect. The *predicate* decides, not the rect:
     `terminal_rect` is only assigned inside the pane branches, so it is stale the moment no pane
     is open;
  3. the sidebar, when it was drawn and contains the point;
  4. otherwise the session's content area: left of it is the rail, the rest is the chat;
  5. no session on screen (home, a plugin route) → `None`, unbounded, exactly the old behaviour.
  Every branch returns `Some` only for a non-empty rect, because `columns()` ignores an empty one —
  `Some(Rect::default())` would silently mean "unbounded", the opposite of the intent.
- **The chat's right edge is clamped by the sidebar too.** A docked sidebar is drawn *inside* the
  session area at its right edge, so clamping the chat to the terminal alone would still let a drag
  paint it. The chat's right edge is the smaller of the terminal's `x` and the sidebar's `x`. The
  two cases are exclusive (a right pane replaces the sidebar), so this is a no-op on the terminal
  path and the fix for the sidebar path.
- **Two rects were missing from the frame.** `session_rect` (what `draw_session` receives, i.e. the
  frame after the rail) and `sidebar_rect` are recorded each frame and cleared in `App::draw` next
  to `dialog_rect`, so a route change cannot leave a stale pane behind and clamp a drag to a region
  that is no longer on screen.
- **Edge-to-edge selection inside a pane is unchanged.** A drag down the chat still selects whole
  chat rows; it simply stops at the chat's own border now.

Files changed:

- `crates/rally-tui/src/app/mod.rs` — `session_rect` and `sidebar_rect` on `App`, defaulted in
  `App::new`.
- `crates/rally-tui/src/app/view.rs` — both cleared in `App::draw`, set in `draw_session` and
  `draw_sidebar`.
- `crates/rally-tui/src/app/selection.rs` — `pane_bounds_at`, `selection_down` storing its answer,
  the `bounds` doc comment, and the tests. `columns()`, `contains()`, `text()`, `draw_selection()`,
  the `Selection` struct, `select_navigated_message` and `copy_mode.rs` are untouched.
- `a_mouse_drag_still_selects_a_middle_row_edge_to_edge` became
  `a_mouse_drag_selects_the_chat_edge_to_edge_without_the_rail`: the middle row still spans the chat
  from its own left edge to the right one, but the rail columns stay clean. That test was written in
  Phase 50 to prove drags were byte-identical to the pre-`bounds` behaviour; the change is the point
  of this phase, so it now asserts the new rule.
- Six new tests, each asserting both the highlight and the copied text, and each non-vacuous (it
  also checks that an unbounded `Selection` of the same span *does* reach the neighbouring pane):
  `a_chat_drag_with_a_terminal_open_never_paints_or_copies_the_terminal` (driven through
  `App::on_mouse` down/drag/up), `a_drag_anchored_in_the_terminal_never_paints_or_copies_the_chat`,
  `a_chat_drag_with_the_rail_never_paints_or_copies_the_rail`,
  `a_drag_anchored_in_the_rail_stays_in_the_rail`,
  `a_chat_drag_with_the_sidebar_open_never_paints_or_copies_the_sidebar`, and
  `a_drag_with_no_session_on_screen_stays_unbounded`.

Tests run:

- `cargo test -p rally-tui --lib` — **715 passed, 1 failed**; the one failure is
  `app::perf::perf_frame_cost_independent_of_transcript_length`, a debug-build wall-clock budget of
  40 ms that the machine's load (average 33 on 8 cores, 15 concurrent `rustc` from other worktrees)
  blows past. Re-run alone on a quieter machine it passes. All 19 `app::selection::tests` pass.
- Load-bearing: with `selection_down` passing `bounds: None` again, **6 tests fail** — exactly the
  six above — and restoring it passes. The clamp is what stops the leak, not an accident of layout.
- `cargo test --workspace --no-fail-fast` — 214 binaries, **3461 passed, 7 failed, 14 ignored**.
  The crate this phase changes is green: `rally-tui` **716 passed, 0 failed, 5 ignored**. All seven
  failures are outside it, in crates that do not depend on `rally-tui` and so cannot see the diff
  (`grep rally-tui crates/rally-core/Cargo.toml crates/rally-codemode/Cargo.toml` finds nothing):
  - `rally-codemode::stdlib_number::math` and `::sampled_formatting_and_math` — `Math.acosh(2)` off
    by one ULP. Reproduced on `main` in the main checkout: identical failure.
  - `rally-codemode::upstream_replay::upstream_{2_3_0,2_3_1,}_executions_replay` — Date/coercion
    divergences. Reproduced on `main`: fails there too, 3 mismatches against this run's 2–3.
  - `rally-core::permission_always::always_reply_saves_rule_for_session_project` — a permission-id
    `unwrap`.
  - `rally::e2e::run_stopped_by_a_signal_cancels_and_exits_at_once` — a 2.8 s wall-clock budget on a
    machine at load average 33.
  `app::perf::perf_frame_cost_independent_of_transcript_length` failed in an earlier `-p rally-tui`
  run and passed in the workspace run; it is a 40 ms wall-clock budget, not a correctness test.
