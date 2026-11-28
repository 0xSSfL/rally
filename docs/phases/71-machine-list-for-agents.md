# Phase 71 — the fleet becomes visible to agents

Upstream v2.4.0 added a `machine.list` Code Mode tool (#65349) with a different machine/link
architecture. This phase ports the useful part into rally's own Connect design: agents can see the
devices the TUI's fleet rail already shows, without changing the relay, the trust model or any
transport.

## What changed

- New `tools.machine.list()` builtin (`crates/rally-tools/src/tools/machine.rs`,
  `schemas/machine_list.json`), registered in its own `machine` namespace and pinned in Code Mode.
  Output shape: `{"machines":[{"id":…,"name":…,"online":bool,"last_seen":ms,"agents":[…]}]}`,
  devices sorted online-first, then name, then id. No keys, credentials, tokens or turn-offer
  fields can reach a model — `FleetDevice` has no such fields.
- New `crates/rally-connect/src/fleet.rs` caches the result of the existing `multi::all_devices()`
  relay fetch (5 s reuse), so the tool and the fleet rail share one snapshot and no new request
  type is introduced.
- `crates/rally/src/serve.rs` installs a read-only `App::fleet_devices` hook that projects the
  cached records; a host that does not link Connect reports an empty fleet. `CoreHost` supplies it
  through `ToolHost::fleet_devices()`.

## Tests

- `cargo test -p rally-core --test machine_list` — 2 passed (catalog path/signature, tool-call row).
- `cargo test -p rally-connect fleet` — 7 passed.
- `cargo test -p rally-tools machine` — 4 passed (shape, field order, sorting, no credential fields).
- `cargo check -p rally-codemode -p rally-core -p rally-connect -p rally-tools -p rally` — clean.

All runs used `CARGO_BUILD_JOBS=2` and `TMPDIR=/var/tmp/rally-tmp`.
