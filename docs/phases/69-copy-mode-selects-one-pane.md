# Phase 69 — copy mode selects one pane, like a mouse drag (fix/copy-mode-pane-bounds)

**Done.** The same report that produced phase 65 — "if i select the chat it's chat, terminal it's
terminal" — for the *keyboard* path. Phase 65 fixed the mouse drag; copy mode (`<leader>/`, vim
motions) still swept the rail and the terminal into the selection and the copy. The leader key has
since moved to `ctrl+space` (phase 74), so the reproduction is `ctrl+space /`, not `ctrl+x /`.

- **Phase 65 fixed one of the two callers of `bounds`.** `Selection::bounds` is the field that
  confines both the painted highlight (`Selection::contains`) and the copied text (`Selection::text`),
  because both go through `columns()`. Phase 65 gave it to `selection_down` through
  `App::pane_bounds_at`. `copy_mode::copy_sync_visual` was left passing `bounds: None`, so a
  `v` + motion + `y` still spanned `0 .. u16::MAX` on every row between the ends — the exact bug,
  one keyboard shortcut away.
- **`copy_sync_visual` now passes the mode's own area as the bound.** The cursor was already
  clamped to `cm.area`, so the selection can never start outside it; passing the same rect as
  `bounds` makes the rows *between* the ends obey the same limit. An empty area yields `None`
  rather than `Some(Rect::default())`, because `columns()` ignores an empty rect and would
  silently mean "unbounded" — the opposite of the intent.
- **`enter_copy_mode` no longer falls back to the whole frame.** It preferred `transcript_rect` and
  otherwise took the entire frame, which on the Home route put the logo, the footer and any open
  dialog under the selection. It now prefers the transcript, then the prompt (Home's only content),
  then the frame, and intersects the choice with the drawn frame's area: a route change can leave a
  stale rect behind, and clamping to a region that is no longer on screen is worse than nothing.
- **Edge-to-edge selection inside the pane is unchanged.** A visual selection down the chat still
  takes whole chat rows; it stops at the chat's own border, exactly as a mouse drag now does.

Files changed:

- `crates/rally-tui/src/app/copy_mode.rs` — `enter_copy_mode`'s pane choice and frame clamp,
  `copy_sync_visual`'s `bounds`, and a `with_area` test helper (a copy area narrower than the
  frame, as when a rail or terminal shares the screen) with `with_lines` delegating to it.
- `docs/KEYMAP.md` — one sentence under `copy.mode` recording that visual selection stays in the
  chat pane and selects the prompt on Home.
- `docs/phases/69-copy-mode-selects-one-pane.md` — this entry.

Tests added, all in `crates/rally-tui/src/app/copy_mode.rs`:

- `visual_yank_copies_only_the_copy_area` — a 30-column frame whose columns `0..10` hold rail-like
  text and `10..30` the chat, with the copy area set to `Rect::new(10, 0, 20, 3)`. `v`, `k`, `k`,
  `y` must copy the chat and no rail text.
- `copy_mode_on_home_targets_the_prompt_not_the_whole_frame` — with no session the mode's area is
  `prompt_rect`, not the frame.
- `enter_copy_mode_clamps_a_stale_rect_to_the_frame` — a `transcript_rect` reaching past an 80×24
  frame yields an area inside it.

Tests run (on the earlier `1313d40` base, before `main` moved to `dba4295`):

- `TMPDIR=/tmp/rally/tmp cargo test -p rally-tui --lib copy_mode` — 15 passed, 0 failed.
- `TMPDIR=/tmp/rally/tmp cargo test -p rally-tui --lib` — 753 passed, 0 failed, 5 ignored.
- `visual_yank_copies_only_the_copy_area` proven load-bearing: reverting `bounds` to `None` makes
  it fail with the rail's text in the copy (`chat alpha one 12345 / RAIL rail chat beta two 67890 /
  RAIL rail c`); restoring the fix passes.
- The same patch was reapplied cleanly on `dba4295` (current `main`) with no rebuild at the
  request of the human. Re-run the suite before merging.

**A note on phase 65.** This work started before phase 65 landed and independently reached the same
diagnosis for the mouse path (a `Panes` registry, `selection_down` consulting it). Phase 65 merged
first with a simpler, better-scoped design — `pane_bounds_at` on the existing rects, no new registry
— so that half was dropped rather than merged twice. Only the keyboard half was still open, and it
is what this entry records.
