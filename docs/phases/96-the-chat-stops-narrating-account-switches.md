# Phase 96 — The chat stops narrating account switches

## The problem

The transcript was flooded with synthetic `◈` rows:

```
◈ account scheduler
Account scheduler moved from Key 01 to Key 02 because it has the most remaining quota of the keys that are free.
```

```
◈ provider router
Provider router switched from X to Y because `rate_limit` (...).
```

With a pool of ~35 rotating credentials the scheduler fires on essentially every turn, so the
chat was unreadable — the narration had become the loudest thing in it. The switches themselves
are wanted: spreading across keys and failing over is exactly what the pool is for. Only the
visible chat output was not.

## What was done

Nothing in the renderer changed. `crates/rally-tui/src/ui/transcript.rs` still draws every
synthetic `◈` Notice row, and it should: shell completions, "subagent finished", goal updates and
skills all travel that path and are genuinely useful. The fix is upstream of the renderer — the
two bus writes are simply no longer emitted.

- **`scheduler::notice` → `scheduler::log_move`** (`crates/rally-core/src/scheduler.rs`). The
  function no longer takes a `Bus` and no longer returns a `Result`; it logs the move at `debug`
  with `sessionID`, `from`, `to`, `reason` and the reason's sentence, so the information stays
  discoverable in the log instead of the transcript. A sticky choice (the turn stays on its key)
  is still silent, as before. `AccountReason` is kept — it is the classification, and the log line
  names it.

- **`router::notice` → `router::log_switch`** (`crates/rally-core/src/router.rs`). Same treatment:
  `debug` line with `sessionID`, `from`, `to`, `reason`, `error`; no `Bus`, no `Result`.

- **`router::warn` is untouched.** A configuration problem — a typo in `cli.json` that the router
  could not understand — is a real problem the user must still see, so it keeps its synthetic
  message. The diff skips it deliberately.

- **Call sites** (`crates/rally-core/src/runner.rs`, `router_schedule`, `router_failure`,
  `schedule_after_failure`, `router_preflight`) now call the logging functions. Two of them used
  `?`; since the functions no longer return `Result`, those `?` are gone. The `if let Err(e) =
  …notice(…) { tracing::warn!(..) }` wrappers around the scheduler calls went away too — there is
  no bus write left to fail. **No condition changed**: when a switch happens, when a turn skips
  re-announcing one (`from_previous_steps`), and what the scheduler chooses are all exactly as
  they were.

- **`Target::display`'s doc comment** no longer claims it is "what the user sees in the switch
  notice"; it is now the label used in logs and diagnostic messages.

## Files changed

- `crates/rally-core/src/scheduler.rs` — `notice` replaced by `log_move`.
- `crates/rally-core/src/router.rs` — `notice` replaced by `log_switch`; `Target::display` doc.
- `crates/rally-core/src/runner.rs` — four call sites; doc comments on `router_failure` and
  `router_preflight` that mentioned the transcript notice.
- `crates/rally-core/tests/account_scheduler.rs` — the notice assertion inverted (below).

## Tests

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --test account_scheduler
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --lib scheduler
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --lib router
```

Results:

- `--test account_scheduler`: **1 passed, 0 failed, 0 ignored** (`a_429_on_one_key_moves_the_turn_to_another_key_of_the_same_model`, 7.72 s)
- `--lib scheduler`: **17 passed, 0 failed, 0 ignored**, 355 filtered out (0.08 s)
- `--lib router`: **31 passed, 0 failed, 0 ignored**, 341 filtered out (0.44 s)

The build produced no new warning from the changed files. `cargo build -p rally-core --tests` reports
one `unused import: rally_core::runner::Engine` in `crates/rally-core/tests/failover.rs:17`; that file
is untouched by this change and the import was already redundant before it (the test names `Engine`
fully qualified at line 124), so it is a pre-existing warning, left alone here.

`a_429_on_one_key_moves_the_turn_to_another_key_of_the_same_model` used to `expect` the
`"account scheduler"` synthetic message and assert on its text and metadata. That assertion was
wrong by design after this change, so it now asserts the **absence** of both `"account scheduler"`
and `"provider router"` synthetic messages. The rest of the test is untouched, including the two
assertions that prove the mechanism still works:

- the store's active credential moved to `Key 02`,
- the failure was charged to `Key 01` on `m1`, and `Key 02` was not marked broken.

A comment in the test says the notice was removed on purpose because it spammed every turn.

`grep -rn '"account scheduler"\|"provider router"' crates/ --include=*.rs` found only the two
emitters and this test; both emitters are gone and the test was rewritten.

## Known limits

- **The moves are now invisible in the UI.** Diagnosing "why did my request go to another key?"
  means reading the log at `debug`, not the chat. That was the point, but it is a trade-off.
- **`router.warn` still goes to the transcript, and shares the `"provider router"` description.**
  The test asserts no message with that description exists, which holds because the test's setup
  has a valid config; a broken config would still surface a row.
- **The log suggests the scheduler may be walking the whole key list in one turn** (`Key 01→02`,
  `03→04`, `05→06`, … `34→35`, and later jumps like `04→24`, `25→30`). `Schedule::choose` with a
  `prefer` cursor is supposed to advance one key per turn start; a walk that visits many keys inside
  a single turn would mean `next_rotation` is being called per step rather than per turn. The
  mechanism was left exactly as it was — this change only removes the narration — so that question
  is open and belongs to a separate task.
