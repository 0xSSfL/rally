# Phase 104 — One fleet-wide tab list

`plan/control-plane/multi-env-tabs.md`, M7. Branch `feat/cross-env-tabs`.

## What was done

**M7a — the model.** `App::tabs` is now one fleet-wide `Vec<Tab>` (`Tab { host, id }`)
instead of a list swapped per focused machine:

- `Fleet::Workspace`, `Fleet::workspaces`, `save_workspace` and `restore_workspace` are
  deleted. `Fleet::last_open: HashMap<HostKey, String>` remembers each machine's open
  chat (`remember_open` / `restore_open_for`), and `Fleet::restore_open` is
  `Option<(HostKey, String)>` so only the machine it names can consume it.
- `enter_host_with` no longer touches `tabs` or `closed_tabs`. It stashes the leaving
  prompt into `drafts[(host, id)]`, remembers the leaving chat, calls `focus_host`,
  then reopens the target's remembered chat if its store has it, parks it for the
  arriving session list if not, else routes Home.
- `adopt_switched_sessions` prunes only the focused host's tabs
  (`retain(|t| t.host.key() != key || here(&t.id))`); the session-delete path in
  `input.rs` is scoped the same way.
- `set_tabs` replaces only the focused machine's slice in place. `tab_ids()` returns
  the full list, `focused_tab_ids()` the filtered one. `close_tab_on(host, id)`
  shares one implementation with `close_tab(id)`, and a closed route falls back to a
  neighbour on any host, else Home.
- Persistence: `load_tabs` merges every `hosts` slot (plus the legacy `cwd`
  fallback) into one list, deduped by `(host, id)`; `save_tabs` writes each host's
  slice for `tabs ∪ {focused}` and leaves other slots alone; `global` stays one list.

**M7b — rendering and interaction.** The shared list is now usable:

- The strip and the vertical rail match the active tab by `(host key, id)` through
  `App::active_tab_index`, not by id alone; the rail's selection and scroll use it.
- `tab_title` / `tab_detail` resolve through the tab's own store
  (`store_for(&tab.host)`); `tab_label` renders `{machine} · {title}` for a foreign
  tab and the plain title for the focused machine's, and both renderers use it.
- `tab_hits` is `Vec<(Rect, Option<Tab>)>`: a select navigates to that tab's
  host+id, a middle click closes it with `close_tab_on` on its host. `None` remains
  for the "+" slot; the compact rail's search row keeps a `__search__` sentinel tab so
  its click still opens the session list.
- `session.tab.next`/`previous` find the routed tab by `(host, id)` in the full list
  and wrap across machines, focusing the chosen tab's host; `session.tab.select.N`
  already indexed the full list and navigates with its host; `session.tab.close`
  stays on the focused host.
- The fleet rail's chat hit entries carry a `Tab` for the row's host
  (`fleet_host(machine)`), which now resolves the connected group to the focused host.

## Files changed

- `crates/rally-tui/src/app/fleet.rs` — workspace machinery removed; `last_open`;
  host-addressed `restore_open`; `enter_host_with`; focused-only adopt/prune;
  host-aware rail chat hits.
- `crates/rally-tui/src/app/mod.rs` — fleet-wide `load_tabs`/`save_tabs`; `set_tabs`,
  `tab_ids`, `focused_tab_ids`, `close_tab_on`; `tab_hits` type.
- `crates/rally-tui/src/app/tabs.rs` — `(host, id)` active matching, per-tab store
  resolution and labels, `Tab`-carrying hits, host-aware click handling.
- `crates/rally-tui/src/app/commands.rs` — tab cycle over the full list.
- `crates/rally-tui/src/app/input.rs` — session delete prunes only the focused tab.
- `crates/rally-tui/src/app/fleet_tests.rs`, `host_tests.rs` — M4/M5/M6 re-pins and
  the M7/M7b tests.
- `crates/rally-tui/src/app/tests.rs` — the shared fixture clears the real tab list
  loaded at construction.
- `plan/control-plane/multi-env-tabs.md` — status corrected, M7 row, §6 final shape.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1`

- M7a: 900 passed, 0 failed, 5 ignored.
- M7b (final): 904 passed, 0 failed, 5 ignored.

New tests:

- `entering_a_machine_leaves_the_tab_lists_untouched`
- `a_session_list_prunes_only_its_machines_tabs`
- `closing_a_foreign_tab_falls_back_to_a_neighbour_anywhere`
- `two_machines_tabs_survive_a_save_and_reload` (re-pinned), `old_saved_tab_slots_still_load`
- `a_foreign_tabs_title_comes_from_its_own_store`
- `the_active_tab_is_matched_by_machine_and_id`
- `clicking_a_foreign_tab_opens_it_on_its_machine`
- `the_tab_cycle_crosses_machines_and_follows_the_tab`

Re-pinned M4/M5/M6 tests keep their property: work's tab, draft and scroll survive a
peer open; each machine's view stays separate; a restored tab the server dropped is
removed; a chat is never routed before its list confirms it; no blank memory entry.

## Revert checks

Both were run and both behaved as required:

- M7a: restoring the old swap in `enter_host_with` made
  `entering_a_machine_leaves_the_tab_lists_untouched` fail
  (`left: [] right: [Tab { host: .., id: "ses_work" }]`); removing it passed.
- M7b: id-only matching made `the_active_tab_is_matched_by_machine_and_id` fail
  (`left: Some(0) right: Some(1)` on the peer); restoring the host check passed.

No live fleet proof was run in this round.

## Follow-ups

- `program_status` is still focused-only.
- `tcache` is still keyed by bare session id.
- `previous_route`, `panel` and `diff` are still global, not per machine.
- Tab animations/pulses are keyed by bare id, so the same id on two machines shares
  them (cosmetic; the status itself still reads the focused store).
