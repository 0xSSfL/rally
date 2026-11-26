# Phase 57 — usage is attributed to the account that served it

`/usage` could not tell which credential spent the tokens. A message row recorded the provider and
the model, but not the account, so `aggregate()` could only attribute a row when the provider had
**exactly one** saved credential — and with several it reported the label as blank.

That is the blocker for merging 28 single-credential providers into one provider with 32 accounts:
the merge is only useful if the per-account reporting survives it. Without this phase it would not;
every row would land in one unattributed blob.

## Where the label goes, and why not on the event payload

The account is stamped on the **assistant message** as `metadata.accountLabel`, carried by the
durable event envelope (`Durable1.metadata`) on `session.step.started`.

The alternative — a new field on `StepStarted` or `ModelRef` — would change an event's wire shape,
which every replay, every stored event and any peer on an older version reads. The envelope already
has a `metadata` slot and the projector already stores it as the message's `metadata` column, so the
label rides a surface that exists. No event's shape changes.

- `Bus::commit_one_with(event, metadata)` (new) is `commit_one` with the envelope metadata set;
  `commit_one` still always writes `metadata: None`.
- `Publisher` gains `account`, `account_metadata()`, and `start_assistant` commits through
  `commit_one_with`. `None` when the provider has no account dimension, which keeps such a message
  byte-identical to before.
- `step::Input` and `publisher::Input` gain `account`.

## Which account, exactly

`Engine::serving_account()` reads the label **immediately before the attempt**, not when the turn
started: a router switch in the meantime changes the account, and the label must be the one that
serves *this* step. It takes `router.current_account()`, and when the router does not know (inactive,
or a preflight that found nothing to do) falls back to `accounts_of(...).first()` — the same
fallback `Arena::selected_label` applies, reused rather than re-derived.

## Retries re-stamp

A retried step re-enters the projector's update branch with the same message id. The metadata is
**merged, not replaced**, and it is merged in *both* branches:

- `accountLabel` is overwritten, so a retry that landed on another account does not keep the
  previous one's label.
- Keys an earlier event put on the message survive the merge.

## Reading it back

`query_records` now selects `json_extract(message.data, '$.metadata.accountLabel')` and puts it in
`credential_label`. `aggregate` prefers a recorded label and only falls back to the
single-account heuristic for rows written before the stamp existed. With several accounts an
unstamped row stays unattributed, which is honest: it genuinely cannot be known.

## Files changed

- `crates/rally-core/src/bus.rs` — `commit_one_with`.
- `crates/rally-core/src/publisher.rs` — `account`, `account_metadata()`, `start_assistant`.
- `crates/rally-core/src/step.rs` — `Input::account`, passed through to the publisher.
- `crates/rally-core/src/runner.rs` — `serving_account()`, called right before `step::attempt`.
- `crates/rally-core/src/provider_usage.rs` — `query_records` reads the label; `aggregate` prefers
  it; three unit tests.
- `crates/rally-storage/src/projector.rs` — merges the envelope metadata into the assistant message
  on both the append and the update branch.
- `crates/rally-storage/tests/projector.rs` — stamps, re-stamps on retry, keeps earlier keys,
  leaves the message alone when there is no metadata.
- `crates/rally-core/tests/cooperative_stop.rs`, `crates/rally-core/tests/stops.rs` — the new
  `Input` field.

Not touched: `assets/openapi.json`, `crates/rally-server/src/generated.rs`, the router's own
decision logic (`rotate_tier`, `activate_credential`), `rally-config`.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast`.

New coverage:

- `a_recorded_label_wins_over_the_single_account_fallback`.
- `an_unstamped_record_still_falls_back_to_the_only_account`.
- `an_unstamped_record_stays_unattributed_when_the_provider_has_several_accounts`.
- `query_records_reads_the_stamped_account_label` — a real in-memory database, the real query.
- `step_started_stamps_and_restamps_the_account_label_in_both_branches` — append, retry with a
  different label, an earlier key surviving the merge, and no-metadata leaving the message untouched.
