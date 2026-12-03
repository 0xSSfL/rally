# Phase 97 — copy mode selects across the whole chat, not one screen

`<leader>/` copy mode selected *screen cells*. That is a stable address only while the screen does
not move, so a visual selection died at the edge of the pane it started on: `v`, then `k`/`ctrl+u`
into history, and the highlight stayed pinned to the rows below — `y` copied the wrong text, and the
selection could never grow past one screen of a chat that is usually many screens long.

This phase gives the transcript its own coordinate space and leaves the prompt path exactly as it
was.

## Design

Two coordinate spaces, deliberately, because the two panes have different properties:

| | prompt / Home | transcript |
|---|---|---|
| position | absolute screen cell | `(line index, column)` |
| highlight | `Selection` in `selection.rs` | `draw_copy_mode_selection` |
| text | `Selection::text` over the frame | `copy_transcript_text` over the transcript cache |
| scrolls? | no — a cell is stable | yes — so a cell is not stable |

A transcript line index does not change when the view scrolls: scrolling changes *which* line a
screen row shows, not which line the anchor addresses. That is the whole fix. The screen cursor is
then **derived** from the line-space focus:

```rust
// draw_transcript: max = total - h; offset = max - from_bottom
App::transcript_window() -> Option<(offset, total, area)>
```

`transcript_window()` (`:100`) is one function holding that arithmetic, so motion, painting and text
extraction cannot drift from the draw path — they all ask the same question. A line outside the
window pins the cursor to that edge row, so the cursor can never paint outside the paste area.

`CopyMode` gained three fields (`crates/rally-tui/src/app/copy_mode.rs:47-52`): `t_anchor` and
`t_focus`, the fixed and moving ends in line space, and `t_linewise`, which distinguishes `V` from
`v`.

### Line space is seeded lazily, not on entry

`copy_ensure_line_space()` (`:131`) completes the transcript render and seeds the focus on the *first
motion or yank*, not when copy mode opens. `transcript_complete()` on a huge chat renders every row;
doing that on `leader /` would make entering copy mode stall. Entering stays instant, and a user who
only looks around pays nothing. `enter_copy_mode` therefore does not seed at all.

`copy_seed_line_space()` (`:118`) puts the focus on the bottom-left — the same cell the screen cursor
already sits on — so the two spaces agree the moment line space appears.

### Scrolling no longer moves the anchor

`copy_pin_after_scroll()` (`:668`) keeps the screen cursor pinned to its edge row — that part is
right, it is what makes `k` at the top row scroll one line at a time — but it no longer re-anchors.
Re-anchoring was exactly the bug: it moved the fixed end to follow the screen, so the selection was
welded to one screen.

The prompt path still re-anchors (`:679`), because there a cell *is* the address and the text under
it does not change; keeping that behaviour is what lets the Home path stay untouched.

### `v` is char-wise, `V` is line-wise

The two are genuinely different and the first draft conflated them, which the tests caught
(`"g"` instead of `"gamma"`). Modelled on vim:

- `v` toggles visual and anchors at the focus cell. A multi-row block copies the first line from its
  anchor column, the middle lines whole, and the last line from column 0 **to the focus column** — so
  `v`, `kk` over `hello world / second line / third` yanks `hello world\nsecond line\nt`.
- `V` (`name: "v", shift: true` — what a terminal actually reports for a capital letter, see
  `keymap::stroke_from_event`) selects whole rows: `t_linewise` makes every line in the range copy in
  full, and the columns only place the cursor. The same block yanks
  `hello world\nsecond line\nthird`.
- `V` while already line-wise leaves visual mode; `v` inside a line-wise selection narrows it to
  char-wise and keeps both ends and the anchor line.

## Column extraction, and where it approximates

`copy_transcript_text()` (`:1056`) builds text from the transcript cache, not from the frame, which is
what makes pages that scrolled away part of the copy. First and last lines are sliced by **display**
column; middle lines are taken whole; every row is `trim_end`ed and the rows joined with `\n`.

The slice uses the renderer's own width function, `locale::width` over `locale::graphemes`
(`slice_columns`, `:1176`), so a wide glyph occupies two columns exactly as it does on screen.

Deliberate approximations, none of them visible in ordinary text:

- A wide glyph straddling a slice boundary is **dropped**, not split. Half a CJK character is not
  text; dropping it keeps the copy well-formed, at the cost of one character when a selection ends
  mid-glyph.
- Columns index the *rendered row*, so a line the renderer wrapped into several rows is copied as
  those rows, not re-joined into its source line. The selection covers what is on screen.
- A row past the rendered cache is one of the `nav_slack` blanks below the live bottom. It keeps its
  place in the range as an empty string instead of shrinking the yank, so `hi - lo + 1` rows are
  always produced.
- `w`/`b` (`copy_word_line`, `:466`) walk **characters**, while every stored column is a display
  cell. On ASCII text the two coincide; past a wide glyph a word motion can land one cell off. The
  column it writes is still a valid screen cell, so nothing paints outside the pane — the motion is
  just not glyph-aware. Fixing it means carrying a char index through the focus as well, which the
  rest of the mode does not need.

`char_prefix_width` (`:1152`) finds the search match column by comparing **characters**,
case-insensitively. The obvious version — lowercase the line, find a byte offset, slice the original
— is wrong: lowercasing can change a character's byte length (`İ` is two bytes, its lowercase three),
so the offset would not index the original string.

## Painting

`draw_copy_mode_selection()` (`:1020`) is a *separate* painter, called from `view.rs:110` right after
`draw_selection`. `Selection::columns`/`bounds`/`text`/`draw_selection` are untouched: their cell
semantics belong to the mouse, and bending them to carry line indexes would have put the transcript's
coordinate space into a type the mouse relies on.

The painter walks the visible rows, maps each to `offset + row`, and reverses columns within
`area.intersection(buf.area)` only — the phase 65/67 rule that a keyboard selection can never reach
the rail or the terminal is unchanged, and there is a test for it.

## Files changed

- `crates/rally-tui/src/app/copy_mode.rs` — the feature. New: `transcript_window` (`:100`),
  `copy_seed_line_space` (`:118`), `copy_ensure_line_space` (`:131`), `copy_line_text` (`:146`),
  `copy_line_end` (`:151`), `copy_max_col` (`:158`), `copy_set_focus_col` (`:452`),
  `copy_word_line` (`:466`), `copy_last_word_start` (`:519`), `copy_set_focus_line_col` (`:538`),
  `copy_derive_cursor` (`:746`), `copy_after_move` (`:763`), `copy_line_mode` (`:796`),
  `copy_search_lines` (`:978`), `copy_line_range` (`:1003`), `draw_copy_mode_selection` (`:1021`),
  `copy_transcript_text` (`:1057`), `copy_transcript_selection` (`:1087`),
  `copy_selected_line_count` (`:1140`), and the free functions `char_prefix_width` (`:1152`) and
  `slice_columns` (`:1175`). Rewritten: `copy_move_vertical` (`:582`), `copy_scroll_one` (`:616`),
  `copy_scroll_by` (`:630`), `copy_pin_after_scroll` (`:668`), `copy_g_top` (`:687`),
  `copy_g_bottom` (`:719`), and the `v`/`V` arms of the key handler.
  `copy_sync_visual` (`:776`) now leaves `App::selection` alone on the transcript path.
- `crates/rally-tui/src/app/view.rs:110` — one call to the new painter, after `draw_selection`. No
  drawing arithmetic changed; `draw_transcript` is the reference `transcript_window` mirrors.
- `crates/rally-tui/src/app/tcache.rs:485` — `TranscriptCache::from_lines`, `#[cfg(test)]` only, so a
  fixture can hold a complete transcript taller than the screen without building a store of messages.
  Production code never calls it.

`crates/rally-core` is untouched; `selection.rs` is untouched.

## Two existing tests changed, and why

Both changes are in `copy_mode.rs`'s own module and both are consequences of the fix, not papering
over it:

- `visual_motions_then_yank_copy_a_multi_row_block` asserted `a.selection.is_some()`. A transcript
  selection is line space now and deliberately does not populate `App::selection` (that type is the
  mouse's). It asserts the mode is visual and the range covers three lines instead. Its expected text
  stays `hello world\nsecond line\nt` — unchanged from before this phase, because `v` is char-wise.
- `escape_exits_and_clears_the_selection` asserted `a.selection.is_some()` after `v`; same reason,
  now asserts `copy_mode.visual`. It still asserts escape clears both.

One test that *looked* wrong was not changed: the first draft made `v` line-wise to force
`...\nthird`, which broke vim compatibility. `V` got its own tests instead.

## Tests

Nine new tests, all in `copy_mode.rs`'s module:

- `ctrl_u_then_yank_copies_lines_from_the_whole_chat` (`:1685`) — the report, as a test: `V`, 30×
  `ctrl+u` into history, `y`, and the copied text must hold both ends of the range. Parses the line
  numbers out and asserts the span exceeds 30.
- `a_long_k_walk_keeps_growing_the_selection` (`:1713`) — 35 `k` after `V` and the count grows at
  every step, ending at 36.
- `scrolling_never_moves_the_anchor_line` (`:1731`) — the anchor tuple is unchanged for 25 `k` while
  the ordered range grows one line per press.
- `the_highlight_never_paints_outside_the_copy_area` (`:1753`) — with the rail present, every reversed
  cell of a frame is inside the copy area.
- `search_on_the_transcript_finds_a_line_above_the_window` (`:1784`) — a match 400+ lines above the
  window is found and the view scrolls to it, with the cursor's line on screen.
- `w_and_b_walk_words_across_a_line_boundary` (`:1799`) — `w` steps to the next line at end of line
  and `b` walks back onto a word start.
- `a_whole_line_selection_yanks_the_full_rows` (`:1815`), `char_wise_and_line_wise_selections_differ_on_the_last_line`
  (`:1829`) and `line_wise_visual_toggles_and_v_narrows_it_again` (`:1844`) — the `v`/`V` semantics
  above, including the toggle and the narrowing.

Test runs:

- `cargo test -p rally-tui --lib copy_mode` — **36 passed, 0 failed, 828 filtered out**.
- `cargo test -p rally-tui --lib selection` — **32 passed, 0 failed, 832 filtered out** (the mouse
  path is unaffected).
- `cargo test -p rally-tui --lib` — **859 passed, 0 failed, 5 ignored**.
- `cargo build -p rally` — clean (the debug binary was used for the PTY check below).
- **The release build was not verified in this worktree.** It was attempted twice and killed both
  times by machine load and server restarts, so there is no evidence here that
  `cargo build --release -p rally` succeeds. It was run from the main checkout after the merge instead.
- A real PTY (`tmux`, 180×48, isolated `HOME`/`XDG_*` under `/var/tmp`, a scratch config binding
  `copy.mode` to `ctrl+b`): the footer showed `COPY  v select  y copy  esc quit`, `V` added
  `-- VISUAL --`, `jjj` typed nothing into the prompt (the mode is modal), `escape` left it, and the
  next keys (`zz`) landed in the prompt again. The probe directory is outside `$HOME` so no real
  config was discovered, and it was removed afterwards.

## What is not done

The selection is not a general text-editor selection: there is no motion beyond lines and words
(no `%`, no `f`/`t`, no text objects), no character-wise visual across a **wrapped** source line
re-joined, and no mouse interaction with line space. Copy mode is still read-only over what was
rendered — it copies the transcript as drawn, which is what the pane shows.
