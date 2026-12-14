# Release candidate

- **Date:** 2026-12-14
- **Branch/worktree:** `feat/harness-optimization` in `wt/harness-optimization`
- **Status:** release candidate for human approval. Nothing was pushed, installed, released or restarted.

## 1. Validation identity

| Field | Value |
|---|---|
| Source commit (`HEAD`) | `52b268bdb6c02dff5528683faf6b72c44e284683` (checkpoints + five HO-28 merges) |
| Base commit | `cd02d1e0dd8032137c519df956a3dfd1287a1463` (the `main` this branch was started from) |
| Current `main` | `b46d3c43627c68173791a48b6b93dd9069be0d26` - **main moved during the program**; the branch predates it and a merge is required before a PR |
| Uncommitted tracked patch | sha256 `5fcbaae062391d507d3dae46b491769362496430b4c965848d3795fdecc63e1a` |
| Uncommitted untracked snapshot | sha256 `fe82713048c72f20d330d0a08e8db161bcc8d5b177076b49b8e2a7bbcc86975f` (2 files) |
| Validation binary | `wt/harness-optimization/target/debug/rally`, sha256 `cfaadd83f1196a2de7e5e4db15038b8cedf2acc883de7d7b593df2f225daf1ec` |
| Evaluator binary | `target/debug/rally-eval`, sha256 `410d13a6ffb924916f42dd8c0b24fa714fcbe729b6e7b943d6d0677b24e44810` |
| Toolchain / platform | rustc 1.100.1, Linux 7.3.7 x86_64 |
| Config fingerprint | sha256 `4b20bb104a50f8f50c388d6aa36e42bb6d8c11aba8102b9376181d1751197f19` (rally.json + cli.json + providers.json, content never printed) |
| Dataset | `rally-tiny` 0.1.0, manifest sha256 `c6176703fc1d212b1e06924ec51f03ef0ef5b07fc78b674dcb36d59e8066fc4` |
| Frozen Baseline A binary | `/var/tmp/rally-baseline/rally-baseline`, sha256 `8fbd16e4c5bc2246afe67559cec4428504f8ac92974256323ede3276b369ffc0` |
| Baseline B binary | `/var/tmp/rally-baseline/rally-integrated`, sha256 `450874dbced372adefff445f4d0700cc569b7e011af8f9cf268a398bc7a76408` |

The validation binary is newer than the Baseline B binary: the post-B integration fixes (usage replay exactly-once, degraded-checkpoint marker, rollback keys, utility/ladder/quota wiring, config-consumer wiring) landed after the B campaign. B's numbers belong to `450874db`, not to the final binary.

## 2. Final HO status (46 tasks)

`plan/harness-optimization/program-status.md` holds the per-task table. Summary:
- Implemented, integrated and deterministically tested: HO-01 to HO-24, HO-26, HO-27, HO-29 to HO-44 (with HO-40 as documentation).
- Deferred by decision: HO-25 (needs a data-ownership policy change).
- Gated by owner decision: HO-45 (optional UI, D12), HO-46 (write-back implementation, D13).

Several Experiment tasks are implemented behind off-by-default flags (HO-08 tool search, HO-11 cache key, HO-33 measured ladder, HO-36 quota switch). Implemented is not enabled.

## 3. Integration and independent review

- **HO-28:** the five hardening branches (`feat/team-skill`, `fix/team-admission`, `fix/team-review-proof`, `fix/ownership-race`, `fix/factory-receipts`) were merged. Two conflicts (host.rs admission fix vs the budget/review work; rally_factory receipts vs the budget row) were resolved keeping both intents, then compiled and tested.
- **Checkpoint commits:** `877b312` (plan/Phase 0 docs) and `71f8a9e` (code), authorized by the owner, plus the five merge commits.
- **Independent review** of `main...HEAD` found no blocking issue and confirmed accounting idempotency, context preservation, no permission bypass, path jails, no auto skill promotion, no paid fallback, team ownership and backward compatibility. It also found non-blocking gaps, now fixed: exactly-once usage projection, router price-guard keys stripped from `cli.json`, unwired HO-33/34/36 call sites, missing rollback keys, no human approval path for staged skills, and an unseen degraded checkpoint.
- **Team review regressions** (real, not load): `team_review_authority` (3), `team_review_runtime` (1) and `ownership_race` (1) failed because tests still encoded the pre-gate flow. They now exercise submit → review → complete (or the documented waiver); no gate was weakened and no product code changed for them.
- **`assets/openapi.json` / `generated.rs`:** NOT regenerated, deliberately. The document is upstream's normative one, kept byte-for-byte (docs/STATE.md:187), so Rally-specific config fields must not be added to it; and the current generator introduces unrelated drift (branding `oc-server`, `LitShell` order, `team.board.updated`) plus a header-branding regression. This needs the owner's decision. `generated.rs` remains as checked in.

## 4. Full regression results

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` on the final tree: **4,510 tests passed; 1 failed**.
- The single failure is `rally --test e2e :: run_stopped_by_a_signal_cancels_and_exits_at_once`, a documented load-sensitive timing test (its cap is 1.9 s). It passes alone: `test result: ok. 1 passed; 0 failed; finished in 18.97s` under load 6.4.
- Earlier workspace runs in this program had the same family of load flakes (`upgrade` ETXTBSY, `local_providers` LM Studio, TUI perf budget), each proven by isolated passes. One earlier run was invalid (it compiled a mid-edit tree) and is not counted.
- TUI verified in a real tmux PTY with an isolated HOME: the usage dashboard renders, with `Cached input` shown as an absent value (`—`) rather than zero.

## 5. Baseline A vs Baseline B (raw, no significance claimed)

Same model (`opencode/deepseek-v4.1-flash-free`), tasks, verifier and permissions. A: 6/6 PASS. B: 5/6 valid (one `debug-01` trial hit the free-tier 429 before making a request; preserved, zero tokens).

| Task | A runs | B runs |
|---|---|---|
| `debug-01` | 60,316 · 60,791 · 60,020 | 0 (429) · 64,004 · 64,014 |
| `long-context-01` | 44,488 · 44,486 · 60,077 | 47,218 · 47,157 · 47,264 |
| Total | 330,178 | 269,657 (one failed trial at 0) |

- `long-context-01` is slightly lower in B (47,213 vs 49,684 mean) and much steadier.
- `debug-01` is slightly higher in B (64,009 on its two valid runs vs 60,376).
- Six trials cannot show significance, and B ran on a different binary from the final RC.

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
