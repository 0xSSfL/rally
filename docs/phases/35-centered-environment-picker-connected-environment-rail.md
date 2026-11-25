# Phase 35 — Centered environment picker, connected-environment rail (feat/ocd-replace)

**Done.** The user's correction: "`ctrl+x e` shouldn't switch to the left panel — it should open
a picker in the middle"; "the left panel shows the connected env that you are in, that's it";
"we don't need to see the new session".

- `crates/rally-tui/src/app/fleet.rs`: `open_env_picker()` builds a **centered** `Select
  environment` dialog (`Body::Select`, `centered = true`) with one row per machine — the connected
  environment first, then every machine in `fleet.snapshot`, each with status (`current`,
  `online`, `offline`, the error reason) and chat count. `j`/`k` are hidden key actions handled in
  `app/input.rs`, so arrows/`j`/`k` move, `enter` submits and `esc` dismisses without touching any
  other picker's bindings. `env_picker_select()` reuses `apply_switch` (now `pub(super)`), so
  `Ok(None)`/`Err` keep their read-only-summary/toast behavior.
- `crates/rally-tui/src/app/commands.rs`: the `fleet.focus` handler no longer toggles
  `fleet.focus` — it calls `open_env_picker()` (still gated by `fleet_rail()`, so the 86-column
  rule from Phase 33 holds). No key or command was removed.
- `crates/rally-tui/src/app/fleet.rs`: `fleet_groups()` now returns only `current_env_group()` —
  the left rail is one header naming the connected environment (the `fleet.env` name) followed by
  that environment's open chats. `fleet_groups_from(snapshot)` still merges for the refresh's
  transition alerts. `FleetRow::NewChat` and its draw arm/`tab_hits` entry are gone: no
  `+ New session` row (new chats stay available via `session.new` / the palette). Chat rows keep
  their `tab_hits`.
- `crates/rally-tui/src/keymap/defs.rs`: `fleet.focus` description is now "Open the environment
  picker".
- `crates/rally-tui/src/app/fleet_tests.rs`: rewrote the rail/merge tests for the single-group
  rail, added picker navigation, switching, `esc`, local-row and width-gate tests.
- Docs: `docs/KEYMAP.md`, `docs/ENVIRONMENTS.md`, `docs/FLEET.md` now describe the always-on
  connected-environment rail, the centered picker, and the removal of the `+ New session` row.
- Tests: `cargo test -p rally-tui --lib fleet` — 21 passed, 0 failed (was 17).
- `cargo check -p rally-tui -p rally` — clean (pre-existing warnings only).
- NOT committed/pushed — pending human validation.
