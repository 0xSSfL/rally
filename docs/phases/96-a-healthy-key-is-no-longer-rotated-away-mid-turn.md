# Phase 96 — A healthy key is no longer rotated away mid-turn

## What was done

The account scheduler moved the serving credential on **every step of a turn**, emitting an
`Account scheduler moved from Key N to Key M` notice each time. With 46 keys configured this
filled the transcript, and because a move reloads the context it also cost a cold start (and a
fresh request against the free tier's 5 requests/minute) per step.

Cause: `Schedule::choose` consulted the turn-start rotation cursor (`prefer`) **before** the
current key. `choose` is called per step by `Runner::router_schedule`, while `next_rotation`
advances the cursor per call, so the two together guaranteed a move whenever more than one key
was usable. The rotation was added to stop a fleet of chats converging on one key, but it was
applied to sessions that already had a healthy key and did not need one.

Fix — the precedence in `choose` is inverted:

- A current key that is still usable (`available && has_slot && !exhausted`) is always kept,
  and the choice is `Sticky`, which emits no notice.
- Leaving a key is now only the exhausted / cooling / no-free-slot path, as its own doc comment
  always claimed.
- `prefer` is only consulted when there is no usable current key — a first turn, or a label that
  no longer exists in the integration. Fresh sessions still spread across the pool.

## Files changed

- `crates/rally-core/src/scheduler.rs` — `Schedule::choose` precedence; the doc comment that
  documented the old override.

## Tests

Two tests added, both in `rally-core`'s `scheduler` module:

- `a_rotated_preference_never_takes_a_healthy_key_away` — 10 rotations, current key always
  `Sticky`, always `Key 03`.
- `a_rotated_preference_still_picks_the_first_key_of_a_fresh_session` — with no current key the
  five rotations still walk all five labels, so the anti-convergence spread is intact.

The pre-existing `a_rotated_preference_breaks_quota_ties_in_turn` passed `Some("Key 06")`, a
label absent from the schedule, so it never reached the preference branch and could not catch
this. It is left as is; the new tests cover the branch.

Verification that the new test actually pins the bug: with `choose` temporarily restored to the
old precedence (new tests kept), `a_rotated_preference_never_takes_a_healthy_key_away` **fails**;
with the fix it passes.

- `cargo test -p rally-core --lib scheduler` — 19 passed, 0 failed.
- `cargo test -p rally-core --lib router` — 31 passed, 0 failed.
- `cargo test -p rally-core` — every suite `ok`, no failures.
