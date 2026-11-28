# Phase 67 — each key has five slots and its own quota

A free-tier integration is 35 API keys, each allowing **five concurrent requests** and **500M
tokens per UTC day**. Nothing in rally knew either number, so the sixth concurrent request was a
`429` and a spent key was discovered by failing on it. This phase adds the two mechanisms that
make a key pool usable:

- a **slot pool** — at most five requests in flight per credential, waiters queue instead of
  failing;
- a **quota-aware sticky chooser** — the session keeps its key while that key has headroom and a
  free slot, otherwise the turn moves to the key with the most remaining quota.

Both live in the new `crates/rally-core/src/scheduler.rs` and are armed by one switch,
`router.account_scheduler`, **off by default**.

## Why two mechanisms and not one

They answer different questions and fail differently.

The slot pool is *reactive to nothing*: it never looks at a response, it just refuses to send a
sixth request. That is the only way to avoid a `429` rather than recover from one — the provider
does not tell you the limit, and by the time a request comes back rate-limited the slot was already
overspent.

The chooser is *pre-emptive*: it reads remaining quota before the turn starts and spreads chats
across keys. It cannot prevent a `429` on its own (quota and concurrency are different limits), and
the pool cannot move a turn off a key that is out of daily tokens. Each is useless alone for the
case that actually happens.

## The slot pool

`SlotPool` is a lazily-populated `HashMap<SlotKey, Arc<Semaphore>>`, `SlotKey` being
`(integration_id, label)` — labels are unique per integration, not globally, so both halves are
needed. A semaphore is created once per key and kept for the life of the pool: a key's slot count
is a property of the provider account, not of a turn, and re-creating it per turn would hand out a
fresh five every time.

`acquire` is a `tokio::select!` between the caller's `CancellationToken` and `acquire_owned`. It is
cancellation-safe in both directions: dropping the future before it resolves leaves the semaphore
untouched (tokio documents `acquire_owned` as cancel-safe), and the returned `SlotPermit` releases
on drop, so a cancelled or panicking turn cannot permanently shrink a key.

The permit is taken **inside** `step::attempt`'s `stream_result` block, around `stream_opts` and the
whole read loop — not around the step. That is the difference between "one in-flight HTTP request"
and "one request plus every tool call it triggers". A cancelled wait becomes
`AIError::unknown_provider("Request cancelled while waiting for a credential slot")`, which the
caller already reads as an interruption.

**The pool is per-`App`, not a `static`.** An `App` is one per process (server, TUI host, one-shot
CLI), so the limit is process-wide in the sense that matters: every session and every request in
the process draws from the same five permits. Making it a `static` would have been a *test*
problem — two `App`s in one test binary would starve each other — for no production gain.

## The chooser

`Scheduler::plan` builds a `Schedule`: one `ScheduleEntry` per label with

- `available` — the health registry has no live cooldown for this label on this model;
- `has_slot` — `SlotPool::has_free`;
- `remaining` / `limit` — from the quota cache, when a reading is fresh enough.

`Schedule::choose(current)` is sticky first: the session's key is kept when it is usable. Otherwise
the usable entry with the most remaining quota wins, ties broken by the store's priority order.

Two rules are worth recording because the obvious implementation is wrong in each:

- **Unknown quota is not exhausted.** A probe that failed leaves `remaining: None`, and
  `exhausted()` returns `false`. A quota read is an optimisation; it must never cost a turn its key.
  An unknown-quota key still ranks *below* a known one, so it is chosen only when nothing better is
  free.
- **Exhaustion is relative with an absolute floor**: `max(limit * 0.02, 1_000_000)` tokens. A flat
  floor would either strand a small daily allowance or let a large one start a request it cannot
  finish; both numbers are deliberately generous.

When nothing is usable, `choose` returns the current key anyway and lets the request queue. The
failure mode of "everything is busy" is waiting, not an error.

**The chooser never changes the model.** Only the credential label, and only within the integration
the current model already belongs to. That keeps prompt caching warm across a move (same model, same
provider) and keeps this mechanism orthogonal to model failover.

## Quota, read for free

`GET {baseURL}/models` costs no tokens and returns the same `x-quota-*` headers as a completion.
`ModelsEndpointQuota` sends it with `User-Agent: curl/8.5.0` — the provider's edge answers its
default Python agent with a Cloudflare `403` and a plain curl agent with the headers.

`quota_from_response` reads `x-quota-remaining`, falling back to `limit - used`, and accepts
`x-quota-reset` as either an epoch (seconds or milliseconds, told apart by magnitude) or RFC 3339.
Non-2xx, NaN and unparseable values are `None`, never an error.

`QuotaCache` holds a reading for `DEFAULT_QUOTA_TTL_MS` (60s) and a **failure** for
`QUOTA_TTL_AFTER_FAILURE_MS` (15s), so one `503` does not blind a key for a whole TTL. Refreshes are
spawned in the background (`Handle::try_current` + `try_acquire_owned`), bounded to
`PROBE_CONCURRENCY = 4` in flight — a process with 35 keys should not open 35 sockets at the start
of a turn. Nothing on the request path ever waits for a probe.

`CredentialQuotaSource` is a **new sibling trait**, not a widening of
`provider_usage::QuotaSource`. The existing trait answers "what is this *provider* down to" for the
`/usage` screen and resolves the provider's *active* credential itself; the scheduler needs the
opposite axis — every credential of the integration, addressed by label, with base URL and key
handed in, including keys that are not selected. Folding both together would force every `/usage`
source to grow a per-label method it cannot answer.

## Arming, and why it is not `enabled`

`router.account_scheduler` is **independent of `router.enabled`**. `Config::is_active()` gates the
reactive failover router; the scheduler is pre-emptive and must keep working with failover off.
`Router::account_scheduler()` reads the field directly and says so in a doc comment.

That independence is what makes the failure path work: when the reactive router returns `Switch::No`,
`Engine::schedule_after_failure` moves the turn to another key of the **same integration**. With
`enabled: false` that is the entire recovery — a `429` on one key becomes a retry on another key
instead of a failed turn. It is guarded by `health::State::from_kind(&error.kind).is_some()`: a
content filter or a malformed request must not move the turn, because the key is fine and the
request was not.

## Files changed

- `crates/rally-core/src/scheduler.rs` (new, 1112 lines incl. tests) — `SlotKey`, `SlotPermit`,
  `SlotPool`, `SlotRequest`, `CredentialQuota`, `QuotaProbe`, `CredentialQuotaSource`,
  `ModelsEndpointQuota`, `quota_from_response`, `reset_instant`, `QuotaCache`, `ScheduleEntry`,
  `AccountReason`, `Choice`, `Schedule`, `PlanRequest`, `Scheduler`, `notice`.
- `crates/rally-core/src/router.rs` — `Config.account_scheduler` (field, `Default`, `from_value`),
  `Router::account_scheduler()`, `Arena.schedule`, `Router::schedule_account()`.
- `crates/rally-core/src/runner.rs` — `account_schedule`, `router_schedule`, `step_slots`,
  `schedule_after_failure`, `record_router_success(router, served)`, the `scheduled` flag in the
  retry loop, and `serving` captured before the attempt.
- `crates/rally-core/src/step.rs` — `Input.slots: Option<SlotRequest>`, the permit around
  `stream_opts`.
- `crates/rally-core/src/app.rs` — `pub scheduler: Arc<Scheduler>`.
- `crates/rally-core/src/lib.rs` — `pub mod scheduler;`.
- `crates/rally-config/src/cli/schema.rs` — `("account_scheduler", Spec::Bool)` in the `router`
  block, so `rally config set router.account_scheduler true` and unknown-key validation both know it.
- `crates/rally-config/tests/cli.rs` — the failover round-trip test covers the new key.
- `crates/rally-core/tests/stops.rs`, `tests/cooperative_stop.rs` — `slots: None`.
- `crates/rally-core/tests/account_scheduler.rs` (new) — end to end.
- `crates/rally-core/tests/account_slots.rs` (new) — end to end.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --no-fail-fast` — **613 passed, 0 failed**,
exit 0, across 56 targets. The lib target is 293 (was 278): +15 in `scheduler::`, +4 in `router::`
(one of which counts as a pre-existing test extended).

Fifteen unit tests in `scheduler.rs`: five permits handed out and the sixth waiting, a dropped wait
releasing nothing and a dropped permit releasing its slot, per-integration/per-label isolation,
header parsing (including the derived `limit - used` form, NaN and a `503`), RFC 3339 resets,
low-water arithmetic, cache TTL with the shorter failure retry, and one test per chooser rule —
sticky, exhausted, no-slot, cooling, unknown-quota, nothing-usable. Plus the planning test
(health + slots + quota + one background probe per key, not per call, and no re-probe inside the
TTL), the "OAuth credential is never probed" test, and the probe's HTTP shape with an injected
`Http` asserting `user-agent: curl/8.5.0`.

Four in `router.rs`: off by default and independent of `enabled`; sticky keeps the key; a spent key
moves to the freest one **without changing the model**; disarmed or unscheduled is a no-op; an
unknown current label still resolves to a chosen one.

`tests/account_scheduler.rs`: `router.enabled: false`, `account_scheduler: true`, one credential
answering `429` and a second answering normally, with an injected `Plenty` quota source. Asserts the
selected key serves first, the turn moves to `Key 02`, the outcome is `Succeeded`, the store's
selection follows the move, the failure is charged to `Key 01` on this model in the health registry,
the transcript carries the `account scheduler` notice, and **no** `provider router` notice.

`tests/account_slots.rs`: seven concurrent turns against a mock that measures its own concurrency
and sleeps long enough for them all to overlap. Asserts every request is served and the observed
peak is between 2 and 5. **Verified to fail without the pool** — with `step_slots` short-circuited
the peak is 7 — which is the only thing that makes the test worth keeping.

## Where the design bent

- **Per-`App` pool instead of a `static`** (above): process-wide in production, isolated in tests.
- **A sibling quota trait** (above) instead of widening `provider_usage::QuotaSource`.
- **`record_router_success` takes the served `&ModelRef`** instead of reading `router.model()`.
  `router.model()` is `None` until *failover* has switched, so with only the scheduler armed it
  would silently never clear a key's failure count. It also now no-ops when neither mechanism is
  armed, so an untouched install does not start writing health rows on every step.
- **`from` in the failure path is `(is_active() || account_scheduler()).then(|| serving.clone())`**,
  not `router.model().cloned()`, for the same reason: the model that failed is the session's model
  until a switch happens.
- **`step_slots` falls back to the provider id** when the catalog is not cached yet, which is
  exactly what `Catalog::integration_id` falls back to. A turn that briefly used a different pool
  key is harmless; an unlimited request is not.
- **A `scheduled` flag** in the retry loop, reset on every `Switched` and after every failed
  attempt. Without it a retry backoff would re-run the chooser and could bounce between two idle
  keys; with it the key is chosen once per attempt and re-chosen only after a failure.

## Known gaps, recorded deliberately

**A key choice cannot be pinned per session.** Credential selection is the store's `active` row,
and `session_v2` / `SessionInfo` carry no credential field (see `context.md`). So a move made by one
session changes the selection for every session on that integration; two sessions on different keys
will overwrite each other's choice between turns. Stickiness is exact *within* a turn (the router
remembers `current_account`), and across turns it follows whatever the active row currently says.
Fixing it properly needs a per-session credential column — a schema migration, out of scope here.

**The live probe is untested.** No test touches the real gateway: the transport is injected and the
test asserts the request it would send and the headers it reads back. Whether
`100milionseek`'s `/v1/models` really answers with `x-quota-*` for a free key, and whether
`curl/8.5.0` is still the agent its edge accepts, is only verified by running it.

**Nothing surfaces slots or quota in the UI.** `crates/rally-tui/` was off limits for this change,
so neither `/usage` nor a status line shows "3/5 slots busy" or "Key 12 has 410M left". The
transcript notice on a move is the only visible trace.

**Exhausting all 35 keys is still a failure.** The scheduler moves a turn while *some* key has
headroom; when none does, `choose` keeps the current key and the request goes out to fail normally.
There is no "wait until the UTC day resets" path, and `resets_at` is parsed and cached but not used
to plan.
