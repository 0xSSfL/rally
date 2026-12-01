# Phase 88 — copy mode walks the whole chat, like vim

**Reported.** "the copy mode why i do the j/k like i need to scroll up and down in the chat page but
it's doesn't", then clarified: "like neovim exactly i can do like 8j/K he can go 8 lines or the ctrl+d
and ctrl+u scroll half of page?"

## The bug

`copy_move_to` clamped the cursor to `cm.area` — the transcript rect captured once on entering copy
mode — and set `dirty`. Nothing in copy mode ever called `App::scroll`. So `j` at the bottom row was a
no-op and the cursor could not leave the screen it started on: the entire scrollback was unreachable
from copy mode.

Two motions were also **never implemented**. `copy_mode_key` had:

```rust
if s.ctrl {
    if s.name == "c" { self.exit_copy_mode(); }
    return true;          // every other ctrl key swallowed
}
```

so `ctrl+d` / `ctrl+u` were consumed and did nothing.

## What was built

- **`copy_move_vertical(n, up)`** walks `n` lines, scrolling one line at a time when the cursor
  reaches an edge. Scrolling goes through `App::scroll`, so it keeps `max`/`nav_slack` clamping and the
  `fetch_older` trigger. When a scroll is clamped the cursor stays on the edge instead of moving into
  nowhere.
- **`j`/`k`, `ctrl+d`/`ctrl+u`, `ctrl+f`/`ctrl+b`, `pageup`/`pagedown`** all route through it when
  the copy area is the transcript. `ctrl+d`/`u` do `h/2` and `ctrl+f`/`b` do `h`, per the report.
- **`gg` / `G`** reach the real top and the live bottom. `copy_g_top` keeps the larger of the known
  total and the cache total, because `transcript_complete()` overwrites `transcript_lines` from the
  rendered cache — computing `max` from the post-reset value put `gg` at 0.
- **`copy_scroll_by(n, up)`** backs `ctrl+d/u/f/b`: the view moves and the cursor is pinned to its
  edge row, so they read like the app's own half-page keys rather than a burst of `j`s.
- **`CopyMode::transcript`** records whether the area is the transcript or the prompt. On the Home
  route there is no scrollback, so `j`/`k` move inside the prompt rect and never scroll the chat.
- **The area is re-read each key.** A resize or dock change used to leave `cm.area` stale.
- **Visual mode across a scroll re-anchors** to the cursor row. Copy mode selects cells in the last
  rendered frame; after a scroll those cells show different text, so an old anchor would silently
  select content the user never saw. `Selection::bounds` still confines the copy to the transcript.

## Two things that look like bugs and are not

- **`100k` moves the view 81 lines, not 100.** The first `h - 1` presses walk the cursor inside the
  visible screen before the view starts scrolling. Vim does the same. The test asserts this.
- **`j` at the live bottom does nothing.** `scroll_from_bottom` grows going *back* in history, so `k`
  is the motion that walks into the transcript; `j` at 0 has nothing newer below it.

## Motions, as they now stand

`h j k l` · `0` `$` · `w` `b` · `gg` `G` · `v` `V` · `y` · `/` `n` `N` · `pageup` `pagedown` ·
`ctrl+d` `ctrl+u` `ctrl+f` `ctrl+b`, with counts on the motions.

**Not present:** `e`, `^`, `{`, `}` — left out on purpose after the user said they don't use them.

`N` (backwards search) already worked: `n` routes through `copy_search(&q, !s.shift)`, so shift-`n`
reverses the direction. An earlier draft of the PR description wrongly listed it as missing; it was
never broken.

## Files changed

- `crates/rally-tui/src/app/copy_mode.rs` — all of the above, plus 10 tests.

## Tests

- `cargo test -p rally-tui --lib copy_mode` — **26 passed, 0 failed**.
- `cargo test -p rally-tui --lib` — **825 passed, 1 failed, 5 ignored**. The one failure is
  `app::perf::perf_frame_cost_independent_of_transcript_length`, a 40 ms debug wall-clock budget on a
  machine at load 20–40; re-run alone it passes. No other failure.

New tests: `k_at_the_first_row_scrolls_the_view_up_one_line`,
`a_hundred_k_walks_the_view_far_past_the_first_screen`, `a_count_moves_that_many_lines`,
`a_count_at_the_edge_scrolls_that_many_lines`, `ctrl_u_and_ctrl_d_move_half_a_screen`,
`ctrl_b_and_ctrl_f_move_a_whole_screen`, `gg_reaches_the_oldest_loaded_line_and_g_the_live_bottom`,
`scrolling_stops_at_the_live_bottom_instead_of_running_past_it`,
`the_prompt_route_never_scrolls_the_transcript`.

`a_hundred_k_walks_the_view_far_past_the_first_screen` is the report as a test: it fails on the old
code because the view never moved at all.
