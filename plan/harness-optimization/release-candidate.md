# Release candidate

- **Date:** 2026-12-14
- **Branch/worktree:** `feat/harness-optimization` in `wt/harness-optimization`
- **Status:** release candidate for human approval. Nothing was pushed, installed, released or restarted.

## 1. Validation identity

| Field | Value |
|---|---|
| Source commit (`HEAD`) | `35d1d014e8131186a9530c24ba3c23e2bd349183` (all checkpoints, main integration and docs; tree clean) |
| Base commit | `cd02d1e0dd8032137c519df956a3dfd1287a1463` (the `main` this branch was started from) |
| Current `main` | `b46d3c43627c68173791a48b6b93dd9069be0d26` - **main moved during the program**; the branch predates it and a merge is required before a PR |
| Uncommitted tracked patch | none - clean tree (empty sha256 `e3b0c442…7852`) |
| Uncommitted untracked snapshot | none - clean tree |
| Validation binary (debug) | `wt/harness-optimization/target/debug/rally`, sha256 `ee210c359d9ab8d60fd9bb667e399ac6efb15ab7bb01b22c9d775343a1936a0e` |
| Release artifact | `wt/harness-optimization/target/release/rally`, 88,644,792 bytes, sha256 `c20078d42b305516dda0f18ffbd218f00958bcd32b098bb6770f854f4f01e4b9`, `rally v20261214.164157+0d1e52e (upstream 2.3.1)`, smoke-tested (`--version`, help exit 0) |
| Evaluator binary | `target/debug/rally-eval`, sha256 `410d13a6ffb924916f42dd8c0b24fa714fcbe729b6e7b943d6d0677b24e44810` |
| Toolchain / platform | rustc 1.100.1, Linux 7.3.7 x86_64 |
| Config fingerprint | sha256 `08613206f4ca45c9ef04cb6feb6f6b726f45da167e5dcc55597e67ef8665b14e` (point-in-time hash of rally.json + cli.json + providers.json; the files can change outside this program, content never printed) |
| Dataset | `rally-tiny` 0.1.0, manifest sha256 `c6176703fc1d212b1e06924ec51f03ef0ef5b07fc78b674dcb36d59e8066fc4` |
| Frozen Baseline A binary | `/var/tmp/rally-baseline/rally-baseline`, sha256 `8fbd16e4c5bc2246afe67559cec4428504f8ac92974256323ede3276b369ffc0` |
| Baseline B binary | `/var/tmp/rally-baseline/rally-integrated`, sha256 `450874dbced372adefff445f4d0700cc569b7e011af8f9cf268a398bc7a76408` |

The validation binary is newer than the Baseline B binary: the post-B integration fixes, the main integration and the reconciliation landed after the B campaign. B's numbers belong to `450874db`, not to the final binary.

## 2. Final HO status (46 tasks)

`plan/harness-optimization/program-status.md` holds the per-task table. Summary:
- Implemented, integrated and deterministically tested: HO-01 to HO-24, HO-26, HO-27, HO-29 to HO-44 (with HO-40 as documentation).
- Deferred by decision: HO-25 (needs a data-ownership policy change).
- Gated by owner decision: HO-45 (optional UI, D12), HO-46 (write-back implementation, D13).

Several Experiment tasks are implemented behind off-by-default flags (HO-08 tool search, HO-11 cache key, HO-33 measured ladder, HO-36 quota switch). Implemented is not enabled.

## 3. Integration and independent review

- **Main integration (2026-12-14):** current `main` (`b46d3c43`, five commits ahead of our base including PR #85 which landed the team-hardening content we had merged individually) was merged INTO `feat/harness-optimization` as `6e5faf8`, after a checkpoint commit of the RC fixes (`4323fd7`). Conflicts were in `host.rs` (our budget/review block vs main's admission fix - both kept), `rally_factory.rs` (our budget projection is a superset of main's receipt projection - ours kept after verifying the only difference was our additions) and three team test files (our post-gate versions kept). No destructive git operation was used.
- **HO-28:** the five hardening branches were merged locally (commits `67e4bc8`, `026a0aa`, `e32d938`, `ed00338`, `52b268b`) and the same content also arrived through main's PR #85. Status corrected to **landed** (local merges + upstream main).
- **Checkpoint commits:** `877b312` (plan/Phase 0 docs), `71f8a9e` (code), `4323fd7` (RC fixes), then the merge commits.
- **Independent review** of `main...HEAD` found no blocking issue and confirmed accounting idempotency, context preservation, no permission bypass, path jails, no auto skill promotion, no paid fallback, team ownership and backward compatibility. It also found non-blocking gaps, now fixed: exactly-once usage projection, router price-guard keys stripped from `cli.json`, unwired HO-33/34/36 call sites, missing rollback keys, no human approval path for staged skills, and an unseen degraded checkpoint.
- **Team review regressions** (real, not load): `team_review_authority` (3), `team_review_runtime` (1) and `ownership_race` (1) failed because tests still encoded the pre-gate flow. They now exercise submit → review → complete (or the documented waiver); no gate was weakened and no product code changed for them.
- **`assets/openapi.json` / `generated.rs`:** NOT regenerated, deliberately. The document is upstream's normative one, kept byte-for-byte (docs/STATE.md:187), so Rally-specific config fields must not be added to it; and the current generator introduces unrelated drift (branding `oc-server`, `LitShell` order, `team.board.updated`) plus a header-branding regression. This needs the owner's decision. `generated.rs` remains as checked in.

## 4. Full regression results

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` on the final tree: **exit 0, 4,526 tests passed, 0 failed**.
- History, kept separate: the TUI perf-budget test `perf_frame_cost_independent_of_transcript_length` failed in two earlier full runs (its source is byte-identical to main). Isolated measurements under load 19.7: 27.05, 26.46 and 44.21 ms against the unchanged 40 ms debug budget (2/3 pass); it passes in the final full run and in earlier isolated runs (5.58 s). The e2e cancellation failure also passed alone (18.97 s). No threshold was changed.
- Earlier workspace runs in this program had the same family of load flakes (`upgrade` ETXTBSY, `local_providers` LM Studio, TUI perf budget), each proven by isolated passes. One earlier run was invalid (it compiled a mid-edit tree) and is not counted.
- TUI verified in a real tmux PTY with an isolated HOME: the usage dashboard renders, with `Cached input` shown as an absent value (`—`) rather than zero.

## 5. Baseline A vs Baseline B (raw, no significance claimed)

Same model (`opencode/deepseek-v4.1-flash-free`), tasks, verifier and permissions. A: 6/6 PASS. B: 5/6 valid (one `debug-01` trial hit the free-tier 429 before making a request; preserved, zero tokens).

| Task | A runs | B runs |
|---|---|---|
| `debug-01` | 60,316 · 60,791 · 60,020 | 0 (429) · 64,004 · 64,014 |
| `long-context-01` | 44,488 · 44,486 · 60,077 | 47,218 · 47,157 · 47,264 |
| Total | 330,178 | 269,657 (one failed trial at 0) |

- A task means: `debug-01` 60,376, `long-context-01` 49,684, equally weighted **55,030**.
- B task means: `debug-01` 64,009 (2 valid runs), `long-context-01` 47,213, equally weighted **55,611**.
- That is an observed **+1.06%**, not a proven regression. Six trials cannot show significance, and B ran on a different binary from the final RC.
- Independent correctness: every completed trial in both arms passed its independent verifier (A 6/6, B 5/5 completed). The quota-blocked attempt is an infrastructure outcome, classified separately from a model task failure - it made no request and produced no answer.
- Attribution caution: the final integrated binary also contains the newer main revision (TUI and team commits from PR #85/#86/#87) plus post-B fixes, so no difference between A and B can be attributed to the optimization program alone.

## 6. Active configuration

See [configuration-profiles.md](configuration-profiles.md): A (frozen baseline), B (release defaults), C (explicitly enabled experiments). Release defaults keep the estimator legacy, repository map off, tool search off, memory off, and the router on. The team monetary budget is a limit, not a spending authorization.

## 7. Obsidian and Claudian status

- Decisions D1 and D11-D14 are recorded: explicit opt-in, project-scoped, read-only first, reviewed writes only, explicit machine-local vault paths, no personal/creative vaults.
- Implemented and tested against synthetic vaults: knowledge schema/validation/mapping (HO-41), derived index + read-only dashboard (HO-42), memory evaluation (HO-43), notes bridge (HO-22), freshness (HO-23), reviewed proposals (HO-24).
- Claudian compatibility (HO-44, probe with the frozen binary in an isolated HOME): `serve --stdio --port 0` prints exactly one readiness JSON line; Basic auth `opencode:<password>` works; `/api/info`, `/api/model`, `/api/session`, `/api/event` (SSE) and `/api/experimental/job?descendants=true` all respond. The only disabled edge is a client that reads `opencode.db` directly: rally names its own `rally.db` and never opens upstream's file. Record: `docs/phases/106-obsidian-adapter-feasibility.md`.
- HO-45 remains optional (D12); HO-46 remains restricted to the reviewed-proposal workflow (D13).

## 8. Remaining limitations and blockers

1. The branch is based on `cd02d1e`; `main` has moved to `b46d3c43`. A merge with main (and a conflict pass) is required before a PR.
2. `assets/openapi.json` / `generated.rs` decision (see §3).
3. HO-45 (Obsidian UI) and HO-46 (write-back) await owner authorization.
4. HO-25 stays deferred.
5. No live validation of individual features: the only live campaigns are Baseline A and B, and B ran on an earlier binary.
6. Some Experiment flags stay off until a paired evaluation justifies them.
7. `handoff.enabled`'s write side lives in `history.rs` and is only partially gated at the runner seam.
8. `models.utility.warming` and `.vision` have no consumer yet.

## 9. Migration and rollback

- No forced migration: rally opens its database with additive, idempotent schema steps (memory tables `CREATE IF NOT EXISTS`, guarded `ALTER TABLE`), and old sessions/events decode unchanged.
- Rollback, per feature: `telemetry.request_accounting=false`; `context.estimator=legacy`; `compaction.{checkpoint_schema,reload_contract,prune_tool_results}=false` and `compaction.precompute=legacy`; `handoff.enabled=false`; `tool_output.grep_max_bytes=0` and `tool_output.legacy_truncated=true`; `repo_map.enabled=false`; `tools.tool_search=false`; `memory.enabled=false`; `team.require_review=false` and `team.budget.enabled=false`; `skill_lifecycle.write_approval=true`; `subagent.cache_key=parent`; `router.allow_expensive=false` with `max_price_multiplier=1.0`.
- `crates/rally-eval` and `crates/rally-repomap` are separate crates. `rally-repomap` **cannot** be deleted as-is: it is a non-optional dependency of `rally-core`. Deleting it first requires removing the dependency, `repo_map_source`, its config and tests. `rally-eval` has no runtime dependants.

## 10. Release note

> Harness optimization: request accounting and auxiliary usage attribution; script-aware context estimation with calibration; instruction, tool-output and repository-map budgets; deferred tool disclosure and per-agent tool presets; cache hit-ratio metric and warming economics; deterministic pruning, structured checkpoints, shadowed-range recovery, handoff and reload contracts; bounded rally-owned memory with a read-only notes bridge; skill lifecycle with human-approved authoring; team effort budgets, a real review gate and profile-based staffing; a reproducible evaluation framework and paired A/B protocol.

## 11. Recommendation

Keep the release defaults conservative (profile B). Do not enable the Experiment flags in C without a paired evaluation on the final binary. `debug-01` shows a possible small token increase in B that is not significant; it should be re-measured, not acted on.

## 12. Proposed B and C evaluation campaign (one consolidated authorization)

The old Baseline B ran on `450874db`, not on the final binary. This proposal re-establishes B on the final build and adds one bounded experimental arm C. Free model only, no paid fallback, concurrency 1, every attempt preserved.

| Arm | Configuration | Tasks | Repetitions | Max trials | Token cap | USD cap |
|---|---|---|---|---|---|---|
| B-final | Profile B (release defaults) | `debug-01`, `long-context-01` | 3 each | 6 | 600,000 | $0 |
| C | Profile C (calibrated estimator, repo map, tool search, core tool preset, memory on a synthetic vault) | `multi-file-01`, `debug-01`, `long-context-01`, `review-01`, `team-01` | 3 each | 15 | 1,000,000 | $0 |
| Combined | | | | **21** | **1,600,000** | **$0** |

- Model: `opencode/deepseek-v4.1-flash-free` (verify free pricing immediately before launch; if quota is exhausted, record the coverage).
- Deterministic verification (mock provider, fixtures `tool-output-01`, `memory-vault`, the repo-map and team tests) runs before and alongside, and needs no authorization.
- Independent verification: the fixture verifiers for every trial; cost/token attribution per trial.
- C is an experiment: it enables several mechanisms at once, so it cannot attribute an effect to one feature. Per-feature attribution stays with deterministic ablations.
- The owner must re-confirm the free model's availability; a quota-blocked attempt is classified separately from a model failure.

## 13. Draft PR description

**Title:** `feat(harness): measurement foundation and harness optimization program`

**Summary:** This branch adds the measurement foundation (per-request accounting, auxiliary spend attribution, a reproducible evaluation framework and a paired A/B protocol) and the bounded optimization set built on it: context estimation and budgets, tool-output containment, deferred tool disclosure, cache metrics, compaction checkpoints and recovery, a repository map, rally-owned memory with a read-only notes bridge, skill lifecycle with human-approved authoring, and team budgets with a real review gate.

**What is measured:** a deterministic workspace suite (see section 4) and two live campaigns (Baseline A, and an earlier Baseline B). No token saving has been proven yet; the combined build's A/B difference is +1.06% in equal-weight task means, which is not significant.

**What is not claimed:** no individual feature is credited with a live improvement, and no benchmark result from another project is presented as Rally's.

**Compatibility:** `assets/openapi.json` is unchanged (upstream's canonical document). New configuration is optional and disk-based; old sessions and events decode unchanged. Migrations are additive and idempotent.

**Rollback:** see section 9 (per-feature configuration keys).

**Testing:** `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` plus targeted crate suites; TUI checked in tmux.

**Identity:** see section 1.

## 14. B/C campaign outcome (2026-12-14)

Executed under the single authorization (18 trials, 1.6M tokens, $0, 1,600,000 ceiling untouched): **18 of 18 trials were quota-blocked** by the free tier (`provider.free-limit`, HTTP 429, retry hint ~72 minutes). Zero tokens were spent, zero trials passed the verifier, and no feature was exercised, so the campaign cannot validate B or C. The C profile was applied exactly; the two new fixtures (`repo-nav-01`, `vault-recall-01`) are frozen and verified and can be reused. Full record: [evaluation-v1-results.md](evaluation-v1-results.md).
