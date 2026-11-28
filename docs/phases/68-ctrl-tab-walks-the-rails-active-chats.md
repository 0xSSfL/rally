# Phase 68 — ctrl+tab walks the rail's active chats

**Done.** One report: "fix the alt+1 etc to switch between the active chats in the left panel, we
need to make it ctrl+tab."

## The bug was two different lists wearing one name

- `session.tab.next` / `session.tab.previous` — on `ctrl+tab` / `ctrl+shift+tab` — walked `self.tabs`:
  the sessions opened as tabs on this machine.
- The left panel drew `fleet_groups()`: every **active** chat, local and remote, in `fleet_rows()`
  order.

So `ctrl+tab` and the panel disagreed, and a chat on another machine could not be reached by the key
at all. This is a behaviour change, not a rebind.

## What changed

- **`App::fleet_cycle(delta)`** walks the rail's chat rows with wrap-around in both directions. The
  current position is the open session matched against the chat rows — the same match
  `sync_fleet_selection` uses to keep the cursor on it. A session that is not on the rail (Home, or a
  chat that finished and was read) has no position to move from, so forward starts at the first chat
  and backward at the last. Toasts when the rail is off or has no chats.
- **`fleet_jump` and `fleet_cycle` now share two helpers**, so they cannot drift: `rail_chats()`
  answers "the rail's chat rows, in draw order" and `open_rail_chat()` answers "what opening a chat
  means" — local navigates, remote goes through `apply_switch`, and a missing `switch_env` hook toasts
  instead of pretending it moved.
- **The bindings:** `fleet.next` = `ctrl+tab`, `fleet.previous` = `ctrl+shift+tab`. All nine
  `fleet.jump.1…9` definitions are **deleted**, so `alt+1` resolves to nothing.
- **`session.tab.next` / `session.tab.previous` are now `none`.** This is the trade-off and it is
  stated at the binding: cycling open tabs has no keystroke any more. Tabs stay reachable by number
  (`ctrl+1…9`, `<leader>1…9`) and both commands stay in the palette.
- **`fleet_jump` survives** as a command with no key — callable and tested — so the numbering keeps
  one owner and a number can still name a chat programmatically.
- `DEFINITIONS` length **259 → 252** (−9, +2), asserted in `keymap/mod.rs` and `prefix_tests.rs`.

Files changed:

- `crates/rally-tui/src/app/fleet.rs` — `rail_chats`, `open_rail_chat`, `fleet_cycle`, and
  `fleet_jump` rewritten onto the shared helpers.
- `crates/rally-tui/src/keymap/defs.rs` — the two new definitions, the nine deletions, the `none`s,
  and the comment that now records the trade-off instead of the dead `alt+N` rationale.
- `crates/rally-tui/src/keymap/mod.rs` — the count assertion and the `shortcut_all` expectations.
- `crates/rally-tui/src/app/commands.rs` — `fleet.next` / `fleet.previous` arms; the `fleet.jump.`
  arm stays, commented as having no key.
- `crates/rally-tui/src/app/input.rs` — **`fleet.next` / `fleet.previous` added to `GLOBAL`.** This
  file was outside the brief's file list and the subagent flagged it: `GLOBAL` is the list of ids
  offered to the keymap, so without this the bindings would be dead on arrival. The same change
  removes the `fleet.jump.{i}` id synthesis loop and one dispatch arm that was byte-identical to the
  fallback below it, so no behaviour changes.
- `crates/rally-tui/src/app/fleet_tests.rs` — `the_jump_keys_are_alt_digits…` became
  `ctrl_tab_cycles_the_rail_and_alt_digits_are_gone`; 6 new tests; the five surviving jump tests
  renamed to `fleet_jump_*` because they exercise a command that still exists.
- `crates/rally-tui/src/app/prefix_tests.rs` — `fleet.jump.` dropped from `is_dispatchable`, count
  guard updated.
- `docs/KEYMAP.md`, `docs/FLEET.md` — both claimed `alt+1…9`; both corrected.

Tests run:

- `cargo test -p rally-tui --lib` — **749 passed, 0 failed, 5 ignored**.
- Load-bearing: restoring `ctrl+tab` on `session.tab.next` (and `fleet.next` to `none`) fails 5 of
  the 6 new cycle tests, including `ctrl_tab_walks_the_rail_chats_in_order_and_wraps`. The single-chat
  test still passes, correctly — one chat is its own next in either list.
- **The fixture inverts the lists on purpose:** `tabs = [c, b, a]` against the rail's `a, b, c`. A key
  that still followed the tab list cannot pass the cycle test by accident.
