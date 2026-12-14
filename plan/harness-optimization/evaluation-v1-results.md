# Evaluation v1 results

- **Date:** 2026-12-14
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Authorization:** one campaign, model `opencode/deepseek-v4.1-flash-free` only, aggregate
  ceiling 1,600,000 tokens, $0, concurrency 1, at most 18 live trials, up to 800,000 tokens per
  configuration. No fallback, no provider substitution, no credential changes.
- **Binary:** `target/debug/rally`, sha256
  `a7c2d41b4ecc4ccab3a78a2e1eee8ecc61895befed828f440038e385e8cad2af` (verified by the eval in
  every run; version line `rally v20261214.144904+6e5faf8 (upstream 2.3.1)`, checkout `0d1e52e`,
  dirty). The older `/var/tmp/rally-baseline/rally-integrated` was not used.
- **Pilot dataset:** `/var/tmp/rally-campaign/pilot.json`, `rally-pilot-1 0.1.0`, manifest sha256
  `06cc8b69aac156718cf3b1f3f13b7e178ead8c17b9c0066ad8db049765c53d29`.
- **Raw records:** `/var/tmp/rally-campaign/runs/**` (outside the repo).

## Model availability check

`target/debug/rally api get /api/model --standalone` returned, for
`opencode/deepseek-v4.1-flash-free`: `enabled: true`, `cost: [{input: 0, output: 0,
cache: {read: 0, write: 0}}]`, `limit: {context: 200000, output: 32000}`. The model is still
listed and still free at the start of the campaign. It was checked once before launch, not before
every batch (limitation below).

## Configurations

Both arms use the same binary, the same manifest tasks, the same model pin, the same
`cli.json` (copied from the live config), and a synthetic `HOME` whose
`.local/share/rally` is a read-only symlink to rally's real data directory; the harness copies
the database into a throwaway home per run. `rally.json` is the live config with the
optimization keys stripped.

- **B - release defaults:** no optimization keys set (`context`, `repo_map`, `tools`, `memory`,
  `knowledge` removed; no agent tool preset).
- **C - experimental profile:** exactly
  - `context.estimator = "calibrated"`
  - `repo_map.enabled = true`, `repo_map.budget = 1024`
  - `tools.tool_search = true`
  - `memory.enabled = true`
  - `knowledge = { enabled: true, vault: "/var/tmp/rally-campaign/vault/Work/ProjectX",
    vault_roots: ["/var/tmp/rally-campaign/vault/Work"], budget_tokens: 2000 }`
  - `agents.build.tools.preset = "core"`
  - nothing else (router stayed as in the live `cli.json`: disabled; no quota switch, no
    measured ladder, no expensive router).

The synthetic vault is under `/var/tmp` and was created for this campaign. The real Obsidian
vault was never read or touched.

## Task set (9 per arm, 18 trials)

| Task id | Fixture | Fixture sha256 (pinned) | Mode | Verifier |
|---|---|---|---|---|
| debug-01-r1/r2/r3 | `crates/rally-eval/fixtures/debug-01` | `4e5787ab8453…` | live | `verify.sh` |
| long-context-01-r1/r2/r3 | `crates/rally-eval/fixtures/long-context-01` | `b45ece191e24…` | live | `verify.sh` |
| tool-output-01 | `crates/rally-eval/fixtures/tool-output-01` | `b3f202f29996…` | live | `verify.sh` |
| repo-nav-01 | `/var/tmp/rally-campaign/fixtures/repo-nav-01` (new, Rust, offline) | `166178ca1b5c…` | live | `verify.sh`: test-file hash + `cargo test --offline` |
| vault-recall-01 | `/var/tmp/rally-campaign/fixtures/vault-recall-01` (new, synthetic vault) | `95beba122d65…` | live | `verify.sh`: exact `ANSWER.md` match |

The Rust fixture is a 10-module crate whose failing tests point at `juliet::slug_words` while nine
other modules export a decoy `slugify`; the repo map is the feature it is meant to exercise. The
vault task asks for the production deploy command documented in the synthetic project notes; the
vault has a decoy in another project.

## Execution order (balanced B/C)

1. B: debug-01-r1 (smoke)
2. B: long-context-01-r1, tool-output-01
3. C: debug-01-r1, long-context-01-r1, tool-output-01
4. B: debug-01-r2, long-context-01-r2, repo-nav-01
5. C: debug-01-r2, long-context-01-r2, repo-nav-01
6. B: debug-01-r3, long-context-01-r3, vault-recall-01
7. C: debug-01-r3, long-context-01-r3, vault-recall-01

No arm ran all its trials before the other.

## Per-trial raw table

All 18 trials were quota-blocked; no step completed. `requests` is the eval's recorded count
(0, because there were no `step_finish` events); one provider attempt was made and refused per
trial.

| # | Arm | Task | Result | Verifier | Requests | Input | Output | Reasoning | Cache read | Cache write | Cost USD | Duration ms | Tool calls | Classification |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | B | debug-01-r1 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 26344 | 0 | quota-blocked |
| 2 | B | long-context-01-r1 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 52054 | 0 | quota-blocked |
| 3 | B | tool-output-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 33081 | 0 | quota-blocked |
| 4 | C | debug-01-r1 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 28282 | 0 | quota-blocked |
| 5 | C | long-context-01-r1 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 28429 | 0 | quota-blocked |
| 6 | C | tool-output-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 31135 | 0 | quota-blocked |
| 7 | B | debug-01-r2 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 37882 | 0 | quota-blocked |
| 8 | B | long-context-01-r2 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 22815 | 0 | quota-blocked |
| 9 | B | repo-nav-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 34028 | 0 | quota-blocked |
| 10 | C | debug-01-r2 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 26421 | 0 | quota-blocked |
| 11 | C | long-context-01-r2 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 33835 | 0 | quota-blocked |
| 12 | C | repo-nav-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 23889 | 0 | quota-blocked |
| 13 | B | debug-01-r3 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 33280 | 0 | quota-blocked |
| 14 | B | long-context-01-r3 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 17730 | 0 | quota-blocked |
| 15 | B | vault-recall-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 21172 | 0 | quota-blocked |
| 16 | C | debug-01-r3 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 27486 | 0 | quota-blocked |
| 17 | C | long-context-01-r3 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 32399 | 0 | quota-blocked |
| 18 | C | vault-recall-01 | fail | fail | 0 | 0 | 0 | 0 | 0 | 0 | 0.0000 | 28398 | 0 | quota-blocked |

## Matched results per task (B vs C)

| Task | B | C | Same cause? |
|---|---|---|---|
| debug-01 (r1/r2/r3) | 3 × quota-blocked | 3 × quota-blocked | yes |
| long-context-01 (r1/r2/r3) | 3 × quota-blocked | 3 × quota-blocked | yes |
| tool-output-01 | quota-blocked | quota-blocked | yes |
| repo-nav-01 | quota-blocked | quota-blocked | yes |
| vault-recall-01 | quota-blocked | quota-blocked | yes |

No B-to-C difference exists to attribute (and none is attributed to any feature).

## Aggregate metrics

| Metric | B | C |
|---|---|---|
| Trials attempted | 9 | 9 |
| Passed (verifier) | 0 | 0 |
| Failed | 9 | 9 |
| Quota-blocked | 9 | 9 |
| Tokens (input/output/reasoning/cache read/cache write) | 0/0/0/0/0 | 0/0/0/0/0 |
| Tokens per successful task | undefined (0 successes) | undefined (0 successes) |
| Requests recorded | 0 | 0 |
| Tool calls | 0 | 0 |
| Auxiliary requests | 0 | 0 |
| Duration (sum) | 278,386 ms | 260,274 ms |
| Cost | $0.0000 | $0.0000 |
| Retrieval relevance | not applicable (no retrieval ran) | not applicable (no retrieval ran) |

No token of the 1,600,000 ceiling was consumed: both arms are at 0.

## Quota-blocked attempts

**18 of 18.** The first trial's raw event was captured before its scratch directory was removed:

```
{"type":"error", ... "error":{"type":"provider.free-limit","message":"Free usage limit reached.
Free models work in OpenCode (https://opencode.ai); subscribe to OpenCode Go to keep going:
https://opencode.ai/go?...","status":429, "retryAfterMs":4310000}}
```

That is the provider's message, not rally's. The remaining 17 records have the same shape -
`exit 1`, exactly two JSON events (step start + provider error), empty stderr, one session id,
all token fields zero - and ran inside the same ~72-minute retry window, but the harness does not
retain the error payload, so their exact message is inferred from the shape, not re-read. They are
classified **quota-blocked**, not model failures: the provider refused before any token was
produced.

## Incomplete telemetry

- `requests: 0` understates attempts: one provider request was made and refused per trial; the
  eval counts only `step_finish` events, and there were none (`split_source: "unavailable: no
  step_finish events"`).
- `prefix_prompt_tokens` and `accumulated_prompt_tokens` are null (no split).
- Cost is unknown beyond the free-tier list price of 0; the result records
  `resolved_route: "unknown"` (the live `rally.json` has no explicit `opencode` provider entry),
  `cost_kind: "unknown"`, and "no step events: nothing to price".
- The verifier ran and failed for every trial, because the workspace was unchanged (the agent
  never produced a step).

## Trials that could not run, with the reason

None were skipped: all 18 were attempted and all 18 produced no usable model output. The blocking
reason is the same for every one: the `opencode` free tier answered HTTP 429
(`provider.free-limit`, "Free usage limit reached") on the first request. Per the campaign rule
they are preserved as quota-blocked rather than retried into a paid route or another provider.

## Which targeted features were actually exercised

| Feature (C only) | Configured | Applicable | Exercised |
|---|---|---|---|
| calibrated estimator | yes | yes | no (no step completed; no calibration sample was recorded) |
| repository map (budget 1024) | yes | yes on the Rust fixture | no (no model turn; influence on navigation unobservable) |
| tool search | yes | no (no MCP/plugin tools in these sessions) | no |
| memory + synthetic vault | yes | no runtime path in this binary | no |
| core agent tool preset | yes | yes | no (request assembly only, then refused) |

The "oversized tool result", "pruning eligible history" and "memory retrieved a relevant note"
checks are all **not observable**: no step ran.

## Limitations

- The campaign produced no model output, so it cannot compare B and C, measure tokens per
  success, or evaluate the Rust and vault fixtures as tasks. The fixtures are frozen and valid
  (dry run: manifest and fixtures ok) and can be reused when the free quota resets.
- The free-tier limit is account-wide and may reflect other work on the same account; the
  provider's retry hint was ~4,310 s from the first trial. No retry was attempted after it.
- Model availability was verified once, at the start, not before each batch.
- The error payload is retained for the first trial only; the classification of the other 17
  rests on their recorded shape and the shared quota window.
- No B-to-C difference is attributed to any individual feature, and no number above is a rally
  benchmark result.

---

## Replacement campaign (2026-12-14)

- **Authorization:** replacement campaign under the same hard limits (18 trials, 1,600,000 tokens aggregate, $0, concurrency 1, 800,000 per arm). The 18 blocked outcomes above are preserved, not overwritten.
- **Pre-flight:** at 18:59 UTC `rally api get /api/model --standalone` still listed `opencode/deepseek-v4.1-flash-free` as `enabled: true` with all-zero cost (context 200,000, output 32,000).
- **Binary at run time:** `target/debug/rally`, sha256
  `ee210c359d9ab8d60fd9bb667e399ac6efb15ab7bb01b22c9d775343a1936a0e`, version line
  `rally v20261214.175015+35d1d01 (upstream 2.3.1)`, checkout `42394d6`, clean tree. This differs
  from the V1 record's `a7c2d41b…` (`v20261214.144904+6e5faf8`, dirty): the candidate was rebuilt
  after V1. It is recorded as required; the canary never reached the model, so the difference
  does not affect the outcome.
- **Canary (procedure step 2):** exactly one trial, `debug-01` under profile B, started 19:00 UTC.
  Outcome: **quota-blocked** - `provider.free-limit`, HTTP 429, `retryAfterMs: 3756000`
  (~62.6 minutes, so not before ~20:03 UTC), zero tokens, verifier fail (workspace unchanged).
- **Trials run per arm:** B = 1 (the canary), C = 0.
- **Tokens per arm:** B = 0, C = 0 (the 1,600,000 ceiling is untouched).
- **Pass/fail:** 0 passed, 1 failed (quota-blocked).
- **Quota-blocked count:** 1 of 1.
- **Feature activation:** none - no step completed, so no targeted feature was exercised.
- **Per-task matched results:**

| Task | B | C |
|---|---|---|
| debug-01 | quota-blocked (canary) | not run (canary gate) |
| long-context-01 | not scheduled | not scheduled |
| tool-output-01 | not scheduled | not scheduled |
| repo-nav-01 | not scheduled | not scheduled |
| vault-recall-01 | not scheduled | not scheduled |

- **Action taken:** per the procedure, no further live trials were scheduled after the canary
  rejection, and no retry was attempted before the provider's hint. No paid fallback, account
  rotation, provider substitution or quota bypass was used.
- **Claim:** no rally benchmark improvement is claimed.
