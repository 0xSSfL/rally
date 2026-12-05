# Phase 99 — Session-bound credential pool admission

## What changed

The previous sticky-key correction prevented per-step churn but let fresh chats
and children converge on the integration's interactive default credential.
New session-bound assignments are distinct from that global default and are
persisted as labels in rally-owned KV storage. Resolution uses the assigned
credential for the actual request rather than mutating the shared active key.

Pool admission now considers configured per-key concurrency and optional
requests-per-minute limits, cooldown and quota availability. Assignments stay
stable while usable, move when capacity is unavailable, and wait cancellably
when the pool cannot serve. Credential-scoped failures and unknown/provider-wide
limits are treated separately to avoid sweeping every credential on overload.
Retry/backoff and request provenance remain observable without exposing secrets.

Limits are configurable through `router.account_limits` in `cli.json`, keyed
by integration or `integration/label`. No universal RPM limit is assumed.
For this user's advertised tier the intended configuration is
`100milionseek: {"rpm": 5, "concurrency": 5}`. This record does not claim it has
already been applied, or that all keys have independent upstream rate buckets.

## Files

- `crates/rally-config/src/cli/schema.rs`: account-limit configuration.
- `crates/rally-core/src/models.rs`: durable bindings and credential resolution.
- `crates/rally-core/src/router.rs`: fresh-session admission and failure scope.
- `crates/rally-core/src/runner.rs`: pool admission, request binding and retries.
- `crates/rally-core/src/scheduler.rs`: capacity tracking, reservation and waits.
- `crates/rally-core/tests/account_scheduler.rs`: mock-provider wire assertions.

## Verification before integration/release

- Strengthened `cargo test -p rally-core --test account_scheduler --
  --test-threads=1`: passed, exit 0. The fixture compares actual Authorization
  keys with session assignments, covers 46-key distribution, existing clustered
  sessions, rate-limit handling, cancellation and observed integration backoff.
- Full workspace attempt: exit 101, three timing-sensitive targets failed.
  Sequential reruns of `rally-codemode --test upstream_2_2`,
  `rally-core --test automation_event` and `rally-tui --lib` all exited 0;
  the TUI rerun reported 859 passed and 5 ignored.
- Static diff checks passed.

The human authorized merging this change alongside the already merged
team/factory feature, then running a full combined main-checkout suite before
building/installing. That combined result is pending at this record. Earlier
team-branch tests do not verify this unmerged scheduler code.

No live configuration or service restart is implied by this record.
