# Phase 98 — a session names its machine, and each machine keeps its own view

Groundwork for multi-environment tabs (`plan/control-plane/multi-env-tabs.md`, M1–M3).
Nothing user-visible changes; the whole existing suite must stay green.

## What was done

The TUI's model could only ever hold one machine: `Route::Session(id)` had no machine in it,
`App::client` was one shared connection, `App::store` one store, and the event stream was spawnable
only once, from `lib.rs`. These three steps make more than one machine expressible without changing
what the user sees.

- **M1 — a machine-scoped address.** `crate::api::Host { id: Option<String>, name }` plus
  `HostKey` (the id alone, so a renamed machine keeps one map entry). `Route::Session(Host, String)`.
  `App::clients: HashMap<HostKey, Client>` holds one pinned client per machine; `App::client` stays
  the field every `self.client` call site reads, and is reassigned from that map on a focus change —
  the call sites did not move, only the resolution. `App::session_route(id)` binds the focused host
  for the local construction sites. `apply_switch` now focuses the target machine (minting its
  client once) instead of moving the shared connection, while keeping `save_workspace` →
  `clear_switched_state` → `restore_workspace` exactly as before.
- **M2 — a store per machine.** `App::stores: HashMap<HostKey, Store>` holds every machine except
  the focused one; `App::store` is the focused one. `App::focus_host` swaps the outgoing store into
  the map and takes the incoming one out, so there is exactly one copy per machine and a machine you
  leave keeps its transcripts. A machine never visited gets an empty `Store::new(dir)`.
- **M3 — events tagged with their machine.** `SseMsg::Event { host: HostKey, event }`; `sse::run`
  takes the `HostKey` it serves; `App::on_event(host, ev)` routes to the focused path when `host`
  is focused and to `on_background_event` otherwise, which applies the event to that machine's
  store only (no toast, no navigation, no effects — those issue reads through the focused client).
- **§4a — a directory per machine.** `App::host_dirs: HashMap<HostKey, String>`; `focus_host` moves
  the target's directory into `opts.directory` and `adopt_directory` records it back, so
  `location_dir()` and the ~21 direct `opts.directory` reads resolve through the focused host rather
  than a single global cwd.
- **The stream seam (§3).** `TuiOptions::spawn_stream: Option<SpawnStream>` (a newtype with a manual
  `Debug`, like `SwitchHook`). `lib.rs` supplies it, closing over its own `stx`, and starts the
  launching machine's stream itself with the managed-service reconnect hook.

## Files changed

- `crates/rally-tui/src/api/mod.rs` — `Host`, `HostKey`.
- `crates/rally-tui/src/api/sse.rs` — `SseMsg::Event { host, event }`, `run`/`run_with_idle`/`connect` take a `HostKey`.
- `crates/rally-tui/src/app/mod.rs` — `Route::Session(Host, String)`; `clients`/`stores`/`host`/`host_dirs`/`streams` fields; `SpawnStream`; `session_route`, `route_host`, `store_for`, `ensure_stream`, `focus_host`, `on_background_event`.
- `crates/rally-tui/src/app/fleet.rs` — `apply_switch` focuses a host; `fleet_host`, `adopt_directory` records the host's dir; `session_route` at the local open sites.
- `crates/rally-tui/src/lib.rs` — supplies `spawn_stream`, starts the launching machine's stream.
- `crates/rally-tui/src/app/{commands,composer,input,tabs,workspace,factory,session_list,view,usage,location,perf}.rs` — mechanical `Route::Session` / `on_event` call-site updates.
- `crates/rally-tui/src/app/host_tests.rs` — new: six tests for M1/M2/M3.
- `crates/rally/src/commands/mod.rs` — `spawn_stream: None` in the `TuiOptions` literal.

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui` — **865 passed, 0 failed, 5 ignored**
  (`--test-threads=1`, EXIT=0). Run in parallel the same suite reports two reds, both wall-clock
  render budgets (`perf_frame_cost_independent_of_transcript_length`,
  `transcript_spinner_animates_without_rebuilding_cached_rows`); each passes in isolation and under
  serial execution, so they are contention, not behaviour.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — 3996 passed, 11 failed across
  229 suites. None of the failures are in code this branch touches: `rally-core` local-provider
  tests (5), `rally-backend` browser grant (1), `rally-codemode` timeout (1), `rally` e2e signal
  timing (1), plus the same TUI render budgets. Each was re-run in isolation and passed; the
  `rally-core` one passes in isolation on unmodified `main` too. They are suite-parallelism flakes.
