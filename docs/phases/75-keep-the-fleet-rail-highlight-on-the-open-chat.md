# Phase 75 — Keep the fleet rail highlight on the open chat

The left rail's white/bold row is driven by `Fleet::selected`, a positional index into
`selectable_rows()`, while the main pane renders `Route::Session(id)`. The two were only
synchronised in `App::navigate()`. Every five-second fleet poll and every SSE/store
session refresh can reorder `local_chats()` (sorted by `time.updated` descending), so the
index kept naming a different chat than the one in the transcript. The purple busy dot
is computed independently, which is why the dot stayed on the real chat while the white
row drifted.

## What changed

- `crates/rally-tui/src/app/fleet.rs`
  - Added `App::fleet_highlight_pos()`: one source of truth for the drawn highlight.
    While the rail owns the keyboard (`fleet.focus`) it is the clamped cursor; otherwise
    it is the row of the open session (via `session_id()` → `store.root()`), falling back
    to the cursor only when that chat has no row on the rail.
  - `draw_fleet_rail()` derives the selected row, background, bold title, scroll-into-view
    and hit positions from that helper, so the mouse target always names the row drawn
    as selected. The busy dot remains independent.
  - Added `sync_fleet_selection_unfocused()` and called it from the `fleet_refresh()`
    success callback and `adopt_switched_sessions()`.
- `crates/rally-tui/src/app/mod.rs`
  - Focus-guarded sync after `on_event()` store updates, `SessionSync`, `ActiveSync`,
    `PendingSync` and the connected session-list fetch.
- `crates/rally-tui/src/app/fleet_tests.rs`
  - Three regressions: a refresh that sorts another chat above the open one keeps the
    highlight (by id and rendered bold) on the open chat while scroll/mouse targets agree;
    the busy dot stays with its chat; and a focused rail still moves cursor and highlight
    with the arrow keys and numbered jump.

The five-second poll itself is unchanged — only its effect on the highlight was fixed.

## Files changed

- `crates/rally-tui/src/app/fleet.rs`
- `crates/rally-tui/src/app/mod.rs`
- `crates/rally-tui/src/app/fleet_tests.rs`

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui` — 769 passed, 0 failed, 5 ignored, 0 filtered out.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — exit 0; 3772 passed,
  0 failed, 14 ignored, 0 filtered out. An earlier run failed only on the timing-sensitive
  `run_stopped_by_a_signal_cancels_and_exits_at_once` e2e test (3.2 s against a 1.9 s budget)
  under CPU contention; that test passes in isolation and the clean rerun was green.
