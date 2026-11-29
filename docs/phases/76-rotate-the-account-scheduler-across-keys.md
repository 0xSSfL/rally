# Phase 76 — Rotate the account scheduler across keys

The account scheduler was sticky and quota-driven. On 100milionseek every free key reports the
same `x-quota-remaining`, so `Schedule::best` always picked the first usable entry — and
`router::accounts_of` puts the *active* credential first. Every chat and subagent therefore
converged on one key until that key failed, then moved to the same next key. This adds a
per-integration round-robin preference so consecutive turn starts walk the whole credential pool.

## What changed

- `Schedule` carries an optional `prefer` label. `choose` uses it first on turn start: when the
  preferred key is usable and differs from the current key, the turn moves there. If the cursor
  lands back on the current key, the choice is sticky (cheapest for that turn). A preferred key
  that is cooling down or busy is ignored and normal scheduling decides.
- `Scheduler` owns a process-wide `rotation: Mutex<HashMap<integration, u64>>` cursor.
  `next_rotation` sorts the integration's labels, returns the next one in a stable cycle and
  advances the cursor; a fleet of chats and subagents in one process spreads across all keys.
- `runner::router_schedule` and `runner::schedule_after_failure` attach that preference to the
  schedule they build, so both a fresh turn and a failure retry start on a different key.
- New unit test `a_rotated_preference_breaks_quota_ties_in_turn` proves consecutive choices visit
  five different keys when every key has identical quota, and that each move is non-sticky.
  `choose` returns a sticky choice only when the cursor lands back on the current key.

Files changed: `crates/rally-core/src/scheduler.rs`, `crates/rally-core/src/runner.rs`,
`docs/phases/76-rotate-the-account-scheduler-across-keys.md`.

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --lib --no-fail-fast` — 319 passed,
  0 failed.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — passed, 0 failed.
