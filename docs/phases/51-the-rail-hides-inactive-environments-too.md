# Phase 51 — the rail hides inactive environments too, not only inactive chats (fix/fleet-live-rail)

**Done.** One report: "in the left panel we don't need to see the inactive env and also the
inactive chats." Phase 48 had already made the *chat* half live-only; the *environment* half was
still unconditional, so a machine that was offline or too old kept a row in the `environments`
section — a switch target you cannot switch to.

- **An environment is active only when it answers.** `MachineGroup::is_active` is
  `machine.online && machine.error.is_none()`. Both fields must be happy: the binary's fleet hook
  derives `online` from the relay's `last_seen` and then rebuilds every machine with
  `online: error.is_none()`, and a peer that answers comes back through `parse_fleet_machine` with
  `online: true, error: None`, so in practice they agree. Requiring both keeps a hand-built or
  future snapshot honest rather than trusting one field to stand for the other.
- **The connected environment cannot be filtered out, and needs no special case.**
  `App::current_env_group` builds it with `online: true, error: None`, because you are in it and it
  is by definition a place you can be. It is also first in `fleet_groups_from`, so it survives even
  when every snapshot machine is inactive.
- **Both sections read the same predicate.** `App::fleet_groups` filters groups with
  `MachineGroup::is_active`; `fleet_rows` filters its own view with the same call. They cannot
  disagree about which environments exist.
- **The filter is in `fleet_groups`, never in `fleet_groups_from`.** The latter feeds
  `remote_alerts`, which diffs consecutive snapshots; filtering it there would swallow a completion
  from a machine that has since gone offline — exactly the alert the user wants. Pinned by
  `a_remote_completion_still_alerts_when_its_machine_is_filtered_from_the_rail`, which asserts the
  alert still fires and still names `scraping` after that machine is filtered out of the rail.
- **Rows are never renumbered.** `fleet_rows` filters to a `shown: Vec<(usize, &MachineGroup)>` but
  pushes the *original* index into `Machine(g)` / `AgentMachine(g)` / `Chat(g, c)`, so every row
  still addresses the slice the caller passed in.
- **A shrinking rail no longer scrolls past its end.** `fleet.scroll` is a raw row offset; when
  machines dropped off, the offset could exceed the new length and draw an empty panel below the
  headings. `draw_fleet_rail` now clamps it to `rows.len() - visible`. Covered by
  `a_scrolled_rail_that_shrinks_pulls_its_offset_back_into_view`.
- **`alt+N` renumbers for free**: `fleet_jump` re-derives `chat_rows(&fleet_rows(&self.fleet_groups()))`
  on every call. Covered by `alt_n_renumbers_after_an_environment_drops_off`.
- **The reason is not lost.** `ctrl+x e` still lists every device with its status, including
  `offline` / `too old` — the picker is the switching surface, the rail is the live board.

Ported by hand onto `main` rather than merged: `main`'s #32 and this branch are parallel rewrites
of `fleet.rs`, so the branch's three features (`MachineGroup::is_active`, the environment filter,
the scroll clamp) were applied to `main`'s file, keeping its `is_turn_running` helper and #32's
tests.

Files changed:

- `crates/rally-tui/src/app/fleet.rs` — `MachineGroup::is_active`, the filter in `fleet_groups`
  and `fleet_rows`, `FLEET_EMPTY_HINT` as a named constant, and the scroll clamp in
  `draw_fleet_rail`.
- `crates/rally-tui/src/app/fleet_tests.rs` — 15 new tests, 2 renamed (none deleted):
  `a_finished_read_local_chat_with_a_tab_open_is_not_on_the_rail`, `a_busy_local_chat_is_on_the_rail`,
  `a_just_finished_unread_local_chat_is_on_the_rail_exactly_once`,
  `a_local_chat_waiting_on_attention_is_on_the_rail`,
  `an_empty_rail_keeps_its_environments_and_one_muted_hint_that_cannot_be_selected`,
  `an_inactive_environment_gets_no_row_and_no_agent_group`,
  `an_active_environment_with_a_live_chat_keeps_both_rows`,
  `the_connected_environment_is_shown_even_if_its_snapshot_entry_is_unhappy`,
  `with_every_machine_inactive_the_rail_has_no_headings_and_one_hint`,
  `every_environment_stays_listed_when_nothing_is_live` (renamed),
  `the_picker_shows_a_failed_machine_but_the_rail_does_not` (renamed),
  `a_selection_on_a_machine_that_goes_away_clamps_instead_of_panicking`,
  `a_scrolled_rail_that_shrinks_pulls_its_offset_back_into_view`,
  `alt_n_renumbers_after_an_environment_drops_off`,
  `a_remote_completion_still_alerts_when_its_machine_is_filtered_from_the_rail`.
- `docs/FLEET.md` — the rail is the live board: a chat that finished and was read leaves it, so
  does a machine that is offline or too old; both stay reachable through `ctrl+x e`, and hiding a
  machine renumbers `alt+1…9`.

Tests run:

- `cargo test -p rally-tui --lib fleet` — **71 passed, 0 failed, 0 ignored**.
- `cargo check -p rally-tui --all-targets` — clean.

Nothing committed, pushed, or opened — pending human validation.
