# Phase 40 — switching environments adopts the target machine's directory (feat/fleet-session-dir)

**Done.** The user's report: after switching to `scraping`, `ctrl+x l` said "Could not load
sessions." The remote chat list existed (`GET /api/session` answered 200); the failure was the
scope: the switched client kept **this PC's** launch directory
(`/home/sohaib/work/personal/rally`) and asked the peer to resolve it
(`GET /api/location?location[directory]=…`), which does not exist there and answers
`404 LocationNotFoundError`. `ctrl+a` (all projects) worked, which confirmed the diagnosis.

- **Adopt a directory the target reported.** `App::switch_directory()` takes the folder of the
  chat being entered, else the machine's newest chat (its path came from the peer's own snapshot).
  `App::adopt_directory()` moves `opts.directory`, the client and the store to it and re-runs
  `sync_location()`, so a new chat, `ctrl+x l` and the catalogs all speak about a path that exists
  on the machine. A machine with no chats falls back to its own default location through the new
  `Client::location_default()` (`GET /api/location` with no directory). Switching back to this
  machine (`FleetSnapshot::local_id`) keeps the launch directory, which is local by definition.
- **Never fail the whole list for a missing dir.** `search_sessions()` now treats a failed
  `location_get()` as "no scope" and asks for the machine's sessions unscoped, instead of
  returning the error that rendered "Could not load sessions.".
- Tests: `switching_to_a_machine_adopts_a_directory_that_machine_reported` (fleet, asserts
  `opts`/client/store move to `/srv/app`) and
  `a_missing_directory_in_the_scope_lists_all_sessions` (catch-up, asserts the
  rows render, the message is gone, and the request carries no `project=`/`directory=`).

Files: `crates/rally-tui/src/app/fleet.rs` (`switch_directory`, `adopt_directory`,
`is_local_machine`, `apply_switch`), `crates/rally-tui/src/app/session_list.rs`
(`search_sessions`), `crates/rally-tui/src/api/mod.rs` (`location_default`),
`crates/rally-tui/src/app/fleet_tests.rs`, `crates/rally-tui/src/app/catchup227_tests.rs`,
`docs/ENVIRONMENTS.md`, `docs/FLEET.md`.

Tests run:
- `cargo test -p rally-tui --lib` — **598 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast`: all other targets passed; 3 known pre-existing failures
  (`-p rally --bin rally` stale wizard golden, `-p rally-codemode --test stdlib_number` and
  `--test upstream_replay` libm ULP/Date differences) — unrelated to this phase.
- NOT committed/pushed — pending human validation.
