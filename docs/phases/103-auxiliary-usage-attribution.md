# Phase 103 — Auxiliary usage attribution

- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Task:** HO-38 in `plan/harness-optimization/optimization-workstreams.md`
- **Builds on:** HO-37 (request accounting), phase 101.
- **Note on the number:** `103` was already used by `103-free-models-without-an-env-var.md`. Per `AGENTS.md` ("the number is a label, not an allocation"), the two files coexist and neither is renumbered.

## What changed

`UsageRecorded` was the only record of auxiliary model spend (compaction, precompute, warming/generate, title), and it carried no provider or model. The projector folded it into `session_v2` totals, but `provider_usage::query_records` read only `session_message` rows of type `assistant`, so `rally usage` and the TUI `/usage` could not attribute that spend. The session footer and the usage dashboard could disagree by exactly it.

The change closes that gap without a second report:

1. **The event carries attribution.** `SessionEvent::UsageRecorded` gains three optional fields (`providerID`, `modelID`, `accountLabel`). They are `#[serde(default)]` and skipped when absent, so old events decode unchanged and old JSON is unchanged.
2. **Writers fill what they know.** `compaction.rs` records the summary model (`precompute` when it is a held background summary, `compaction` otherwise); `generate.rs` records the session-generation model; `title.rs` records the title model. `accountLabel` is left unset at every one of these sites: the serving key is chosen later by the router/scheduler, and a guess would be worse than an honest gap.
3. **The projector keeps a ledger.** In the same transaction that adds a `UsageRecorded` event to the session totals, `rally-storage/src/projector.rs` writes one `kv` row keyed `usage.aux:<session>:<event id>` with the source, provider, model, account label (if any), cost and tokens. The key carries the durable event id, so a replayed or retried projection cannot count the same request twice. No new table and no migration.
4. **The report reads it.** `provider_usage` now reads the ledger alongside assistant messages and returns auxiliary rows attributed to their provider/model. A row with no provider is reported under the explicit `unattributed` provider, never under a guessed one. All-time reads also recover auxiliary spend recorded before the ledger existed as a per-session remainder against `session_v2` totals; ranged reads do not, because a lifetime total cannot be split by time.
5. **Surfaces.** `rally usage` prints a `By source` block and labels the unattributed provider; `--json` adds a `sources` array (existing fields unchanged). The TUI Limits view labels the unattributed bucket instead of calling it a connected account.
6. **Reconciliation test.** A fixture session with one assistant step, one attributed auxiliary request and one pre-attribution auxiliary request asserts that the summed provider rows (including auxiliary sources) equal the session totals for cost and every token field, that each request appears once, and that a total with no ledger row is reported as unattributed only on an all-time read.

## Files changed

- `crates/rally-schema/src/event.rs` — optional attribution on `UsageRecorded`; backward-compatibility and round-trip tests.
- `crates/rally-core/src/compaction.rs` — source `precompute` vs `compaction`, provider/model from the summary model.
- `crates/rally-core/src/generate.rs` — provider/model of the session generation.
- `crates/rally-core/src/title.rs` — provider/model of the title attempt.
- `crates/rally-core/src/provider_usage.rs` — ledger read, `SourceTotals`, `UsageData`, `query_usage` / `query_usage_filtered`, unattributed bucket and all-time remainder, reconciliation test.
- `crates/rally-storage/src/projector.rs` — the auxiliary ledger write and `AUX_USAGE_PREFIX`.
- `crates/rally-tui/src/ui/usage_view.rs` — unattributed label in the Limits view and its test.
- `crates/rally/src/commands/usage.rs` — source block, `sources` JSON key, unattributed label, tests.
- `crates/rally-core/tests/session_generate.rs` — the existing exact-JSON assertion updated for the two new optional fields. This file was not in the task's ownership list; it is a test of the behavior this change altered and it failed without the update. Disclosed here rather than left red.

No change was made to `runner.rs`, `publisher.rs`, `rally-config`, `rally-eval`, `Cargo.toml`/`Cargo.lock` or `plan/` *at the time of this phase*; the later review-fix round (below) did touch some of them.

## Tests run and results

All with `TMPDIR=/var/tmp/rally-tmp`.

- `cargo test -p rally-core -p rally-backend` — **pass**. rally-core: 399 lib tests passed; every integration binary passed (account scheduler, compaction, e2e, goal, history, session generate, team collaboration runtime, …); rally-backend passed.
- `cargo test -p rally-tui` — **pass**: 905 passed, 0 failed, 5 ignored.
- `cargo test -p rally` — **pass on rerun**. First run: 131 lib, acp 4, connect 9 passed, then `tests/e2e.rs::run_stopped_by_a_signal_cancels_and_exits_at_once` failed on a wall-clock assertion (`took 2.190884954s`) while the machine was compiling other work. The same binary passed 9/9 on rerun, and the full suite then passed (unit 131, acp 4, connect 9, e2e 9, golden 2, heap dump 4, remote 4, upgrade 12, web UI 2).
- `cargo test -p rally-storage -p rally-schema` (extra, both crates changed) — **pass**: schema 12 + 11 legacy, storage 3 + native 4 + part rows 14 + projector 4 + stored 27.
- Targeted: `cargo test -p rally-core --lib auxiliary_usage_reconciles_with_session_totals` — **ok**.

## Limits

- **No credential attribution for auxiliary rows.** The three owned call sites know the model, not the serving key. `aggregate`'s existing single-account fallback can still label such a row when the provider has exactly one account; that fallback predates this change and is documented there.
- **Historical rows.** Auxiliary spend from before this change has no ledger row. It is visible only as an all-time per-session remainder; ranged dashboard reads cannot recover it. Per-field negative remainders (rows exceeding totals) are clamped and contribute nothing.
- **The TUI shows totals, not source buckets.** `UsageRecordRow` (rally-server) and the TUI's own `api::types::UsageRecord` are outside this task's ownership, so the source dimension cannot cross the API boundary yet. The dashboard does get the corrected provider totals and the unattributed label.
- **`generate` is one bucket for warming and goal judging.** Both call `session_generate`, which is the only writer of source `generate`; splitting them needs a source parameter at the call sites, which were not in scope.
- **The ledger grows one `kv` row per auxiliary request.** No pruning was added: pruning would silently drop history from the dashboard. This is a bounded-but-unbounded-over-time cost, recorded as a follow-up.
- **Bedrock token semantics were not touched.** They remain `UNKNOWN` (audit-core §D2); no guess was encoded.
- **One stale comment left in place.** `crates/rally-backend/src/rally_usage.rs` still says "per assistant message"; that file was only conditionally owned and the API report needed no code change. It is a documentation follow-up, not a behavior claim.

## Review corrections (fix round, 2026-12-10)

The HO-37 + HO-38 review's HO-38-related items, all fixed (details in phase 101's correction table):

- **#2 title/generate records:** title and generate requests now also produce `RequestAccounting`
  rows (`RequestPurpose::Title`/`Generate`), so auxiliary spend is visible in both the usage ledger
  and the request record.
- **#4 retention:** `usage.aux:` rows are capped at 10 000 by `prune_kv_prefix`, and session
  removal deletes both `usage.aux:` and `request-accounting:` rows for that session.
- **#5 malformed rows:** an auxiliary row missing a token component is skipped, never reported as
  zero usage; its spend remains in the all-time unattributed remainder.
- **#12 warming source:** warming pings now record source `warming` instead of `generate`.
- **#13 reconciliation test:** the primary half is projected through `StepStarted`/`StepEnded`
  instead of hand-written, and the test asserts three records for three requests with unique ledger
  keys.
- **#16 remainder time:** the unattributed remainder carries an explicit unknown time (0) and is
  excluded from day buckets, so historical spend cannot chart on the wrong day.
- **#17 formatting hunk:** the unrelated `InboxEnqueued` re-format in `rally-schema/src/event.rs`
  is reverted.

## Phase 0 validation round (2026-12-11)

- **Eviction rollup.** The auxiliary ledger is capped at 10 000 rows; eviction now aggregates what it
  deletes into `usage.aux-rollup:` instead of dropping it. `rally usage --json` exposes
  `auxiliaryUsageRollup` and `auxiliaryUsageTruncated`, so a trimmed ledger is never mistaken for a
  smaller one. Session totals remain authoritative and the all-time remainder still reconciles them.
- **Duplicate events.** A replayed auxiliary event writes one ledger row (keyed by the durable event
  id); tested in `rally-storage`.
- **Warming source.** Warming pings are `RequestPurpose::Warming` as well as `UsageRecorded` source
  `warming`.
- **Malformed rows.** A ledger row missing a token component is skipped, never zeroed; its spend
  stays in the unattributed remainder.
- **Remainder time.** The unattributed remainder carries an explicit unknown time (0) and is
  excluded from day buckets, so it cannot chart on the wrong day.
