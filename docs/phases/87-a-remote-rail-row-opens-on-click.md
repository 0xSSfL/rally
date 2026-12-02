# Phase 87 — A remote rail row opens on click

## What was done

Phase D of `plan/control-plane/README.md`. The fleet rail registered a mouse hit
target only for chats on this machine (`chat.machine.is_none()`), so a remote
chat row was dead to the mouse: `enter` opened it, a click did nothing.

Every **chat** row now has a hit target, remote included, and a click runs
exactly the path `enter` runs. `fleet_switch`'s row dispatch was split into
`App::fleet_activate(groups, rows, row)` so the keyboard and the mouse cannot
drift into two different implementations; both end in `open_rail_chat`, the one
owner that decides local (`Route::Session`) versus remote (`apply_switch`).

Three things this had to get right:

- **Never `Route::Session(id)` for a remote chat.** That id belongs to another
  server; routing to it would show the wrong session, or nothing.
- **A click and the cursor must name the same row.** The target is resolved to
  one row index reused for both `fleet.selected` and the activation.
- **A stale target opens nothing.** A hit target is `(Rect, row, chat id)`:
  the id of the chat drawn in that frame. Position alone was not enough — when
  a chat drops off the rail its neighbour slides into the same position, so the
  position still "resolves", to the wrong chat. A click whose chat is no longer
  at that row does nothing at all; a wrong chat opened silently is worse than a
  no-op.

Environment, heading and spend rows deliberately get no target: a click on them
opens nothing, and switching environments stays with `enter` and the picker.

## Files changed

- `crates/rally-tui/src/app/fleet.rs` — hit target registered for every chat
  row; `fleet_switch` split into `fleet_activate` + `open_rail_chat`
- `crates/rally-tui/src/app/tabs.rs` — left click on a rail target resolves it
  once (row + chat id), sets the cursor to that row and activates it; returns
  `false` untouched when no rail target is under the pointer
- `crates/rally-tui/src/app/mod.rs` — `fleet_hits` element type and its comment
- `crates/rally-tui/src/app/fleet_tests.rs` — the tests below

## Tests

Added to `fleet_tests.rs`:

- `clicking_a_remote_rail_chat_switches_to_its_machine_and_opens_it`
- `clicking_a_remote_rail_chat_never_routes_to_the_foreign_session_id`
- `clicking_a_remote_rail_chat_without_a_switch_hook_says_why`
- `clicking_a_local_rail_chat_still_opens_it`
- `clicking_empty_rail_space_below_the_rows_opens_nothing`
- `clicking_an_environment_or_heading_row_opens_nothing`
- `one_chat_click_target_per_chat_row_and_no_others`
- `a_click_on_a_rail_row_names_the_chat_drawn_on_it`
- `a_stale_click_index_after_a_fleet_poll_opens_nothing`
- `a_stale_click_index_that_now_names_a_different_row_opens_nothing`

With the old local-only guard restored, 7 of the 9 original tests fail; the two
that still pass are the no-regression guards (local row, blank space). With only
the chat-id check removed, the two stale-index tests fail while every normal
click test passes.

One regression was found and fixed during review rather than shipped: the
"swallow the press" branch was reached for any point with no tab id, including
the transcript, which ate drag-select's button-down. It now returns `false` when
no rail target is under the pointer. The three affected tests
(`mouse_drag_select_copies`,
`a_chat_drag_with_a_terminal_open_never_paints_or_copies_the_terminal`,
`a_wrapped_link_opens_from_either_row`) pass.

## Results

```
cargo test -p rally-tui
test result: ok. 822 passed; 0 failed; 5 ignored; finished in 237.61s

cargo test --workspace --no-fail-fast
3853 passed, 1 failed (first run)

cargo test -p rally --test e2e
test result: ok. 9 passed; 0 failed; finished in 41.34s
```

The single failure in the first workspace run was
`run_stopped_by_a_signal_cancels_and_exits_at_once`, which asserts a signalled
run exits in under 1.9 s and took 4.73 s under full-suite load. It passes
standalone and as part of the whole `e2e` file, and it spawns the binary and
signals it — it touches no rail, click or tab code. Load contention, not this
change.

Run with `TMPDIR=/var/tmp/rally-tmp`.
