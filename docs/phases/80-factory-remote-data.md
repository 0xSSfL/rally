# Phase 80 — Factory floor F4: remote data path

F4's data half, implemented on `feat/factory-remote-data` (worktree `wt/factory-remote-data`,
based on `d13b065`). No view, route, server, backend or transport files were touched; nothing was
committed, pushed or PR'd.

## What was built

A read-only per-machine factory-snapshot gatherer in `crates/rally-tui/src/app/fleet.rs`, beside
the existing fleet gather/hook. It lets a later phase put Connect devices on the Factory floor.

- **Wire/result types reuse the landed types.** `RemoteFactoryRow::{Task, Claim}` wraps
  `crate::api::types::{FactoryTask, FactoryClaim}` with a `machine` provenance string, and
  `RemoteFactoryMachine` carries the existing `RemoteMachine` (id/name/online/error) plus a
  `RemoteFactoryStatus` (`Ok` / `TooOld` / `Offline` / `Failed`) and that machine's tasks and
  claims. No factory wire type is redefined and no credential, config, `authToken`, turn-offer or
  key field is added.
- **Async gather, same proxy path.** `App::gather_remote_factory()` walks the current
  `FleetSnapshot`: this machine first (`this machine`), then every other machine that is online
  and error-free. Offline/error machines are emitted as `Offline` rows without a request. For
  every machine it calls the injected `SwitchHook::resolve(&RemoteMachine)` — the seam the binary's
  `switch_env_hook` implements with `rally_connect::http::start` (the cached loopback relay proxy
  that forwards `/api/rally/*`). The method is a pure `Fn`, so resolving for a read never moves
  `App::client` or records an environment switch. A short-lived `Client` built on that endpoint
  calls the landed `Client::factory_snapshot()` (`GET /api/rally/factory/snapshot`) and is dropped;
  no second transport, no chat op, no control action, no write, no credentials handled. All reads
  run concurrently (`join_all`); one peer's failure never blanks the rest.
- **Failure classification.** A typed `ApiError` with status `404`/`501` is `TooOld` (older peer,
  with a view-facing "too old — upgrade rally there" message), never an empty floor or a crash.
  Transport/timeout/DNS/connection errors — including reqwest's top-level "error sending request
  for url" with the real cause in the source chain — are `Offline`, never `empty`. Any other
  failure is `Failed` with a short, redacted reason. A malformed reply is `Failed`, not empty.
- **Defensive redaction.** Every rendered string field of every `FactoryTask`/`FactoryClaim` is
  passed through `redact_factory_text` on the client as well as on the server: markers cover
  token/api key/secret/password/credential/bearer/private key (including hyphens), `authToken`
  and turn-offer material. A peer that skipped the server-side redaction cannot turn the floor
  into a config or credential viewer.
- **Pure helpers for tests (no network).** `parse_factory_machine(machine, reply)` maps one
  machine plus one JSON reply; `combine_remote_factory(fleet, local_reply, replies)` maps a fleet
  snapshot plus a reply per machine id; `factory_failure(e)` classifies an error;
  `redact_factory_text(s)` redacts a string. A machine with no reply is `Offline`, not empty.

## Exact shape of the combined result (for the F2/F4 view agent)

`crate::app::fleet` (re-exported from `rally_tui`):

```rust
pub enum RemoteFactoryStatus { Ok, TooOld, Offline, Failed(String) }
// .label() -> "ok" | "too old" | "offline" | "failed"
// .message() -> "" | "too old — upgrade rally there" | "offline" | <redacted reason>

pub enum RemoteFactoryRow {
    Task  { machine: String, task: crate::api::types::FactoryTask },
    Claim { machine: String, claim: crate::api::types::FactoryClaim },
}
impl RemoteFactoryRow { pub fn machine(&self) -> &str }

pub struct RemoteFactoryMachine {
    pub machine: crate::app::fleet::RemoteMachine, // id / name / online / error
    pub status: RemoteFactoryStatus,
    pub tasks: Vec<FactoryTask>,                    // already redacted
    pub claims: Vec<FactoryClaim>,                  // already redacted
}

pub struct RemoteFactorySnapshot {
    pub machines: Vec<RemoteFactoryMachine>,        // local first, then fleet order
}
impl RemoteFactorySnapshot {
    pub fn tasks(&self) -> Vec<RemoteFactoryRow>;   // flattened, with provenance
    pub fn claims(&self) -> Vec<RemoteFactoryRow>;
    pub fn problems(&self) -> Vec<&RemoteFactoryMachine>; // status != Ok
}
```

`machine` provenance is `LOCAL_MACHINE` (`"this machine"`) for the local entry and the relay
device name for a peer. `App::gather_remote_factory()` returns
`BoxFuture<'static, anyhow::Result<RemoteFactorySnapshot>>`; use `App::spawn` as `factory.rs` does
for its local read. The whole gather fails only when there is no `switch_env` hook at all (no proxy
seam); per-machine failures are statuses inside the result.

## Files changed

- `crates/rally-tui/src/app/fleet.rs` — result types, redaction/failure helpers, pure mapping
  helpers, `App::gather_remote_factory()`, one import line.
- `crates/rally-tui/src/app/fleet_tests.rs` — eight new tests: combined rows with provenance,
  missing reply = offline, 404/501 = too old, transport/timeout = offline, defensive redaction,
  malformed reply = failed, gather uses the switch hook without moving the client, no hook =
  error.
- `crates/rally-tui/src/lib.rs` — one re-export line for the five new public types.
- `docs/phases/80-factory-remote-data.md` — this record.

## Tests

`ps -eo args | grep '[c]argo'` was checked before each run; no competing build was running.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui` — verbatim totals:

```
test result: ok. 796 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 238.72s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — `EXIT=0` (only pre-existing warnings).

Two earlier full runs found and fixed three issues before the final green run:
`turn-offer-material` (a hyphenated marker the server policy did not cover) leaked through the
client redactor; the gather test needed a Tokio reactor for reqwest; and reqwest's top-level
transport error did not contain a recognised reason until the source chain was walked. A separate
`app::perf::perf_frame_cost_independent_of_transcript_length` flake (40.24 ms against a 40 ms
budget) appeared in one intermediate run and passed in the final one.

No tmux proof: this phase adds no keys, panes, sessions or routes, only a data gatherer and its
unit tests.

## Deviations

- The fleet hook (`FleetSource` / `chat.fleet`) carries sessions and pending permissions, not
  factory rows, so it cannot be extended to return factory data without a binary-side change. The
  brief's "same proxy path" requirement is satisfied through `SwitchHook::resolve`, the existing
  injected seam that resolves a `RemoteMachine` to the binary's cached relay HTTP proxy. No
  endpoint, transport, server or binary file was added or widened.
- The view is untouched: the combined result is exposed for a later phase to render.
