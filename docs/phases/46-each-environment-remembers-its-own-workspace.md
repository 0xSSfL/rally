# Phase 46 — each environment remembers its own workspace, and `alt+N` jumps to its chats (feat/fleet-session-dir)

**Done.** Two reports, in this order because the second builds on the first.

- **Per-environment workspace.** Switching environments called `clear_switched_state()`, which
  wiped the tabs, the open chat, the scroll positions and the drafts — correct in that none of it
  belongs to the new server, but it meant switching back landed on an empty Home and lost an unsent
  draft. `Fleet` now keeps `workspaces: HashMap<String, Workspace>`, keyed by the environment name
  `apply_switch` stores in `fleet.env` (`workspace_key`). `Workspace` holds `tabs`, `closed_tabs`,
  `open`, `scroll` and `drafts`. `save_workspace()` runs before the label moves and also copies
  `editor.info()` into `drafts`, because `navigate` is the only thing that normally does that, so a
  draft typed and never sent would otherwise be the one thing a switch loses. `restore_workspace()`
  runs after the wipe. A workspace equal to `Workspace::default()` is removed rather than stored, so
  a machine visited once keeps no blank entry. This is in memory only — nothing is written to disk.
- **A stale id is never routed.** The post-switch session list is fetched asynchronously, so at
  restore time the new server's store is empty. The open chat is therefore only *remembered* in
  `Fleet::restore_open` and entered by `adopt_switched_sessions` once the ids can be checked against
  that server's store; a tab, view or draft whose id the server no longer has is dropped. A
  snapshot is only ever restored for the environment it was saved from.
- **`alt+1…9` jumps to the Nth active chat on any machine.** `fleet_jump(n)` numbers the rail's
  chat rows in draw order — exactly what a reader counts looking at the rail — and opens that chat.
  A local chat opens as a session; a remote one runs `apply_switch` and enters the chat once its
  machine's list arrives (through `restore_open`). Anything it cannot do is a toast, never a silent
  no-op and never a route to another server's id: no fleet source, a number past the list,
  `tabs.fleet` off, or a remote machine with no switch path.
- **`alt+N`, not `ctrl+N`.** `ctrl+1…9` are already `session.tab.select.N`, and the rail needs tabs
  on, so a second `ctrl+N` family would shadow the tabs in the only configuration that can show the
  rail. `alt+N` is free. The nine ids are synthesized in `input.rs` like the tab-select family, so
  they need no registry of their own.
- `keymap::DEFINITIONS` grew by nine to **259**; both count guards
  (`keymap::tests::matching`, `app::prefix_tests::the_count_guard_matches_the_table`) were updated
  to the real number and `is_dispatchable` learned `fleet.jump.`.

Files: `crates/rally-tui/src/app/fleet.rs` (`Workspace`, `Fleet::workspaces`,
`Fleet::restore_open`, `workspace_key`, `App::save_workspace`, `App::restore_workspace`,
`App::current_env_key`, `App::fleet_jump`, `apply_switch`, `adopt_switched_sessions`),
`crates/rally-tui/src/app/commands.rs` (`fleet.jump.N` dispatch),
`crates/rally-tui/src/app/input.rs` (synthesized ids), `crates/rally-tui/src/keymap/defs.rs`,
`crates/rally-tui/src/keymap/mod.rs`, `crates/rally-tui/src/app/prefix_tests.rs`,
`crates/rally-tui/src/app/fleet_tests.rs`, `docs/KEYMAP.md`.

Tests added, all in `crates/rally-tui/src/app/fleet_tests.rs`:
- Workspace: `switching_away_and_back_restores_tabs_the_open_chat_scroll_and_drafts`,
  `two_environments_keep_separate_workspaces`,
  `a_restored_tab_that_no_longer_exists_on_the_server_is_dropped`,
  `the_open_chat_is_only_entered_once_the_server_confirms_it`,
  `an_empty_workspace_is_not_remembered`, `a_draft_typed_but_never_sent_survives_a_switch`.
- Jumps: `alt_n_jumps_to_the_nth_active_chat_across_machines`,
  `alt_n_past_the_list_is_a_toast_not_a_crash`, `alt_n_says_so_when_the_fleet_rail_is_off`,
  `alt_n_to_an_unreachable_machine_says_so_and_does_not_switch`,
  `the_jump_keys_are_alt_digits_so_they_never_shadow_local_tabs`.
- `the_rail_gate_is_exactly_sidebar_plus_content_width`, which pins the documented 74-column gate
  to the two constants `fleet_rail()` adds up, so changing either fails a test rather than making
  `docs/ENVIRONMENTS.md` quietly wrong.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target-fleet`):
- `cargo test -p rally-tui --lib -- fleet` — **51 passed**, 0 failed.
- `cargo test -p rally-tui --lib` — **633 passed**, 0 failed, 5 ignored.
- NOT committed/pushed — pending human validation.
