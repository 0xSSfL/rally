# Phase 0 report — measurement foundation

- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization` (base `cd02d1e`, same as `main`)
- **Scope:** HO-37, HO-38, HO-39. HO-40 and baseline A are not started. HO-05 was inspected but is out of scope.
- **State:** implemented locally, uncommitted, reviewed. No live-model benchmark has been run.
- **Plan:** [roadmap.md](roadmap.md) · [optimization-workstreams.md](optimization-workstreams.md) · [benchmark-and-evaluation.md](benchmark-and-evaluation.md)

## 1. Implemented tasks

| ID | Task | State |
|---|---|---|
| HO-37 | Per-request accounting telemetry | Implemented, reviewed, unit + integration tested |
| HO-38 | Auxiliary usage attribution | Implemented, reviewed, integration tested |
| HO-39 | Reproducible evaluation framework | Implemented as `crates/rally-eval`, reviewed, mocked runs verified |
| HO-40 | Paired A/B protocol | Not started |
| Baseline A | Current-behaviour baseline | Not run (needs live expenditure and owner approval) |

Phase 0a (accounting) is complete. Phase 0b has its harness but not its protocol or baseline, so Phase 0 has not exited.

## 2. Changed files and modules

Tracked changes (uncommitted):

- `crates/rally-config/src/{schema,normalize,fold}.rs` — the `telemetry.request_accounting` flag.
- `crates/rally-core/src/publisher.rs` — the request-accounting record, storage, pruning and `--json` read.
- `crates/rally-core/src/runner.rs` — record creation per attempt, provenance, terminal status, router fallback identity.
- `crates/rally-core/src/compaction.rs` — compaction records and their purpose/source.
- `crates/rally-core/src/{title,generate,warming}.rs` — title, generation and warming purposes and sources.
- `crates/rally-core/src/provider_usage.rs` — auxiliary ledger aggregation, source buckets, unattributed remainder.
- `crates/rally-core/src/session.rs` — deletion of the two kv prefixes with the session.
- `crates/rally-storage/src/projector.rs` — the auxiliary ledger row in the same transaction as session totals.
- `crates/rally-schema/src/event.rs` — optional provider/model/account on `UsageRecorded` (old rows still decode).
- `crates/rally/src/commands/usage.rs`, `crates/rally-tui/src/ui/usage_view.rs` — the source buckets in the CLI and TUI.
- `crates/rally-core/tests/{request_accounting.rs, session_generate.rs, warming_engine.rs}`.
- `Cargo.lock` (new workspace member).

New: `crates/rally-eval/` (lib + bin, manifests, fixtures for nine categories, mocked provider, adapters, golden report schema).

Records: `docs/phases/101-request-accounting-telemetry.md`, `102-evaluation-framework.md`, `103-auxiliary-usage-attribution.md`.

## 3. Architectural decisions

- **No new database, table or parallel store.** Request records use rally's own `kv` table; auxiliary attribution extends the existing session event and projection path.
- **Write-time attribution, not a second report.** The projector writes one ledger row per `UsageRecorded` in the same transaction as the session totals, keyed by the durable event id with `ON CONFLICT DO NOTHING`, so replay cannot double count.
- **A record per attempt, keyed by request id.** A router fallback is a distinct request with its own id; the failed attempt is never overwritten.
- **Measurement is typed, not numeric.** Missing telemetry is not zero.
- **The eval harness is a standalone crate** that drives the real `rally` binary through its non-interactive path; no runtime crate depends on it.
- **Verifier isolation is enforced, not assumed.** Protected fixture files are hashed, restored before grading, and a tamper forces a failure; the verifier is copied first and the copy hashed.
- **Credentials never outlive a task.** The isolated HOME is removed by a `Drop` guard on every exit path.

## 4. Accounting schema and semantics

`RequestAccounting` (per request): request id; session, parent and team/task identity where known; agent role; provider, model and credential label when known; request purpose (`Primary`, `Compaction`, `Precompute`, `Title`, `Generate`, `Warming`); start/end timestamps and `duration_ms` (attempt wall time, including tool execution); `Measurement` values for estimated and measured prompt, output limit, context limit and ceiling; compaction due reason; precompute trigger; hook deltas as counts; token components (uncached input, cached input, cache creation, output, reasoning); `token_semantics`; cost with `PricingSource`; retry and router-switch information; terminal status from the coordinator's reason.

`Measurement` is `Reported(v)`, `Estimated(v)`, `Unknown` or `Missing`. A reported zero is `Reported(0)`. A terminal request with no usage row is `Unknown`; a still-running reused row is `Missing`. Components are recorded without a synthetic total, so a provider total and its parts are never added together. Provider semantics are preserved: Bedrock cache-token meaning stays `UNKNOWN` under both the `bedrock` and `amazon-bedrock` ids.

## 5. Attribution rules

- Auxiliary spend is attributed to the provider/model that produced it at write time; a credential label is recorded only when the writer actually knows it, never guessed.
- Source buckets: `primary`, `compaction`, `precompute`, `generate`, `warming`, `title`. `generate` and `warming` are separated by the caller.
- Pre-ledger historical rows are recovered only as one all-time per-session remainder in an explicit `unattributed` bucket; ranged reads cannot split a lifetime total, so they show nothing rather than inventing an attribution.
- Rows missing a token component are skipped (with a debug log), not reported as zero.
- Session totals remain authoritative; the per-provider rows reconcile against them in a test that projects the real event path.

## 6. Automated test results

| Command | Result |
|---|---|
| `cargo test -p rally-core -p rally-backend -p rally-storage -p rally-config --no-fail-fast` | Green: rally-core 400 lib tests plus every integration binary (including `request_accounting`, `warming_engine`, `team_collaboration_runtime`), rally-backend, rally-storage, rally-config; 0 failures |
| `cargo test -p rally` | Green: 131 unit + 4 acp + 9 connect + 9 e2e + 2 golden + 4 heap dump + 4 remote + 12 upgrade + 2 web UI; 0 failures |
| `cargo test -p rally-tui` | 905 passed, 5 ignored |
| `cargo test -p rally-eval` | 30 unit + 4 adapter + 3 mocked end-to-end + 2 report schema; 0 failures |
| `cargo test --workspace --no-fail-fast` | Two runs, not fully green: 4 then 1 failures, all `crates/rally/tests/upgrade.rs:57` `ETXTBSY` ("Text file busy", a binary-overwrite race under parallel load) plus once `local_providers` (LM Studio bearer). Each failing target passes in isolation (upgrade 12/12, lmstudio 1/1) |

No single fully green workspace run was recorded because of that known ETXTBSY race. The failures are environmental and reproduce in neither target when run alone; they are reported here rather than hidden.

## 7. Known telemetry limitations

- The credential label is often unset: title/generate/compaction writers do not know the serving account, and it is left empty rather than guessed.
- Pre-ledger auxiliary spend is only an all-time remainder; ranged reports omit it.
- Bedrock cache-token semantics are UNKNOWN and deliberately not normalised.
- A compaction record is one per run (several model sends summed); `retry.attempt` is the number of sends.
- A restart in the middle of a request replaces the `started` row only when the process survives to write the terminal record; a hard kill can lose it.
- The live-mode budget is a soft cap: checked before and charged after each invocation, so one invocation or a burst can overshoot (`granularity` is recorded in the report).
- No live-provider test exists for the team runtime or for teams (the team integration test uses a scripted provider).

## 8. Benchmark fixtures

`crates/rally-eval/datasets/tiny/manifest.json` pins nine tasks, one per required category: repository exploration, small code modification, multi-file implementation, debugging/test repair, independent code review, long-context execution, session recovery, multi-agent collaboration, retry/provider-failure handling.

Five run under the mocked provider today (exploration, small edit, multi-file, recovery with two invocations, retry after a scripted HTTP 500); four are prepared for live models only (debug/test repair, review, long context, team). Each fixture has `task.md`, a tiny synthetic repository, an independent `verify.sh` outside the agent workspace, and, where mocked, a `mock.json`. The dry run validates the manifest and every fixture without making a model call.

## 9. Baseline configuration (Baseline A)

Baseline A is the current behaviour with the Phase 0 instrumentation, no optimization flags: default router settings, default triage, default compaction, default tool surface, default permissions. It must be run with the same tasks, models, repository revision, permissions and budgets as every later comparison, with cache conditions recorded separately and failed attempts counted with their cost.

It has **not** been run. No baseline number exists in this report.

## 10. Instrumentation overhead

- **Model tokens:** zero by construction. The records are local metadata about a request; nothing is added to the prompt.
- **Local writes:** one `kv` upsert plus a bounded prune per request; one ledger row per auxiliary usage event, in the existing projection transaction.
- **Storage bounds:** 500 request records per session, 10 000 rows each for the `request-accounting:` and `usage.aux:` prefixes, both deleted with the session.
- **Exact byte and CPU cost:** not measured. The isolated database is deleted by design after each eval task, and a dedicated measurement run was not performed. It is bounded by the caps above; treat the exact figure as UNKNOWN.

## 11. Remaining prerequisites

1. HO-40: write the paired A/B protocol (metric and stopping rule per HO task).
2. D8: the owner's approval of models, task set, repetitions and budget for live runs.
3. Baseline A, run twice on the pinned task set, with the noise estimate and the auxiliary gap published.
4. Owner validation of this branch; then commit, push and PR (not done).

## 12. Proposed live benchmark budget (for approval, not yet run)

| Item | Proposal |
|---|---|
| Models | Two the owner names: one frontier, one cheap. No model is chosen here. |
| Tasks | The nine tiny-dataset fixtures plus the four live-only ones, pinned by manifest hash |
| Repetitions | 3 per task (stochastic runs) |
| Max tokens | 2,000,000 total |
| Max cost | USD 20 (adjust to current prices; the harness stops on either cap) |
| Max concurrency | 2 |
| Wall clock | 6 hours |
| Modes | `--mode live --live --budget <file>` only after approval |

No live run starts without the owner's explicit approval and the budget file.

## 13. Rollback instructions

- HO-37: set `telemetry.request_accounting` to `false` (no records are written).
- HO-38: display/accounting only; revert the commit (existing `rally usage --json` fields are unchanged).
- HO-39: delete `crates/rally-eval`; nothing in the runtime depends on it.
- Everything here is uncommitted: `git checkout -- <files>` plus removing the new crate restores the branch.

---

# Phase 0 completion round (2026-12-11)

## 1. Regression-test findings

Three targets failed in full runs: `rally --test upgrade` (`ETXTBSY` at `upgrade.rs:57`), `rally-core --test local_providers` (LM Studio "condition not reached in time" at `:183`), `rally-core --test permission_always` (once), and `rally-core --test team_collaboration_runtime` (`Elapsed(())` at `:398`, the 30 s settle deadline).

Evidence that these are infrastructure-related and pre-existing, not Phase 0 regressions:
- No Phase 0 product-code change is in the paths involved: `git diff --stat` is empty for `local_providers.rs`, `permission_always.rs`, `local_providers`/`catalog/local.rs`, `upgrade.rs` and `release.rs`. The only touched test is `team_collaboration_runtime.rs`, and the added lines (`:470-478`) run **after** the timeout that fails.
- The same flakes have a documented history: `docs/phases/47`, `58`, `65` and `87` record `local_providers` and `permission_always` failing under parallel load.
- The machine was under sustained external load (load average 9-15) from other worktrees building release binaries during every run.
- The failures are timeouts, not wrong assertions, and each target passes at other times: `local_providers` passed once, `permission_always` passed in isolation (12.44 s), and the team test passed at 21.29 s in an earlier run.

Conclusion: **cannot declare the workspace green in this environment**, but the failures are the documented load-sensitive flakes. Proposed separate fixes (need owner approval, not implemented): serialize the upgrade target (or run it with `--test-threads=1`), make the LM Studio test poll the same observable it asserts, and give the team test a deadline that survives load. Caveat: the post-timeout accounting assertion added to the team test has not executed in a passing run yet.

## 2. Accounting correctness and coverage

Verified by review and tests: one record per physical attempt (normal, failed, interrupted, router fallback with distinct ids); title, generate and warming purposes; compaction/precompute records (per run, sends summed, documented); a `started` row upserted to its terminal record; measurement states that keep reported zero, estimated, unknown and missing distinct; Bedrock cache semantics UNKNOWN under both provider ids. A subagent accounting assertion was added to the team runtime test (see the caveat above).

## 3. Retention-limit test results

The 500-per-session and 10 000-per-prefix caps are covered by tests: `a_long_session_keeps_a_rollup_of_evicted_records`, `a_multi_agent_workload_keeps_a_global_rollup`, `a_restart_keeps_records_and_rollup`, `a_duplicate_request_id_does_not_duplicate_or_evict` (`publisher.rs`), plus `pruning_keeps_an_aggregate_of_evicted_rows` and `a_duplicate_auxiliary_event_writes_one_ledger_row` (`rally-storage`). Eviction aggregates what it deletes, and the auxiliary rollup is exposed as `auxiliaryUsageRollup` with `auxiliaryUsageTruncated`, so a trimmed ledger is never mistaken for a smaller one. Session totals stay authoritative.

## 4. Measurement overhead

Deterministic mock-provider workload, 9 runs per arm, medians: wall 19.149 s (on) vs 18.759 s (off); CPU 20.953 s vs 19.151 s; max RSS 297 MB vs 312 MB. The paired difference is +0.318 s wall / +0.414 s CPU, sign test p = 1.0: **no timing difference is detectable** against a seconds-scale noise floor. Exact DB writes per run: 2 `request-accounting:` rows (2 925 B) + 1 `usage.aux:` row (237 B). The mock received 18 requests in both arms, and the 18 model-facing request bodies are byte-identical (`sha256 e8b5ae6c…46635`). Not measurable here: a sub-second bound, a direct storage microbenchmark, and cache/tokenizer effects.

## 5. HO-40 status

**Complete** (documentation): protocol in `benchmark-and-evaluation.md` §7.6-7.7, 39 of the 40 HO tasks decidable (HO-25 left open pending D1), template at `templates/paired-report.md`.

## 6. Baseline A identity

| Field | Value |
|---|---|
| Base commit | `cd02d1e0dd8032137c519df956a3dfd1287a1463` (same as `main`) |
| Tracked patch sha256 | `4d016413a2ae9d7bf88155139e9c7b434c4e040fe06be154257e41c55b7625d9` |
| Untracked snapshot sha256 | `05bd8507a37c0bcbeb5999e94f688c9286683aacc5134eb78eba47a58e6e2924` (83 files: `crates/rally-eval/`, `plan/harness-optimization/`) |
| Binary sha256 (`target/debug/rally`) | `8fbd16e4c5bc2246afe67559cec4428504f8ac92974256323ede3276b369ffc0` |
| Config fingerprint | `cf5dd0b7b67aa17d3083e30281cd19067b01185d4042f2116bde3dbe83181874` (sha256 of `rally.json` + `cli.json`, content never printed) |
| Dataset | `rally-tiny` 0.1.0, manifest sha256 `b832ecc191061c834d6ed08647cf61b04dff83a0aac70c99c8c772b7dec59601` |
| Adapter | `stub` 2.3.1 |
| Models (pilot) | `openai/gpt-6.2-sol` and `opencode/deepseek-v4.1-flash-free` |

Reproduction: check out the base commit, apply the tracked patch, add the untracked snapshot, rebuild, and verify the binary hash before any run.

## 7. Live pilot configuration (prepared, not run)

Two models × two tasks = four runs, in two invocations (one per model):

```
# derive the two manifests next to the dataset (fill real limits and prices at approval time)
cd crates/rally-eval/datasets/tiny
jq '.model.provider_id="openai" | .model.model_id="gpt-6.2-sol" | .model.pricing={input:$IN,output:$OUT,cache_read:$CR,cache_write:$CW,source:"provider tariff at approval"}' manifest.json > pilot-strong.json
jq '.model.provider_id="opencode" | .model.model_id="deepseek-v4.1-flash-free" | .model.pricing={input:0,output:0,cache_read:0,cache_write:0,source:"free tier"}' manifest.json > pilot-economical.json

# strong arm (bounded implementation + debugging), budget file:
# {"max_tokens":400000,"max_cost_usd":2.0,"max_concurrency":1,"max_wall_clock_s":3600}
cargo run -p rally-eval -- --mode live --live \
  --dataset crates/rally-eval/datasets/tiny/pilot-strong.json \
  --budget /var/tmp/pilot-budget-strong.json \
  --task multi-file-01 --task debug-01 --out /var/tmp/rally-pilot/strong

# economical arm, same tasks, budget {"max_tokens":150000,"max_cost_usd":0.5,...}
cargo run -p rally-eval -- --mode live --live \
  --dataset crates/rally-eval/datasets/tiny/pilot-economical.json \
  --budget /var/tmp/pilot-budget-economical.json \
  --task multi-file-01 --task debug-01 --out /var/tmp/rally-pilot/economical
```

Success criteria: the result JSON carries the full identity tuple; each run reconciles exactly or reports the partial delta; the strong arm passes both tasks; any failure is kept in the totals; the budget stop rule is respected. Estimated spend: at most USD 2.00 for the strong arm and USD 0.50 for the free arm, USD 2.50 total (the actual figure depends on the tariff). **No run starts without the owner's approval.**

## 8. Remaining blockers and owner decisions

1. Approve the pilot (models, tasks, tariff, token/USD caps) and, later, the full campaign (the rejected $20 / 2M-token figures are not authorization).
2. Approve the separate flake fixes (upgrade serialization, LM Studio observable, team deadline).
3. D1 (Obsidian model) is still needed for HO-25; D8 for the benchmark budget.
4. Owner validation of this branch before commit/push/PR.

---

# Live pilot round (authorized 2026-12-11)

Authorized scope: `openai/gpt-6.2-sol` (400 000 tokens / $2.00) and `opencode/deepseek-v4.1-flash-free` (150 000 tokens / $0.50) on `multi-file-01` and `debug-01`, one trial each, concurrency 1, one hour. Aggregate limits, not per-trial.

## Results

| Trial | Outcome |
|---|---|
| `opencode/deepseek-v4.1-flash-free` × `multi-file-01` | **PASS** (independent verifier, exit 0) |
| `opencode/deepseek-v4.1-flash-free` × `debug-01` | **NOT SCHEDULED** - explicit budget blocker |
| `openai/gpt-6.2-sol` × both | **NOT RUN** - no pricing in the catalog |

Trial 1 identity and usage: binary sha256 `8fbd16e4…69ffc0`, checkout `cd02d1e…`, adapter `stub` 2.3.1, model `opencode/deepseek-v4.1-flash-free`, pilot manifest sha256 `b43125d1…2cfe4`. Four model requests, one invocation, 135 s. Tokens: input 29 644, cache read 31 104, output 607, reasoning 93 (total 61 448). Cost $0.00 (free tier). Prefix prompt 14 666, accumulated 2 084. Tool calls: `edit` ×2, `read` ×3, `shell` ×1.

Trial 2 was refused before scheduling: `61 448 spent + 124 192 reserved > 150 000`. It made no requests and spent nothing; the verifier on the untouched fixture fails as designed (`expected 6, got -6`), and the trial is preserved as `interrupted`.

The Sol arm did not run: `rally api get /api/model` reports `cost: []` for `openai/gpt-6.2-sol`, so a conservative cost reservation is impossible and the harness refuses to spend. The owner must supply the tariff.

## Budget reconciliation

61 448 of 550 000 authorized tokens (11 %) and $0.00 of $2.50 were used by one trial. No overspend, no retry, and no fallback: the isolated `cli.json` sets `router.enabled=false`, and no other model appears in the result.

## Accounting finding (open)

Trial 1 reconciliation is **`mismatch` on cache-read**: the step-event JSONL reports 31 104 cache-read tokens while the provider usage report shows 0 (also input +131, output +10, reasoning +157). It is recorded, not reconciled away. This is either a provider-report gap or an attribution bug; it must be investigated before any campaign. It does not change the $0 cost under the free price, but it does change token accounting.

## Owner decisions recorded

- **D1:** the preferred initial Obsidian integration is explicit, opt-in, project-scoped, read-only retrieval through a controlled external bridge. Rally-owned operational state stays separate; future memory writes require explicit review and authorization; no access to personal or creative vaults. Not implemented in Phase 0.
- **D8:** explicit campaign-level authorization only (model, provider, token, expenditure, concurrency and duration limits). No standing authorization for unrestricted live evaluation.

## Proposed full Baseline A campaign (NOT approved)

The pilot's one successful free-model task cost 61 448 tokens. At that scale, 13 tasks × 2 models × 3 repeats = 78 trials is on the order of **4.8M tokens** (a hypothesis), above the 2M previously proposed; the USD figure for Sol cannot be estimated until its tariff is known.

Proposal, to be approved separately after the tariff is provided and the cache-read mismatch is explained: two models, 13 tasks, 3 repeats, concurrency 1, about 5M tokens per model and a USD cap derived from the tariff, 8 h, every attempt preserved including failures. This is a proposal, not an authorization.

---

# Regression-test stabilization (approved 2026-12-11)

Each cause was reproduced before changing its test; no timeout was raised as the only fix, no assertion was weakened, no test was skipped. Test-only changes: 51 insertions, 9 deletions in four test files. The frozen binary hash after the work is still `8fbd16e4…69ffc0`.

| Test | Cause (reproduced) | Fix | Evidence after |
|---|---|---|---|
| `rally --test upgrade` (`ETXTBSY` at `:57`) | On a cross-filesystem temp dir the hard link fails and the copy fallback stays open `O_WRONLY` for a 376 MB copy; a sibling test's fork inherits it and `execve` refuses | Copy to a private `.{name}.tmp-{pid}` and rename into place | 5 consecutive runs, 12/12 each |
| `local_providers` (LM Studio `:183`/`:305`) | The test waited on stored `discovered` state but asserted on the mock's request log; `clear()` could drop the probe's record | Wait on the same log entry the assertion reads (as the Ollama test does) | 5 consecutive full runs, 20/20 each |
| `permission_always` (unwrap at `:57`) | The request is registered only after `evaluate_hooked`; a fixed 100 ms sleep did not guarantee it under contention | Poll until the targeted request is registered, 30 s guard; assertion unchanged | 10/10 under 8 CPU hogs; 5 consecutive official runs |
| `team_collaboration_runtime` (settle timeout at `:398`) | ~20 model round trips in a debug build (~10.8 s idle) with only ~3× headroom; `await_idle` also waited on momentary idle states | Wait for the terminal observable the assertions read, then sweep coordinators idle; deadline 30 s → 180 s as a documented part of the fix | 106 s under 4 hogs; 5 consecutive runs 23.7-28.8 s |

Controlled full run afterwards: `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` → **237 test binaries `test result: ok`, 0 FAILED**. The earlier failures in this report are kept as history: they were load-sensitive and pre-existing, and are now fixed at their causes rather than skipped.

## Baseline A build identity (completed)

- **Toolchain:** rustc 1.100.1 (2026-11-25), cargo 1.100.1 (2026-11-05), Arch Linux package `1:1.100.1-1`.
- **Platform:** Linux 7.3.7-arch1-1 x86_64.
- **Build configuration:** `cargo build -p rally` (dev profile; `debug = "line-tables-only"`, dependency debug off). Not a release build, so the binary is identified by its SHA-256, not by a release tag.
- **Execution settings (pilot):** non-interactive, standalone server, `--auto`, concurrency 1, router disabled in the isolated `cli.json`, adapter `stub` 2.3.1.
- **Adapter distinction:** `stub` is the external-benchmark adapter used for the report's provenance tuple; the live path actually exercised is rally's native fixture runner (`rally run --format json` against a copied fixture workspace). No Terminal-Bench or SWE-bench adapter was used, and none is implemented beyond its refusing stub.
- **Reproducibility caveat:** bit-for-bit reproducible builds have not been demonstrated. The identity is reproducible as "base commit + tracked patch + untracked snapshot", and the binary is verified by hash, not rebuilt deterministically.

---

# Accounting reconciliation, pricing and campaign sizing (2026-12-12)

## Accounting discrepancy: root cause

Record: `docs/phases/105-pilot-accounting-reconciliation.md`.

| Field | Cause |
|---|---|
| input +131, output +10, reasoning +157 | **Scope mismatch, not a provider gap.** `rally usage` includes the title request's auxiliary usage; the step-Event JSONL counts only `step_finish` events. The 131/10/157 are exactly the title record. |
| cache read 31 104 vs 0 | **A rally-eval reader defect.** The report read `tokens.cache_read` while `TokenTotals` serializes `cacheRead`. The provider delta was actually +31 488 (steps 31 104 + title 384). |
| cache write 0 vs 0 | No discrepancy; the same reader bug was unobservable. |

The four primary `RequestAccounting` records sum exactly to the JSONL, and title (131/10/157/384) is exactly the report delta. The adapter reads `prompt_tokens_details.cached_tokens` and DeepSeek documents `prompt_tokens = prompt_cache_hit + prompt_cache_miss` with `reasoning_tokens` inside `completion_tokens` (primary docs, cited in the record); the mapping is correct under those semantics. No telemetry is missing, no duplicate aggregation, no cumulative-vs-incremental error.

**Fix:** `crates/rally-eval/src/accounting.rs` reads `cacheRead`/`cacheWrite` and still accepts snake_case. Regression test `usage_report_cache_fields_are_read_from_camel_case`. Guards added in `docs/phases/105`: `usage_report_token_fields_are_camel_case_on_the_wire` (rally-core) and a sanitized usage-only DeepSeek fixture (`deepseek_usage_maps_cache_hits_without_double_counting`, rally-ai). The frozen binary hash is unchanged (`8fbd16e4…69ffc0`) because the defect was in the eval crate, not the runtime.

**Reprocessable:** yes. Both usage snapshots and all records are embedded in the pilot result, so the corrected reconciliation is identical to the JSONL on every field. No rerun is required for correctness; a bounded **mocked** rerun is only needed to see the automatic reconciliation go green.

## GPT-6.2 Sol pricing

- The resolved `openai/gpt-6.2-sol` is the **ChatGPT/Codex subscription route** (`https://chatgpt.com/backend-api/codex`, `chatgpt-account-id`), which is why the catalog returns `cost: []`. API prices must not be treated as the bill on that route.
- Official API list prices (primary docs, 2026-12-12): input $2.00, cached input $0.10, cache writes $2.50 (30 min) / $5.00 (12 h), output $10.00 per million; >272K input doubles input and cache and multiplies output by 1.5. The route supports Chat Completions, Responses and Batch; reasoning cannot be set to `none`.
- `rally-eval` now carries an explicit, provenance-tagged pricing override: `pricing.provenance` (source, route, date, basis), optional tiers that must be declared with provenance, cache-write tokens charged once at the write rate, and a per-result `cost_kind` of `actual_charge`, `api_equivalent_estimate` or `unknown`. API-equivalent pricing on a subscription route is refused unless `allow_api_equivalent_estimate: true` is set, and then the result says the actual charge is not known. 14 new tests.
- Pilot manifests prepared outside the repo: `/var/tmp/rally-pilot/pilot-sol.json` (official prices as an API-equivalent estimate, opt-in recorded) and `pilot-economical-250k.json`.

## Remaining pilot configuration (awaiting approval)

| Trial | Status |
|---|---|
| DeepSeek × `multi-file-01` | done, PASS (61 448 tokens) |
| DeepSeek × `debug-01` | needs the aggregate cap raised to 250 000 (61 448 + 124 192 = 185 640 fits) |
| Sol × `multi-file-01`, Sol × `debug-01` | needs approval; the $2.00 cap is an API-equivalent estimate, not a charge |

## Minimum Baseline A campaign (sizing in campaign-sizing.md)

- **Deterministic fixtures (mocked; never counted as live trials):** `exploration-01`, `edit-01`, `multi-file-01`, `recovery-01` (2 invocations), `retry-01`, plus `tamper-01`.
- **Live tasks:** `debug-01`, `review-01`, `long-context-01`, `team-01`.
- Corrected arithmetic: 78 trials × 61 448 = 4 792 944, i.e. **4.79M combined**, 2.40M per model; "5M per model" would be 10M combined. The 61 448 figure is one observation, not an estimate (H).
- Recommended minimum: 2 live tasks (`long-context-01`, `debug-01`) × 1 pinned model × 3 repeats × 2 arms = 12 A runs (24 with the B arm) ≈ 737 376 / 1 474 752 tokens (H). At 2 tasks this is underpowered for success rate, so the protocol's rule applies: report direction, do not rank by CPS, do not ship on it alone.

## Obsidian amendment

Planning only: `notes/research-c-obsidian.md`, `competitor-research.md §13`, `target-architecture.md` L5 (`H-PK6`–`H-PK8`), `optimization-workstreams.md` (HO-41–HO-46; HO-22/23/24 extended), `benchmark-and-evaluation.md §4.4`, `roadmap.md` Phase 4A–4F, `risk-register.md` (RSK-29–31), `open-decisions.md` (D11–D14). Nothing implemented; no vault touched.

---

# Phase 0 close-out (2026-12-12)

## Reprocessed pilot (corrected evaluator, unchanged binary)

| Field | Step events | Auxiliary (title) | Corrected report delta |
|---|---|---|---|
| input | 29 644 | 131 | 29 775 |
| output | 607 | 10 | 617 |
| reasoning | 93 | 157 | 250 |
| cache read | 31 104 | 384 | 31 488 |
| cache write | 0 | 0 | 0 |
| **total** | **61 448** | **682** | **62 130** |

The owner's 62,130 token figure is confirmed. Categories are mutually exclusive (input excludes cache read per rally's token semantics; reasoning is inside output at the provider, separate in the record), and no usage is counted twice. **Evaluator identity:** `rally-eval` binary sha256 `0edf7efd…f058`; Rust 1.100.1; the rally binary is unchanged (`8fbd16e4…69ffc0`). The original pilot JSON is retained unchanged.

## Pilot outcomes (authorized 2026-12-11, executed 2026-12-12)

| Trial | Result | Requests | Tokens | Cache read | Reconciled | Notes |
|---|---|---|---|---|---|---|
| DeepSeek × `multi-file-01` | PASS | 4 | 61 448 | 31 104 | mismatch (old reader) | historical |
| DeepSeek × `debug-01` | PASS | 5 | 76 006 | 60 160 | **exact** | corrected evaluator |
| Sol × `multi-file-01` | PASS | 6 | 78 345 | 50 944 | **exact** | API-equivalent $0.0622 |
| Sol × `debug-01` | PASS | 4 | 51 963 | 25 600 | **exact** | API-equivalent $0.0566 |

All four authorized trials executed; every one passed its independent verifier. Sol spent from the subscription allowance, not from paid API credit. Total API-equivalent estimate for Sol: **$0.1188** against the $2.00 cap (an estimate, not a charge).

## Defects found and fixed in this round

1. `rally-eval` read `tokens.cache_read` while the report serializes `cacheRead` (fixed earlier; test `usage_report_cache_fields_are_read_from_camel_case`).
2. **Route detection ignored `providers.json`** (where this machine actually declares providers), so the Sol record was labelled `actual_charge` on an `unknown` route. `read_config` now merges `rally.json[c]`, `opencode.json[c]` and `providers.json`; test `a_provider_declared_only_in_providers_json_is_classified`.
3. `CostKind::classify` now returns `Unknown` (never `ActualCharge`) for a recorded number on an `unknown` route.

The two Sol records above were written with the pre-fix route detection and keep `cost_kind: actual_charge`; their `pricing_basis: api_equivalent` and `resolved_route: unknown` make the mislabel visible, and their figures are unchanged. A mocked rerun after the fix is the bounded verification (no live spend needed).

## Measurement limitations

- Four trials, one per model-task pair: no statistical claim is possible.
- Sol cost is an API-equivalent estimate on a subscription route; the actual allowance consumed is not observable through rally.
- The `debug-01` reliability under load remains environment-dependent (not observed in these trials).
- `rally-eval` adapter field still reports `stub`; the live path is rally's native fixture runner.

## Minimal Baseline A proposal

**Model recommendation: `opencode/deepseek-v4.1-flash-free`.** Pilot telemetry was exact for both its tasks, it solved both, and it costs nothing, so the baseline isolates harness changes from price.

- Tasks: `debug-01`, `long-context-01`. Repetitions: 3 each. **6 Baseline A trials.**
- Budget: at the observed ≤76 006 tokens per task, 6 × 76 006 ≈ **456 036 tokens** (H); proposed cap **600 000 tokens**, **$0.00** monetary (free tier), concurrency 1, 2 h. Cache condition recorded per run (cold start per run; warm state noted).
- Baseline B after the first optimization: the same 6 trials → **12 across both arms**.
- Deterministic fixtures stay separate and never count as live trials.

**Awaiting approval of the above budget before execution.**

## First Phase 1 task: HO-05 (per-tool byte caps for grep and glob)

Smallest independently measurable improvement. `grep`/`glob` currently set a `truncated` key that makes the generic bound skip them (`tool_output.rs:36-38`), so a search can return ~200 KB (DERIVED, audit-core §C7). Change: a 50 KiB byte budget applied before returning, the marker counted inside the budget, and the full output routed through the existing `tool-output/` file; metadata set only when actually bounded. Files: `rally-tools/src/{grep,glob,ripgrep,tool_output}.rs`. Rollback: `tool_output.grep_max_bytes = 0`. Measured by a generated many-match tree (bytes returned) plus a paired task under HO-40. It is a correctness/containment fix, so it is a safe first optimization.

## Evidence watch for the first optimization (not implemented)

HO-37 telemetry from these four live trials is the first real data showing where the prefix is spent; HO-09 (tool-set minimization) would use it later.

## Obsidian decisions recorded

D11 (adapter-compatibility route, no fork, subject to 4D testing), D12 (4E optional and separately authorized), D13 (read-only first; reviewed writes with provenance/revision/conflict checks), D14 (explicit machine-local project-scoped vault paths; reject traversal, symlinks, other vaults). ICOR is an architectural reference only.
