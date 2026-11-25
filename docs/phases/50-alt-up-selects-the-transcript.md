# Phase 50 — `alt+↑` selects the transcript, not the left rail (fix/selection-bounds)

**Done.** One report: pressing `alt+↑` to select the previous message highlighted and copied the
left rail along with the transcript.

- **The row rule was written for a mouse drag, then reused for navigation.** `Selection::contains`
  and `Selection::text` computed a middle row's columns as `from = 0, to = u16::MAX` — "everything on
  this row". That is right for a drag, where the pointer defines the edges, and wrong for a
  navigation selection, which spans a message and so always has middle rows. Those rows reached
  column 0, across the fleet rail: the highlight painted it, and `y` copied its session titles.
- **A selection now carries the region it may touch.** `Selection::bounds: Option<Rect>` is "the only
  region this selection may paint or extract text from", and the row→column rule moved into one
  private `Selection::columns(y)` so `contains` and `text` cannot disagree:
  - a row outside `anchor..=focus` yields nothing;
  - middle rows still default to `0 .. u16::MAX` (mouse edge-to-edge preserved);
  - with non-empty `bounds`, rows outside `bounds.y..bounds.bottom()` yield nothing and the columns
    are clamped to `bounds.x .. bounds.right()-1`;
  - an empty rect is ignored rather than treated as a 0×0 cage, so a caller that sets
    `bounds: Some(Rect::default())` before the first draw selects normally instead of selecting
    nothing.
  `contains` and `text` are now thin wrappers over `columns`, and `text` also clamps to the buffer's
  own area. A row outside the bounds contributes an empty line, so the row count and alignment are
  unchanged.
- **Only navigation is bounded.** `select_navigated_message` sets
  `bounds: (!r.is_empty()).then_some(r)` from `transcript_rect`; `selection_down` (and the copy-mode
  constructions) keep `bounds: None`, so a mouse drag is byte-identical to before — `columns`
  reduces to the old expression.

Files changed:

- `crates/rally-tui/src/app/selection.rs` — the `bounds` field, `columns()`, `contains`/`text` over
  it, and 4 tests: `a_nav_selection_never_paints_the_left_rail`,
  `a_nav_selection_copies_only_the_transcript`,
  `pressing_alt_up_selects_only_the_transcript_and_never_the_rail`, and
  `a_mouse_drag_still_selects_a_middle_row_edge_to_edge`.
  The third is the one that matters: it drives the **real `alt+up` stroke through `App::on_key`**,
  asserting the stroke resolves to `session.message.previous` and then checking the drawn buffer, so
  the whole chain (binding → `dispatch` → `navigate_message` → `select_navigated_message` →
  `bounds`) is exercised. The earlier three construct a `Selection` by hand and skip every link, so
  a dropped `bounds:` line or a rebind still passed.
- `crates/rally-tui/src/app/input.rs` — `select_navigated_message` passes `bounds`, with a comment
  on why the rect bounds the rows *between* the ends.
- `crates/rally-tui/src/app/copy_mode.rs`, `crates/rally-tui/src/app/catchup230_tests.rs` —
  `bounds: None` on the existing struct literals (compile-only; the field is new).

Tests run:

- `cargo test -p rally-tui --lib` — 0 failed.
- The new key-driven test was proven load-bearing: setting `bounds: None` in
  `select_navigated_message` (the pre-fix behaviour) makes both nav tests fail, with the rail
  columns highlighted; restoring it passes.
- Mouse behaviour pinned: a `selection_down(4, r.y)` / `selection_drag(4, r.y+2)` drag on a 120×30
  frame **with the rail visible** still asserts reverse-video at `x=0` and at `buf.area.right()-1`.

- Validated by the human in a real TUI: `alt+↑` / `alt+↓` message navigation behaves correctly.
