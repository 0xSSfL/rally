# Program status — harness optimization

- **Date:** 2026-12-13
- **Integration worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Base commit:** `cd02d1e0dd8032137c519df956a3dfd1287a1463` (same as `main`; no tags exist)
- **State:** everything below is uncommitted. Nothing was pushed, released or installed.
- **Plan:** [README.md](README.md) · [roadmap.md](roadmap.md) · [phase-0-report.md](phase-0-report.md) · [campaign-sizing.md](campaign-sizing.md)

## Verification

- Full workspace suite on the final tree: **4,510 passed, 1 failed** - `rally --test e2e :: run_stopped_by_a_signal_cancels_and_exits_at_once`, a documented load-sensitive timing test that passes alone (18.97 s under load 6.4).
- Earlier runs in the program had the same family of load flakes (`upgrade` ETXTBSY, `local_providers` LM Studio, TUI perf budget), each proven by isolated passes; one earlier run compiled a mid-edit tree and is discarded.
- TUI verified in a real tmux PTY with an isolated HOME: the usage dashboard renders with absent cache values shown as `—`, never zero.
- Baseline A: 6/6 trials PASS, exact reconciliation, 330,178 tokens, $0.00 (`deepseek-v4.1-flash-free`; `debug-01` 60,316 / 60,791 / 60,020; `long-context-01` 44,488 / 44,486 / 60,077).
- Baseline B: 5/6 valid trials (one free-tier 429), long-context 47,213 mean vs 49,684, debug-01 64,009 (2 runs) vs 60,376. Not significant; run on an earlier binary.
- Frozen baseline binary: `/var/tmp/rally-baseline/rally-baseline`, sha256 `8fbd16e4…69ffc0`.
- No live improvement is claimed for any single HO task: the suite is deterministic, and the live campaigns are A and B only.

## Tasks

| Phase | Tasks | State |
|---|---|---|
| 0 Measurement | HO-37, HO-38, HO-39, HO-40 | Implemented, tested, live-validated (HO-40 docs) |
| 1 Context budget | HO-01, HO-02, HO-03, HO-04 | Implemented, tested |
| 2 Tool output | HO-05, HO-06, HO-07, HO-08, HO-09 | Implemented, tested |
| 3 Prompt caching | HO-10, HO-11, HO-12 | Implemented, tested |
| 4 Context lifecycle | HO-13, HO-14, HO-15, HO-16, HO-17, HO-18 | Implemented, tested |
| 5 Repository intelligence | HO-19, HO-20 | Implemented, tested (`rally-repomap` + wiring) |
| 6 Skills | HO-26, HO-27 | Implemented, tested (human-approval gate) |
| 7 Orchestration | HO-29, HO-30, HO-31, HO-32, HO-33, HO-34, HO-35, HO-36 | Implemented, tested (experiments behind off flags) |
| 4 Memory / Obsidian | HO-21, HO-22, HO-23, HO-24, HO-41, HO-42, HO-43 | Implemented, tested (read-only bridge, proposals only) |
| 4D feasibility | HO-44 | Implemented: conformance probe recorded in `docs/phases/106-obsidian-adapter-feasibility.md` |

Final package: [release-candidate.md](release-candidate.md). Note: `main` moved to `b46d3c43` during the program; this branch is based on `cd02d1e` and needs a merge before a PR.

## Blocked or gated

- **HO-28** (land the five team-hardening branches): blocked by the uncommitted integration state; merging five branches into an 800-file working tree is not safe. Needs a committed integration branch first.
- **HO-25** (bidirectional Obsidian bridge): deferred; needs an explicit data-ownership policy change.
- **HO-45** (Rally-powered Obsidian UI): gated by D12 (optional, separately authorized).
- **HO-46** (reviewed write-back): gated by D13's implementation authorization.
- **Baseline B**: prepared, not run. The integrated build contains many optimizations, so it would measure the combined system (ablation H vs A), not HO-05 alone; an HO-05-only live comparison needs a saved HO-05-only build.
- **`rally-server/generated.rs`**: pending an `assets/openapi.json` update (rally-server ownership) before regeneration.

## Human decisions recorded

D1 (read-only, opt-in, project-scoped), D8 (campaign-level budgets), D11 (adapter compatibility first), D12 (4E optional), D13 (read-only first; reviewed writes), D14 (explicit machine-local vault paths).
