# Phase 61 — a remote rail row opens on one click

Phase D of `plan/control-plane/README.md`. The complaint that started it, verbatim: *"why i can't click
on it and see it directly i need to switch the env to scraping that i see it's ilogic"*.

The rail registered a click target only when `chat.machine.is_none()`, so local chats were clickable and
remote chats were not. Opening a remote chat meant switching to its environment by keyboard and then
finding the chat again.

## What changed

The draw pass now records every row the cursor can land on:

```rust
let mut pos_of_row = vec![None; rows.len()];
for (pos, &row) in selectable.iter().enumerate() { pos_of_row[row] = Some(pos); }
```

and, inside the same loop that paints each row at `y`, pushes `(Rect::new(area.x, y, w, 1), pos)` when
that row has a position. Two consequences worth stating:

- **The rect and the index cannot drift.** The `usize` is a position in `selectable_rows`, which is what
  `fleet_switch` reads (`selectable.get(self.fleet.selected)`), and the rect is the row the loop just
  painted. A click on row N therefore names the chat drawn on row N — pinned by a test that asserts this
  for several rows with headings above them, because an off-by-one here opens the neighbouring chat.
- **A row that is not selectable gets no target.** Headings, meta lines and the empty-state hint have
  `None` and register nothing; a row scrolled out of the window is never reached.

Dispatch goes through `fleet_switch()`, which is exactly what `enter` does — it switches the environment
*and* opens the chat in one action. It never constructs `Route::Session(id)` from a remote row: that id
belongs to another server, so opening it locally would show the wrong session or nothing. `tab_hits` is
still consulted first, so a local row keeps its exact previous path.

The press is swallowed and the action happens on release, like a tab, so a press on the rail does not
also start a transcript selection underneath it.

## Tests

`cargo test -p rally-tui` — **714 passed, 0 failed, 5 ignored** in the run that was not competing with
other builds. Five new tests in `fleet_tests.rs`:

- `clicking_a_remote_rail_chat_switches_to_its_machine_and_opens_it` — **fails with the registration
  removed.**
- `clicking_a_remote_rail_chat_never_routes_to_the_foreign_session_id` — **fails with the registration
  removed.**
- `a_click_on_a_rail_row_names_the_chat_drawn_on_it` — the off-by-one guard; **fails with the
  registration removed.**
- `clicking_a_local_rail_chat_still_opens_it`.
- `a_rail_row_that_cannot_be_selected_gets_no_hit_target`.

Each of the three was checked by deleting the `fleet_hits` push, watching it fail, and restoring.
`app::perf::perf_frame_cost_independent_of_transcript_length` failed in two full-suite runs on a machine
at load 25–44 with concurrent builds; it passes alone (31 ms against a 40 ms budget) and `perf.rs` is not
touched by this phase.

## Files changed

- `crates/rally-tui/src/app/fleet.rs` — the position table and the hit registration.
- `crates/rally-tui/src/app/mod.rs` — `fleet_hits`.
- `crates/rally-tui/src/app/tabs.rs` — clear per frame, dispatch a rail click through `fleet_switch`.
- `crates/rally-tui/src/app/fleet_tests.rs` — five tests.

## Not done, and why

- **No change to the rail's appearance.** Click targets only. The rail is the user's own work.
