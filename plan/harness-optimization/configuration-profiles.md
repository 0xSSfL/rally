# Configuration profiles

- **Date:** 2026-12-14
- **Purpose:** the exact effective configuration of three distinct things. An implemented feature is not an enabled one.
- Full task state: [program-status.md](program-status.md) · rollback list: [phase-0-report.md](phase-0-report.md) and the phase records.

## A. Frozen original baseline

The pre-optimization reference, kept for comparison only.

- Binary: `/var/tmp/rally-baseline/rally-baseline`, sha256 `8fbd16e4…69ffc0` (the same as `target/debug/rally` when it was frozen on 2026-12-13).
- Source: base commit `cd02d1e…` plus the Phase 0 checkpoint patch of that date. None of the HO optimization keys exist in this build; it ignores them.
- Configuration: the owner's normal Rally config, with the router on (its default) and no optimization flags.
- Use: Baseline A and any "before" measurement. Never edited.

## B. Optimized Rally, intended release defaults

The integrated build with every default as coded, i.e. what a user gets without enabling an experiment. Defaults verified in the source (`rally-config/src/fold.rs`, `rally-core/src/team.rs`, `warming.rs`, `repo_map`).

| Area | Default |
|---|---|
| Request accounting | On (`telemetry.request_accounting`); `false` is the rollback |
| Context estimator | `context.estimator = legacy` (the calibrated estimator is implemented but off) |
| Instruction budgets | No cap unless `instructions.budget.<source>` is declared |
| Tool output | `tool_output.grep_max_bytes = 51200` (0 = legacy), `legacy_truncated = false` |
| Deferred tools | `tools.tool_search = false`, manifest 1,200 tokens |
| Agent tool presets | Full set (a preset is opt-in) |
| Compaction | Prune tool results on, structured checkpoint on, guarded precompute |
| Prompt cache | Per-request ratio recorded; warming guard `min_hit_ratio = 0.8`, `max_spend_usd = 0.25` |
| Subagent cache key | `parent` (env `RALLY_SUBAGENT_CACHE_KEY`; not yet a config key) |
| Repository map | `repo_map.enabled = false`, budget 1,024 tokens |
| Memory | `memory.enabled = false`; no Obsidian source is configured |
| Skills | `skill_lifecycle.write_approval = true`, `trust = ask`, re-attach 5k/25k |
| Team | Budget on by default (2M tokens, $20, 7,200 s); `require_review = true`; `review_independence = warn` |
| Router | On by default; `max_price_multiplier = 1.0`; `allow_expensive = false`; quota model switch off (env only) |
| Subagent ladder | Triage on; measured selection off; paid rung off |

The team monetary budget is a safety limit, **not** an authorization to spend money.

## C. Optional optimization profile (experiments explicitly enabled)

Everything here is implemented and tested but off by default. Enable only with a paired measurement (HO-40).

- `context.estimator = calibrated` - the script-aware estimator with persisted calibration.
- `repo_map.enabled = true` (budget per task) - the repository map as a context item.
- `tools.tool_search = true` - deferred MCP/plugin disclosure with the BM25 bridge.
- `agent.tools.preset = core` (per agent) - the minimal tool set.
- `memory.enabled = true` plus an explicitly configured, project-scoped, read-only Obsidian source - synthetic fixtures only until the owner authorizes the real vault.
- `RALLY_SUBAGENT_CACHE_KEY = own` - for a paired cache-key experiment.
- `RALLY_QUOTA_MODEL_SWITCH = 1` - the quota-driven model switch experiment.
- `experimental.subagent_measured_ladder = true` - outcome-based rung selection (the allowlist stays a hard bound).

## What is not in any profile

- `HO-25` (bidirectional bridge) and `HO-46` (write-back) are not authorized; no profile enables them.
- `HO-45` (Obsidian UI) is optional and separately authorized (D12).
