# Phase 38 — the rail separates environments from agent chats (feat/ocd-replace)

**Done.** The user's correction: "we need to separate between the env and the agents chats",
with herdr's rail as the reference — environments listed on their own at the top, a muted
`agents` heading, then the chats.

Before, a machine header and its chats were interleaved, so "where I am / where I could be" and
"what I can open" read as one undifferentiated list.

- `FleetRow` gained `Section(&'static str)` and `AgentMachine(usize)`; `fleet_rows()` now emits
  `environments` heading → one `Machine` row per environment → `agents` heading → per-machine
  `AgentMachine` label → that machine's `Chat` rows (machine sections with neither chats nor an
  error are skipped).
- New `selectable_rows()`: environments **and** chats are selectable; headings never are.
  `fleet_move`, `fleet_open`, `fleet_switch` and `sync_fleet_selection` use it, so the arrow keys
  walk both sections and `enter` on an environment row switches directly (the environment you are
  already on is a no-op that only closes the rail).
- `draw_fleet_rail()` draws section headings with a rule, `●` for the connected environment, `▾`
  for one you can switch to, `·` for one that did not answer, machine names indented above their
  chats, and `•` on the chat the app is currently on.
- Tests: `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all` asserts the
  full new row sequence; `arrows_move_between_chats_and_skip_machine_headers` became
  `arrows_move_through_environments_and_chats_and_skip_headings`; added
  `enter_on_an_environment_switches_to_it` and
  `enter_on_this_machine_environment_just_closes_the_rail`; added `select_chat` / `select_env`
  helpers so tests address rows by id/name instead of a positional index.
- Docs: `docs/ENVIRONMENTS.md` gained "The rail has two sections".

Tests run: `cargo test -p rally-tui --lib fleet` — **33 passed**, 0 failed. Verified live at
106x47 and 78x24: `environments` → `● this machine` / `▾ scraping`, then `agents` → each machine's
chats; switching to scraping repaints `● scraping` / `▾ laptop` with the sections intact.
- NOT committed/pushed — pending human validation.

**Done.** Verification of Phase 35/36 found four defects the tests did not cover. The worst one
was a trap: after `enter` moved the TUI to another machine, the picker had no row back, so the
only way out was restarting rally.

- **Switching back was impossible.** `fleet_hook()` filtered this machine's own device out of the
  snapshot (`own`), so the environment the TUI came from was never a peer. Now every device is
  asked, and `FleetSnapshot::local_id` carries the requesting device's id so
  `Fleet::is_current_env()` recognizes its own row and does not draw it twice — the rail still
  shows one header per machine before the switch, and the machine just left becomes a normal
  switch target after it. `switch_env_hook()` also fast-paths the local device straight to its
  `service.json` registration instead of tunnelling a loopback request through the relay.
  `apply_switch()` now refreshes the snapshot, so the group you came from has current chats.
- **Rail groups were polluted with subagent sessions.** The `chat.fleet` answer returned the
  machine's whole session list; scraping's 4 chats drew as 12+ rows. The responder now queries
  with `ParentFilter::Root` — in the query, not after the limit, because 47 of the newest 50 rows
  were children and a post-filter would have reported 3 chats for a machine with hundreds.
  `parse_fleet_machine()` filters again, so a peer on an older build stays readable.
- **Picker counts disagreed with the rail.** `open_env_picker()` counted `self.tabs.len()` (0 after
  a switch) while the rail counted the store; it now uses the same `local_chats()`.
- **Remote groups silently capped at 50.** The fleet request hardcoded `limit: Some(50)` against a
  500 ceiling; it now asks for the default (500). `DEFAULT_FLEET_LIMIT` documents it.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetSnapshot::local_id`, `is_current_env`,
`parse_fleet_machine`, `open_env_picker`, `clear_switched_state`, `apply_switch`),
`crates/rally-tui/src/app/fleet_tests.rs` (3 regression tests),
`crates/rally/src/commands/mod.rs` (`fleet_hook`, `switch_env_hook`),
`crates/rally-connect/src/chat.rs` (`ChatOp::Fleet` root filter + `DEFAULT_FLEET_LIMIT` +
`fleet_lists_only_root_sessions_and_the_limit_does_not_eat_them`), `docs/FLEET.md`.

Tests run:
- `cargo test -p rally-tui --lib fleet` — **31 passed**, 0 failed (incl.
  `the_machine_you_switched_away_from_stays_a_switch_target`,
  `a_remote_reply_lists_only_root_sessions`, `the_picker_counts_the_same_chats_the_rail_shows`).
- `cargo test -p rally-tui --lib` — **594 passed**, 0 failed, 5 ignored.
- `cargo test -p rally-connect --lib` — **67 passed**, 0 failed.
- Live, 106x47 and 78x24, both machines on the new binary (sha256 `f065fb55…`): rail
  `▾ this machine` + `▾ scraping`; picker `2 chats` / `scraping online · 4 chats`; `enter` on
  scraping → `▾ scraping` + `▾ laptop` (9 chats), picker offers `laptop online · 9 chats`; `enter`
  back → laptop's sessions in the rail and in `ctrl+x l`; no errors either way.
- NOT committed/pushed — pending human validation.
