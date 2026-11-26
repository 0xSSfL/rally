# Phase 56 — the usage dashboard counts the messages in the range

The `/usage` dashboard reported **everything a session ever spent** in whatever range it was last
touched. A session's `tokens` is its whole lifetime, and the old `usage_records()` filtered those
lifetime totals by the session's `time.updated` — so a range total was inflated by all of the
session's history, and the daily chart piled a whole history onto one day.

Measured on the live database before the fix, for today's local midnight window:

| Figure | Input tokens |
|---|---|
| What the old code reported | 492,055,744 |
| What the messages in the window actually used | 91,888,256 |

**5.35× overstated — 400,167,488 phantom tokens.** The dashboard was not slightly off; it was
reporting a different quantity from the one it claimed.

## Why it has to come from the server

The TUI cannot read the per-message rows itself: it may be talking to another machine (`--server`),
where its own database is not the one being used. The per-message rows behind a range live in the
server's database, so the range has to be a server query.

The alternative — keeping the sum in the TUI and hoping the cached sessions carry enough — is what
produced the bug: `Session.tokens` is a lifetime total by construction, so no filter over it can
produce a range.

## The endpoint

`GET /api/rally/usage/records?from=<ms>&to=<ms>`, in `crates/rally-server/src/rally_api.rs`.

It follows the existing rally-owned-endpoint precedent (`rally_api.rs`'s import routes) rather than
`assets/openapi.json` + codegen: it is rally's own surface, not an upstream-compatible one, so it
does not belong in the generated API. `to` is required; a missing or malformed `to` is a
`400 InvalidRequestError` (the query is decoded through `Result<Query<_>, QueryRejection>`, the same
shape the import body uses), and an implementation that does not support it is a `501` with its own
message.

Rows are the per-message truth: `providerID`, `modelID`, `sessionID`, `timeCreated`, `tokens`
(input/output/reasoning/cache read/write), `cost`, and an optional `credentialLabel`.

`crates/rally-backend/src/rally_usage.rs` (new) calls
`rally_core::provider_usage::query_records` on `spawn_blocking`, reusing the engine's existing
`Database` handle rather than reopening the file — one connection, one cache.

## One fetch, every range

Every row carries its own `timeCreated`, so a range is a **filter** of the fetched rows, not a
second round trip. One fetch covers all four dashboard ranges (the widest is 90 days), and
`open_usage` / `ctrl+r` / the tick / turn-end all reuse it.

A failed fetch keeps the rows already loaded and is not retried every tick — the same rule a failed
limits load follows, so a peer too old for the endpoint leaves the dashboard empty instead of
hammering it. `loaded` is set even on failure, and `fleet.rs` clears the rows on an environment
switch, since they belong to the previous server's database.

## Files changed

- `crates/rally-server/src/rally_api.rs` — the route, the wire types, `unsupported()` takes a
  message, module docs.
- `crates/rally-server/src/lib.rs` — route registration.
- `crates/rally-backend/src/rally_usage.rs` (new) — `records(engine, from, to)` + mapping tests.
- `crates/rally-backend/src/lib.rs`, `crates/rally-backend/src/rally_import.rs` — module and trait
  method (a trait has one impl block per type, and that file already owns `impl RallyApi for
  Engine`; the work stays in `rally_usage.rs`).
- `crates/rally-tui/src/api/types.rs`, `crates/rally-tui/src/api/mod.rs` — `UsageRecord`,
  `UsageRecords`, `usage_records(from, to)`.
- `crates/rally-tui/src/app/usage.rs` — `UsageRecords` state, `usage_records_load`, and the range
  now filters per-message rows by their own timestamp.
- `crates/rally-tui/src/app/mod.rs`, `crates/rally-tui/src/app/fleet.rs` — the field and the
  environment-switch reset.
- `crates/rally-tui/src/app/usage_tests.rs` — six tests reseeded from message rows, plus the
  regression test below.

Not touched: `crates/rally-core/src/provider_usage.rs` (`query_records` is only called; its
signature is unchanged), `assets/openapi.json`, `crates/rally-server/src/generated.rs`,
`usage_accounts()`, `usage_quotas()`, `usage_prices()`, bucketing, the chart and `filter_usage`.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — every target passes except two
in `rally-codemode`, which **fail identically on `main`** and are unrelated (this branch does not
touch that crate):

```
-p rally-codemode --test stdlib_number     (math, sampled_formatting_and_math)
-p rally-codemode --test upstream_replay   (upstream_executions_replay_exactly)
```

Confirmed by running both targets on `main`: same failures, same tests.

The regression test is
`a_range_reports_the_messages_in_it_not_each_sessions_lifetime`: a session whose lifetime is 90k
but whose in-window message is 1k reports 1k for "Past 24h" and 90k only at "7 days". It fails on
the old code.
