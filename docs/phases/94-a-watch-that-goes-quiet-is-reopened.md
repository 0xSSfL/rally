# Phase 94 — A watch that goes quiet is re-opened

## The bug

Phase 88's live fleet left one limit recorded honestly rather than fixed: **a peer that
restarts is not re-watched.** Using the rail against `scraping` showed what that costs — the
rail keeps drawing (the fallback poll answers for the fleet) but it stops being *live*, and it
stays that way for the rest of the session.

The mechanism was entirely in the driver loop (`crates/rally/src/commands/mod.rs`,
`fleet_watch_hook`). Three things combined:

1. A watch is silent whenever its machine has nothing new to say, which is the **normal**
   state. Silence is therefore not evidence of anything on its own.
2. A peer that restarts comes back with no knowledge of the watch, and a peer that reaps a
   watch on its own sends nothing at all. Neither is visible to the driver.
3. The loop skipped the re-open whenever *any* watch existed for that device id
   (`watches.iter().any(..) { continue }`), and its `retain` deliberately **kept** a watch
   while the peer was offline. So a dead watch was kept forever **and** was the reason no
   replacement was opened. The two together made recovery impossible, not merely slow.

The peer side had a matching defect: `fleet_watch::close` removed the registry entry, but
the task is parked on the broadcast receiver, which the app never closes. Nothing woke it, so a
closed or replaced watch kept its task — and its per-machine CPU wakeup — for `IDLE_TIMEOUT`,
24 hours.

## What was done

### The driver decides on its own, and silence is the only signal

`rewatch_due`, `backoff` and `next_action` are module-level functions over plain values, so the
rules are testable without a relay, a clock or a running task:

```rust
fn next_action(watch: Option<Duration>, failure: Option<(u32, Duration)>) -> Action
```

- **`Action::Keep`** — a watch is held and was heard from recently.
- **`Action::Reopen`** — a watch is held but has been silent for `REWATCH_AFTER` (30 s).
- **`Action::Open`** — nothing is held and no failure is on the books.
- **`Action::Wait`** — nothing is held, but the last attempt failed and its backoff has not run
  out.

The ordering is the fix. A **held** watch is judged before the failure backoff, so a quiet
watch is never both kept and waiting — which is exactly what made a restarted peer
unrecoverable. `Reopen` closes the peer's stream (best effort, since the peer may be gone, which
is why this is happening) and then opens a fresh one on the same pass.

Re-opening a watch that was in fact still live is harmless: `fleet_watch::start` replaces the
watch on that stream by design, and the reply is a fresh snapshot. 30 s of silence is one relay
round trip per idle machine, which is far cheaper than a rail that is silently stuck on polling.

The failure backoff is separate state (`Failure { count, at }`): 5 s per consecutive failure,
capped at 5 minutes. A machine the relay lists but which answers nothing — no `rally serve`
running — used to cost a round trip on every pass.

### The `retain` no longer drops a watch it needs to close

The tail of the loop now keeps every watch for a device the relay still lists:

```rust
watches.retain(|w| known.contains(&w.device.id));
```

Dropping a *quiet* watch here would lose its stream id, and the `close` the re-open path sends
is what stops the peer's task — so dropping it would leave an orphan on the peer. Only a device
the relay no longer lists at all is forgotten.

### A closed watch's task exits promptly

`fleet_watch::run` now waits for its bus event with a one-second `LIVENESS_CHECK` timeout, and
on expiry asks whether it is still the current watch (`current(&key)`). A watch that was closed
or replaced returns immediately instead of waiting out the 24-hour idle timeout. One clock read
per second per watched machine against that machine's own poll traffic.

## Files changed

- `crates/rally/src/commands/mod.rs` — `rewatch_due`, `backoff`, `Action`, `next_action`,
  `Failure`; the per-machine branch of the driver loop; the prune at the tail; `Watch` reduced
  to what is actually read (`opened` and `reopenings` are gone). Four new tests.
- `crates/rally-connect/src/fleet_watch.rs` — `LIVENESS_CHECK` and the liveness check in `run`;
  the closed-watch test rewritten around `broadcast::Sender::receiver_count`, the only
  observable that actually distinguishes a task that exited from one that merely stopped
  pushing.

## Tests

```
TMPDIR=/var/tmp/rally-tmp RUST_TEST_THREADS=4 cargo test --workspace --no-fail-fast
```

All green. The run was split in two only because of a load-sensitive flake, not a failure of this
change:

- everything except `rally-git`: **221 suites ok, 0 failed, 3881 tests passed**;
- `cargo test -p rally-git` on its own: **all green**.

Run once as a single `--workspace` pass first, two tests failed —
`run_stopped_by_a_signal_cancels_and_exits_at_once` (`crates/rally/tests/e2e.rs`) and
`captures_concurrently_from_independent_services` (`crates/rally-git/tests/services.rs`). Both
assert timing budgets (an e2e run in under 2.5 s, concurrent service captures finishing), both
pass in isolation, and neither file — nor `rally-git` — is touched by this change. The e2e test
then passed in the `--exclude rally-git` run above. They are load-sensitive under the full
parallel suite, not regressions.

`RUST_TEST_THREADS=4` because the default parallelism has been SIGTERM'd partway through this
suite on a 7 GB box before.

New:

- `a_quiet_watch_is_reopened_even_though_a_watch_is_still_held` — a fresh watch is `Keep`; one
  silent for `REWATCH_AFTER` is `Reopen`; and it is still `Reopen` with a stale failure on the
  books. **Verified to catch the bug**: restoring the old "a held watch always wins" rule makes
  it fail with `left: Keep, right: Reopen`.
- `an_unwatched_machine_opens_unless_a_recent_failure_says_wait` — `Open`, then `Wait` inside
  the 5 s backoff, `Open` once it has run out.
- `a_silent_watch_is_reopened_but_not_before_it_has_had_time_to_speak` — the threshold, from
  both sides.
- `a_machine_that_keeps_failing_is_retried_on_a_growing_delay` — 5 s, 20 s at four failures,
  capped at 5 minutes even at `u32::MAX`.
- `a_closed_watch_stops_its_task_instead_of_waiting_out_the_idle_timeout` (rewritten) — asserts
  the watch's own bus subscription is gone. **Verified to catch the bug**: without the liveness
  check it fails with `left: 1, right: 0`.

The first version of the closed-watch test asserted that no frames arrived after closing, and
passed with the fix removed — the loop breaks *before* sending, so frames stay empty either
way. Counting the subscription is what actually distinguishes the two cases.

## Known limits

- **Silence still cannot prove death.** The rule is deliberately conservative in the safe
  direction: a quiet watch is re-opened, never assumed healthy. The cost is one round trip per
  idle machine per 30 s.
- **Re-opening is not free on the peer.** A re-open that replaces a live watch costs that peer
  a fresh snapshot. Idle machines do produce these; `REWATCH_AFTER` is the knob if it ever
  shows up in practice.
