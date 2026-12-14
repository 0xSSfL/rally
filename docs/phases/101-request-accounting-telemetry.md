# Phase 101 — Per-request accounting telemetry (HO-37)

- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Plan entry:** HO-37 in `plan/harness-optimization/optimization-workstreams.md`
- **Status:** implemented in this worktree; not committed.

## What was done

One `RequestAccounting` record is produced per model request, carrying what is known where it is
known. Nothing about the request itself changed: no prompt, tool set, model choice, threshold,
retry or permission was touched.

### The record

`RequestAccounting` (in `crates/rally-core/src/publisher.rs`) has:

- **identity:** `version`, `request_id`, `session_id`, `parent_session_id`, `created`, `completed`,
  `latency_ms`, `purpose` (`primary`, `compaction`, `precompute`), `status` (`completed`,
  `cancelled`, `interrupted`, `failed`);
- **model:** `provider`, `model`, `variant`, `agent`, `credential` (the account *label*, never a
  value);
- **sizing:** `estimate.anchor_measured`, `estimate.remainder_estimated`, `estimate.prompt`,
  `estimate.measured_prompt`, `estimate.output_limit`, `estimate.context_limit`,
  `estimate.ceiling`;
- **decisions:** `compaction.due_reason`, `compaction.precompute_trigger`,
  `hooks.{tools,messages,system_parts}_{before,after}`, `hooks.tools_remapped`,
  `hooks.result_override`, `hooks.http_hook`;
- **usage:** `tokens.{uncached_input,cached_input,cache_creation,output,reasoning,total_reported}`,
  `token_semantics.{input_excludes_cache,source}`, `cost`, `pricing`, `catalog_cost`;
- **retry:** `retry.attempt`, `retry.fallback_from`, `retry.router_switch`.

### The four measurement states

`Measurement<T>` is `Reported(T)` / `Estimated(T)` / `Unknown` / `Missing`.

- A **reported zero** is `Reported(0)`, never `Missing`: `classify_cost` keeps a zero cost even when
  the catalog would charge more.
- **Missing** and **Unknown** are never read as zero: no usage row means the token fields are
  `Unknown`, and a provider whose input-total semantics are not established gets
  `token_semantics.input_excludes_cache = null` (UNKNOWN) instead of a guess.
- Provider token components (`input`, `cache.read`, `cache.write`, `output`, `reasoning`) are stored
  exactly as rally's protocol mapping produced them, and no provider-reported total is added, so
  components and a total are never double counted (`total_reported` is `Missing` because rally's
  `TokenUsage` has no total).
- Bedrock is marked UNKNOWN (its input total may already include cache tokens; audit-core §H).

### Idempotency

The record's key is `request-accounting:<session>:<request-id>` in rally's own `kv` store, and a
write is an upsert. A request id is `primary:<assistant message>:<attempt>`, `precompute:<session>:<anchor>`
or `compaction:<session>:<trigger>:<created ms>`. A retry of the same assistant message gets a new
attempt number, a retried or replayed write of the same attempt replaces the row, and records are
pruned to the newest `REQUEST_ACCOUNTING_MAX_PER_SESSION` (500) per session on write.

### Where it is stored

In rally's existing SQLite database, the `kv` table, one JSON value per request. No new table and
no new column: the live event path projects events into session/message tables and does not retain
raw event rows, and envelope metadata is only persisted for `session.step.started`; the kv table is
rally's existing key-value storage and is where bounded derived state already lives.

### How it is exposed

- `rally usage --json`: the usage report's existing fields keep their shape and
  `requestAccounting` is added (an array; empty when telemetry is off). `--since` and `--provider`
  filter the records too.
- A `tracing::debug!` line on target `rally::request_accounting` with ids, provider, model, status,
  estimate/measured prompt, limits, ceiling, cost and pricing -- no prompt text, no tool output, no
  credential value.
- `telemetry.request_accounting` config flag, default **on**; `false` is the rollback.

### Where the values are captured

- **Primary requests** (`crates/rally-core/src/runner.rs`): `request_with_size` returns the sizing
  decisions beside the request (the request itself is unchanged); the attempt loop records the
  model, credential label, hook deltas (counts before/after `shape_primary`), compaction reason,
  precompute trigger and retry/fallback state. After the attempt it reads the projected assistant
  row (`session_message.data`) for tokens and cost, and only when the attempt is terminal for that
  message, so a reused message is never counted twice.
- **Compaction and precompute** (`crates/rally-core/src/compaction.rs`): the `Run` records the final
  request's estimate, output limit, context limit, budget, trigger and hook deltas in `prepare`, and
  the run's accumulated spend in `finish_accounting`.

## Files changed

- `crates/rally-core/src/publisher.rs` -- record types, kv storage/read/prune, token semantics,
  debug log, unit tests.
- `crates/rally-core/src/runner.rs` -- `request_with_size`, attempt instrumentation, assistant-row
  read, status mapping, unit tests.
- `crates/rally-core/src/compaction.rs` -- `Run` accounting, `precompute` returns whether it started.
- `crates/rally/src/commands/usage.rs` -- `requestAccounting` in `--json`, test.
- `crates/rally-config/src/schema.rs`, `normalize.rs`, `fold.rs` -- the `telemetry.request_accounting`
  flag and its test.

## Tests and results

Commands run from the worktree root, with the documented `TMPDIR`:

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-config` -- **ok**: 166 lib tests, 4
  `agent_instructions_decode`, 19 `cli`, 44 `config`, 1 `instruction_fallback`; 234 passed,
  0 failed.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-storage` -- **ok**: 3 lib, 4 `native`, 14
  `part_rows`, 4 `projector`, 27 `stored`; 52 passed, 0 failed.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-storage` -- rally-core's 398 lib
  tests pass (including the new accounting tests) and every integration binary up to
  `team_collaboration_runtime` passes; `team_collaboration_runtime::workers_consume_peer_messages_to_finish_a_scoped_task`
  fails on its own 30-second coordination timeout (`Elapsed(())`, 32.0 s). The same test passed
  standalone at 28.55 s and failed standalone at 32.15 s, so it is timing-sensitive and sits at
  its bound; no other test failed. cargo stops at the first failing binary, so the binaries
  after it did not run in that invocation.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-storage --no-fail-fast` --
  **ok**: every rally-core binary passed, including `team_collaboration_runtime` (1 passed,
  21.29 s this time), and rally-storage passed 52 tests. The earlier timeout is therefore a
  load-sensitive flake at the test's 30 s bound, not a deterministic failure.
- `cargo check -p rally-core` -- **ok**.
- `cargo check -p rally` (the `usage --json` change) -- **ok**.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally --bin rally json_keeps_the_report` -- **ok**:
  1 passed, 0 failed, 128 filtered out.

The audit's caveat applies: these counts are this run's, and the team-runtime test is flaky at
its timeout, not a regression proof either way.

## Review corrections (fix round, 2026-12-10)

An independent review of the HO-37 + HO-38 work found the issues below; this round fixed them.
No prompt, tool set, model choice, permission or threshold changed. HO-38-related items are
recorded in phase 103 too.

| # | Finding | Correction |
|---|---|---|
| 1 | Bedrock was matched only as `bedrock` | `token_semantics` matches `bedrock` and `amazon-bedrock` and is called with the route metadata key; a test covers both ids |
| 2 | No records for title, generate or warming requests | `RequestPurpose::{Title,Generate}`; `title.rs` records each title attempt, `generate.rs` each session generation, and warming is labelled `warming` |
| 3 | `--json` read a 10k page in key order, newest could vanish | The prefix is read in SQL, filtered by `created`/provider and ordered newest-first, bounded by the global cap; writes prune globally as well |
| 4 | Ledger and accounting rows outlived sessions, no global cap | `prune_kv_prefix` caps `usage.aux:` and `request-accounting:` at 10 000 rows each; session removal deletes both prefixes |
| 5 | Malformed auxiliary token fields defaulted to zero | A row missing any component is skipped with a debug log; its spend stays in the unattributed remainder |
| 6 | A cost with no catalog price was labelled `Reported` | `PricingSource::Unknown` |
| 7 | The flag was tested only for its default; whole-object fold | `request_accounting` folds per field (a later `telemetry: {}` cannot re-enable it); the mock-provider test covers `false` |
| 8 | Anchor labelled `Estimated`, computed limits `Reported` | `estimate_prompt_provenance` says whether the anchor is real: it is `Reported` only then; output limit and ceiling are `Estimated` |
| 9 | `latency_ms` included tool execution | Renamed `duration_ms`, documented as the attempt's wall time including tools |
| 10 | Any cancelled token recorded `Cancelled` | The coordinator's `Reason` decides: only `User` is `Cancelled`; shutdown, supersession and inactivity are `Interrupted` |
| 11 | A kill mid-request lost the record | A `started` row is written before the attempt and replaced by the terminal record under the same request id |
| 12 | Warming and explicit generation both recorded source `generate` | Warming passes `warming` through a source-aware generator method |
| 13 | The reconciliation test hand-wrote the primary half | It now projects `StepStarted`/`StepEnded` through the real event path and asserts three records for three requests with unique ledger keys |
| 14 | No scripted request test | `crates/rally-core/tests/request_accounting.rs` runs a mock-provider step and asserts estimate, hooks, tokens, cost and status |
| 15 | Text output always appended `By source` | Printed only when an auxiliary source exists |
| 16 | The remainder was bucketed at `session.time_updated` | Explicit unknown time (0), excluded from day buckets, kept in totals |
| 17 | An unrelated `InboxEnqueued` formatting hunk | Reverted |
| 18 | One record per compaction run with `retry.attempt = 1` | Documented as one record per run; `retry.attempt` is the number of model sends summed |

Targeted reruns after the corrections: `cargo test -p rally-core --lib request_accounting_tests`
(7 passed), `cargo test -p rally-core --test warming_engine` (1 passed) and
`cargo test -p rally-core --lib auxiliary_usage_reconciles_with_session_totals` (1 passed).

### Re-review: router switch reusing the assistant message

A router switch that reuses the assistant message (`fresh_assistant = false`, the common
pre-output failure) reset the attempt number, so the fallback's terminal write reused
`primary:<assistant>:1` and overwrote the failed attempt's record: two model requests collapsed
into one. The reset now happens only when the assistant message is actually replaced; while the id
is unchanged the attempt number keeps counting, so every request keeps its own record.

Regression test: `crates/rally-core/tests/request_accounting.rs` configures
`router.chain = ["mock/m2"]`, makes the mock return a 429 on the first model, and asserts two
primary records with distinct request ids, one `Failed`, and one carrying
`router_switch`/`fallback_from`. Mutation check: re-introducing the reset makes the test fail
(distinct ids 1 instead of 2); with the fix it passes.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core request_accounting` -- **ok**: lib
`request_accounting_tests` 7 passed, integration `request_accounting` 1 passed.

## Phase 0 validation round (2026-12-11)

### Coverage matrix, verified from code and runtime tests

| Physical request path | Accounted? | How it is proven / where it lives |
|---|---|---|
| Normal step | Yes, one record per attempt | the attempt loop in `runner.rs`; the mock-provider test |
| Failed attempt | Yes, status `failed` | status from the outcome and the coordinator reason |
| Interrupted / cancelled | Yes, `interrupted` / `cancelled` | `coordinator::Reason`: only `User` is a cancellation |
| Router fallback | Yes, a distinct request id per attempt | the switch scenario in `tests/request_accounting.rs` (fixed in the re-review) |
| Compaction sends | One record per run, `coverage.per_send = false`, `coverage.sends` = model sends summed | `Run::finish_accounting` |
| Discarded background summary | A `started` row is written before the summary; an aborted run leaves it visible | `Run::begin_accounting`; an abort cannot write a terminal row |
| Cache warming | Yes, `RequestPurpose::Warming` | `tests/warming_engine.rs` |
| Title generation | Yes, `RequestPurpose::Title` | the mock-provider test |
| Subagent requests | Yes, a primary record in the child's own session | `tests/team_collaboration_runtime.rs` |
| Reviewer requests | Same primary path (no reviewer in the scripted team fixture) | code path only |
| Credential attribution | Missing for auxiliary requests; stated in `coverage.missing`, never guessed | `begin_auxiliary_request`, `finish` |

The record now states its own coverage: `coverage.sends` (physical sends summed), `coverage.per_send`
(false for a compaction run) and `coverage.missing` (named unobservable fields: `credential`,
`tokens`, `cost`, `measured_prompt`). A reader never has to infer that from silence.

### Measurement states

- `Reported(v)` -- the provider or the session row reported it. A reported **zero** stays `Reported(0)`.
- `Estimated(v)` -- rally computed it (character estimate, output limit, ceiling, catalog price).
- `Unknown` -- the field exists but its meaning is not established (Bedrock input total; a terminal
  request with no usage row).
- `Missing` -- the source did not provide it at all (a still-running reused assistant row; an
  unset credential label).

No state is ever read as zero; only `Reported(0)` is zero.

### Retention

The caps bound `kv` growth (500 records per session, 10 000 rows per prefix), but eviction used to
delete rows outright. `prune_kv_prefix` now returns the aggregate of the rows it deletes (rows,
cost, token components, source/purpose counts, oldest/newest) and the caller merges it into a
rollup: `request-accounting-rollup:` (global) plus `request-accounting-rollup:<session>`, and
`usage.aux-rollup:` for the auxiliary ledger. `rally usage --json` reports
`requestAccountingRollup`, `requestAccountingTruncated`, `auxiliaryUsageRollup` and
`auxiliaryUsageTruncated`; the text output warns when history was trimmed. Session removal deletes
the session's records, its ledger rows and its own rollup; the global rollups stay.

Tests: a long-running session past the per-session cap, a three-session workload past the global
cap, a database reopen (restart), a duplicate request id, a duplicate auxiliary event, and the
eviction rollup itself in the storage layer.

Final full run on the corrected tree:
`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-backend -p rally-storage -p rally-config --no-fail-fast`
-- **all green**: rally-core 400 lib tests, every integration binary (including
`request_accounting`, `warming_engine` and `team_collaboration_runtime`), rally-backend,
rally-storage and rally-config all passed with 0 failures.

Files touched in the correction round (beyond the original list): `crates/rally-core/src/session.rs`
(session-removal cleanup), `crates/rally-core/src/title.rs`, `generate.rs` and `warming.rs`
(auxiliary accounting), `crates/rally-core/src/provider_usage.rs` and
`crates/rally-schema/src/event.rs` (HO-38 corrections),
`crates/rally-core/tests/warming_engine.rs` (updated for source `warming`) and the new
`crates/rally-core/tests/request_accounting.rs`.

## Limitations within the file boundary

- Title and `generate`/warming requests live in `title.rs` and `generate.rs`, which are outside this
  task's ownership; they are not instrumented here (HO-38 owns auxiliary attribution).
- The session row does not preserve whether a cost was provider-reported or catalog-priced; the
  record stores the value with `pricing = unknown` when the two cannot be distinguished, and a
  separate catalog estimate.
- Compaction records the request budget in `ceiling` (which equals the ceiling except on an
  overflow compaction, where the budget is deliberately shrunk).
