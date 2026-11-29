# Phase 79 — the copy cursor is the chat cursor

The cursor you move around in copy mode (`ctrl+space /`) was drawn by inverting the cell under it
(`Modifier::REVERSED`). Inversion has no colour of its own: it swaps whatever the character beneath
already had, so the cursor read as a dark block on a bright row and a light block on a dark one, and
never matched the cursor in the chat box. The chat box cursor is not painted at all — it is the
terminal's own cursor, coloured `text.base` through OSC 12 — so "make copy mode look the same" means
drawing `text.base` explicitly rather than letting the cell decide.

## What was done

- `draw_copy_cursor` now paints a solid block: the cell's background is `theme.text.base` (the same
  value the chat box sends as OSC 12) and its foreground is `theme.background.base`, so the glyph
  stays readable under it. The colour no longer depends on what the cursor happens to sit over.
- The plain/reversed trade was tried first and failed: a selection row is `Reset`, so trading put
  `Reset` on the block and made it disappear inside a visual selection. The cursor therefore sets
  both colours explicitly, which reads the same on a plain row and a selected one.
- Visual selection, the yank and the pane bounds from phase 69 are unchanged: this is the cursor
  only.

## Files changed

- `crates/rally-tui/src/app/copy_mode.rs` — `draw_copy_cursor`, plus two tests:
  `the_copy_cursor_is_a_block_in_the_theme_text_colour` and
  `the_copy_cursor_stays_visible_inside_a_visual_selection` (which asserts the background is not
  `Reset`, the failure the first version of the code actually shipped).

## Tests

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib copy_mode
test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 778 filtered out
```

Reverting `bg = text.base` back to `Modifier::REVERSED` makes both cursor tests fail, so they hold
the behaviour down rather than merely describing it.
