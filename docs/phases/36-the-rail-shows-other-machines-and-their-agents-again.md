# Phase 36 — the rail shows other machines and their agents again (feat/ocd-replace)

**Done.** The user's correction: "normally if i'm in the local machine my pc i can see the other
machines agents and i can switch to them". The single-group rail from Phase 35 was wrong; the
picker and the other Phase 35 choices stay.

- `crates/rally-tui/src/app/fleet.rs`: `fleet_groups()` again delegates to
  `fleet_groups_from(self.fleet.snapshot.as_ref())` — the local/current group first (named from
  `fleet.env`, falling back to `LOCAL_MACHINE`), then every machine in the snapshot with its
  chats. `enter` on a remote rail chat still goes through `fleet_switch()` → `apply_switch()`
  (no read-only dialog forced ahead of the picker; the read-only summary remains only as the
  no-hook/`Ok(None)` fallback). `ctrl+x e` still opens the centered picker; no `+ New session`
  row; rail width constants and the picker are untouched. Only stale doc comments were updated.
- `crates/rally-tui/src/app/fleet_tests.rs`: renamed/expanded
  `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all`, restored the
  merged-group assertions in the failed-machine, attention-dot, arrow-navigation and painting
  tests, and added `enter_on_a_remote_rail_chat_switches_through_fleet_switch`. The 92-column and
  70-column width tests are unchanged.
- Docs: `docs/ENVIRONMENTS.md`, `docs/FLEET.md`, `docs/KEYMAP.md` now say the rail shows the
  connected environment plus the other machines' agents/chats and that `ctrl+x e` opens the
  picker. The stale 86-column/42-wide text was corrected to the current 74-column gate.
- Tests run: `CARGO_TARGET_DIR=/home/souaib/.cache/rally-target TMPDIR=/var/tmp/rally-tmp cargo
  test -p rally-tui --lib fleet` — 22 passed, 0 failed, 0 ignored (568 filtered out).
- `cargo check -p rally-tui` — clean. `cargo check -p rally-tui -p rally` did **not** complete:
  it fails in `rally-connect` (`E0433` `Value::json!` in `crates/rally-connect/src/http.rs` at the
  time of the run), which is the separate remote-switching-transport work being done elsewhere.
  That crate was not touched here.
- NOT committed/pushed — pending human validation.
