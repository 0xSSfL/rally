# Phase 78 — Factory snapshot API

A read-only `GET /api/rally/factory/snapshot` on the connected server, so the Factory TUI tab
can render task worktrees and live path claims for the machine it is actually talking to.

The floor's state lives in rally's own `kv` table (`subagent-task:<root>:<slug>` and
`subagent-claim:<root>:<absolute path>`, written by `rally-tools`' subagent tools), which the
TUI cannot open when it is driving a remote environment. The existing proxy already forwards
`/api/rally/*` extras to the peer, so one endpoint serves local and remote alike: no chat op,
no special case. This phase is only the data plane; the TUI view is a separate change.

## What was built

**Wire type + route + trait method** (`crates/rally-server/src/rally_api.rs`)

The wire types live in `rally_server::rally_api`; no shared `lib.rs` export was needed, so the
change touches no file outside the owned set.

```json
{"tasks":[{"key":"subagent-task:<root>:<slug>","root":"ses_x","slug":"feature",
           "directory":"/...","branch":"feat/...","created":123,"createdBy":"ses_x"}],
 "claims":[{"key":"subagent-claim:<root>:<path>","root":"ses_x","path":"/...",
            "owner":"agent name","sessionID":"ses_child","expires":1790000000000}]}
```

- `FactoryTaskRow`, `FactoryClaimRow`, `FactorySnapshot`, reachable via `rally_server::rally_api`.
- `RallyApi::factory_snapshot()` is **additive**: it has a default body returning an empty
  snapshot, so every existing impl keeps compiling.
- The route keeps the extras' contract: `501 ServiceUnavailable` when no `RallyApi` is
  registered (never `404`), the same auth gate as every other route, and an empty-404
  fallback for a wrong method.
- `UNSUPPORTED_FACTORY` is the 501 message.

**Bounded scan** (`crates/rally-storage/src/kv.rs`)

`Database::kv_scan_all(prefix, page, max)` walks `kv_scan` in pages of `page` (clamped to
1..=1000 by `kv_scan`) until `max` rows, using the last key of each page as the strictly-greater
cursor. There is no unbounded `SELECT`: a corrupted or hostile table cannot make a read-only
request allocate without limit.

**Core read** (`crates/rally-backend/src/rally_factory.rs`, `pub mod` in `lib.rs`)

- `read()` runs `snapshot()` on a blocking thread, like the import and usage reads.
- `tasks()` and `claims()` scan **only** the two prefixes — `auth.token`, config and every
  other kv row are never touched. `snapshot(db, now)` drops claims whose `expires <= now`,
  because the tools already treat those as free and reporting them as held would be a lie.
- Each row is projected field by field; the stored record is never forwarded wholesale.
  `redact()` replaces a value containing `token`/`apikey`/`api_key`/`secret`/`password`/
  `credential`/`bearer`/`private_key` (case-insensitive) with `[redacted]`, defensively.
- A key with no root or no rest (`subagent-task:`, `subagent-task:ses_r`) is skipped.
- `impl RallyApi for Engine` gains `factory_snapshot` in `rally_import.rs` (the trait has one
  impl block per type), delegating to `rally_factory::read`.

**TUI client** (`crates/rally-tui/src/api/{mod,types}.rs`)

- `FactoryTask`, `FactoryClaim`, `FactorySnapshot` wire types (`createdBy`, `sessionID`).
- `Client::factory_snapshot() -> anyhow::Result<FactorySnapshot>`.

The client deliberately does **not** swallow `404`/`501`: they arrive as the usual typed
`ApiError` (`status` 404/501, `tag = "ServiceUnavailable"`), so the app layer can tell "older
peer" from a real database failure and degrade to an empty floor with an upgrade notice. That
policy belongs to the app layer, not the transport.

## Files changed

- `crates/rally-storage/src/kv.rs` — `kv_scan_all` + two unit tests.
- `crates/rally-server/src/rally_api.rs` — wire types, trait method, `UNSUPPORTED_FACTORY`, route.
- `crates/rally-server/tests/rally_api.rs` — 501, auth, shape and wrong-method coverage.
- `crates/rally-backend/src/rally_factory.rs` — new: the read and its tests.
- `crates/rally-backend/src/lib.rs` — `pub mod rally_factory;`.
- `crates/rally-backend/src/rally_import.rs` — `factory_snapshot` on the existing impl.
- `crates/rally-tui/src/api/types.rs` — `FactoryTask` / `FactoryClaim` / `FactorySnapshot`.
- `crates/rally-tui/src/api/mod.rs` — `Client::factory_snapshot`.
- `docs/phases/78-factory-snapshot-api.md` — this entry.

## Tests

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-server -p rally-backend -p rally-storage -p rally-tui --no-fail-fast
```

Captured results (verbatim):

- First full run, before two last-minute edits (removal of the `rally_server::lib.rs`
  re-export and the storage cursor fix): 29 `test result: ok` lines, all green, plus one
  failing `rally-storage --lib` result — `FAILED. 1 passed; 2 failed` — from the cursor
  comparison bug in `kv_scan_all`. All other suites, including the new server factory
  route tests and backend mapping tests, passed.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-storage --lib` after the cursor fix:
  `test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`.
- The final full re-run was stopped on request (SIGTERM, no output) to avoid competing with
  the orchestrator's workspace suite. The last edits after the first full run were the
  storage cursor fix (verified by the targeted run above) and the test import path change
  (`rally_server::rally_api::{…}` instead of a `lib.rs` re-export), which does not change
  runtime behaviour. The orchestrator's whole-project check is the final verification.

- `rally-storage`: `scan_all_filters_by_prefix_and_walks_bounded_pages` (page size 1 forces
  cursor round-trips; unrelated prefixes excluded), `scan_all_stops_at_max`.
- `rally-server`: the 501 test, the auth test and the wrong-method test each cover
  `/api/rally/factory/snapshot`; `a_registered_factory_snapshot_answers_the_camel_case_wire_shape`
  pins `createdBy`/`sessionID` and asserts the envelope has exactly `tasks` and `claims`.
- `rally-backend`: task/claim field mapping, expired claims dropped at `expires` (and kept one
  ms before), only the two prefixes read (`auth.token` and `subagent-notes:` never appear),
  secret-looking paths redacted, malformed keys skipped, camelCase wire shape.

No tmux session: this phase adds no keys, panes or terminal handling.
