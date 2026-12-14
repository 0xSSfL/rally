# Campaign sizing

- **Status:** planning document. No live request was run for it and no code was changed.
- **Date:** 2026-12-12
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Inputs:** [phase-0-report.md](phase-0-report.md) (Live pilot round), [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §2, §3, §7.6–7.7, [roadmap.md](roadmap.md) Phase 0, `crates/rally-eval/datasets/tiny/manifest.json`, `crates/rally-eval/fixtures/*`, and `crates/rally-eval/src/budget.rs` (the reservation formula).

Conventions: `H` marks a hypothesis or extrapolation, never a measurement. `S` is the single observed datapoint **61,448 tokens for one successful live task** (DeepSeek V4.1 Flash Free × `multi-file-01`, [phase-0-report.md](phase-0-report.md) "Live pilot round"). It is **one observation**, not a reliable estimate: one model, one task, one trial, no repeats. Every budget below is a formula first and a number second.

---

## 1. The tiny dataset: deterministic fixtures vs live trials

Classification follows the manifest's own `modes` field and the presence of a `mock.json` script: a task with `"modes": ["mocked"]` and a scripted provider is a deterministic runtime fixture; a task with `"modes": ["live"]` and no `mock.json` needs a real model to be evaluated. Invocation counts are the length of each task's `invocations` array.

### 1.1 Deterministic runtime fixtures (mocked provider is enough)

These test the harness plumbing against a scripted provider. Their outcomes are fixed by the script, so they say nothing about model quality, and a live model would add cost and variance without adding information.

| Task | Category | Invocations | Why it is deterministic |
|---|---|---|---|
| `exploration-01` | repository_exploration | 1 | `mock.json` scripts one `read` of `src/greeter.sh` and the answer text; the verifier checks the tool ran and the file contains `greet`. |
| `edit-01` | small_code_modification | 1 | The scripted `write` fixes `add.sh`; `sh test.sh` is the verifier. |
| `multi-file-01` | multi_file_implementation | 1 | Two scripted writes (`lib/util.sh`, `lib/greet.sh`) then text; `sh app.sh` verifies `HELLO, WORLD!`. |
| `recovery-01` | session_recovery | **2** | Two invocations, the second with `--continue`; the verifier proves the second request carried the first run's assistant text (`ACK-91c2`), i.e. session reload. |
| `retry-01` | retry_provider_failure_handling | 1 | The script returns a scripted HTTP 500 and then a text; the verifier requires at least two scripted requests and exit 0. |

Subtotal: **5 tasks, 6 invocations.**

### 1.2 Live-model tasks (agent-quality evaluation)

No mock script exists for these: a scripted answer would test nothing, because the point is the model's own reasoning, review or multi-step work.

| Task | Category | Invocations | Why it needs a live model |
|---|---|---|---|
| `debug-01` | debugging_test_repair | 1 | The model must diagnose `total=$(( total - n ))` from a failing test and fix it; there is no `mock.json`. |
| `review-01` | independent_code_review | 1 | The model must find the seeded off-by-one in `diff.patch` and write `review.md`; quality is judged by the seeded-defect verifier, not by a fixed answer. |
| `long-context-01` | long_context_execution | 1 | The model must find `ENTRY-0731` in a 2,000-line / 126,671-byte ledger; a scripted answer would bypass exactly the context behaviour under test. |
| `team-01` | multi_agent_collaboration | 1 | Requires implementing two modules and having a reviewer check them; the team runtime is the thing under test. |

Subtotal: **4 tasks, 4 invocations.**

### 1.3 The split, stated explicitly

- Tiny dataset total: **9 tasks, 10 invocations per pass** (6 deterministic + 4 live).
- **Deterministic invocations are not live trials.** They must never be counted in a live token budget, a CPS denominator or a repetition count. They run in the mocked suite, not in the live campaign.
- The mocked suite is also where the `retry-01` HTTP-500 path and the `recovery-01` two-invocation reload are proven, so a live campaign does not need to re-test them.
- Not in the tiny dataset: `tamper-01` is a tenth fixture, deterministic, defined in `crates/rally-eval/datasets/tamper/manifest.json` and used by `crates/rally-eval/tests/mocked_run.rs:120` to test verifier isolation (a scripted write to the protected `test.sh` must be detected). 1 mocked invocation; not a live trial either.

---

## 2. The remaining pilot

### 2.1 What is left

| Model | Task | Status | Reservation | Cap check |
|---|---|---|---|---|
| `opencode/deepseek-v4.1-flash-free` | `multi-file-01` | **Already ran**: PASS, 61,448 tokens, $0.00 | 124,192 | spent 61,448 |
| `opencode/deepseek-v4.1-flash-free` | `debug-01` | **Not scheduled** | 124,192 | 61,448 + 124,192 = 185,640 ≤ **250,000** → fits |
| `openai/gpt-6.2-sol` | `multi-file-01` | **Not run** | 124,192 | 124,192 ≤ 400,000 tokens; cost reservation needs the tariff |
| `openai/gpt-6.2-sol` | `debug-01` | **Not run** | 124,192 | 248,384 ≤ 400,000 tokens for both; cost needs the tariff |

Remaining: **one DeepSeek trial** (`debug-01`) and **two Sol trials** (`multi-file-01`, `debug-01`) = **3 trials**. Concurrency 1, no substitution, no fallback (the isolated `cli.json` sets `router.enabled=false`; no other model may appear in a result).

### 2.2 Where the reservation comes from (checked against the code)

`crates/rally-eval/src/budget.rs` defines the per-invocation reservation as:

```
reservation = context + 2 × output + AUXILIARY_REQUEST_RESERVE(16,000)
```

For the pinned manifest limits (`context = 100,000`, `output = 4,096`):

```
100,000 + 2 × 4,096 + 16,000 = 100,000 + 8,192 + 16,000 = 124,192
```

This is exactly the reservation in the pilot's refusal message, so the arithmetic is consistent: one invocation may fill the context, the completion is assumed to be visible output plus up to as much reasoning again, and 16,000 tokens cover title generation and a possible compaction that the harness cannot see from outside.

### 2.3 Is 250,000 actually sufficient for `debug-01`? (arithmetic, not a guess)

```
spent            61,448
reservation     124,192
spent + reserved 185,640
cap             250,000
185,640 ≤ 250,000  →  schedulable, with 250,000 − 185,640 = 64,360 tokens left after the reservation
```

**Yes.** Under the earlier 150,000 cap the same sum (185,640) exceeded the cap and the trial was refused; at 250,000 it fits with 64,360 to spare.

Two caveats, both documented limits rather than guesses:

- The cap is **soft**: it is checked before an invocation and charged after, so a burst can overshoot by the difference between actual and reserved spend ([phase-0-report.md](phase-0-report.md) §7; `budget.rs` reservation is a worst-case *heuristic* for one invocation, not a hard bound on every request inside it).
- The reservation is per **invocation**, not per model request. `debug-01` is one invocation but may make several requests; the reservation assumes they fit within `context + 2×output + 16k`. If they do not, the overshoot is real and the 64,360 headroom is what absorbs it.

### 2.4 The Sol arm

- Tokens: two trials × 124,192 = **248,384 ≤ 400,000**, so token-wise both fit.
- Cost: the reservation cost per trial is
  `(100,000 + 16,000) × p_in + 8,192 × p_out` (cache prices deliberately ignored: the worst case is no cache).
  Two trials fit the $2.00 cap only if `2 × (116,000 × p_in + 8,192 × p_out) ≤ 2.00`, i.e.
  `116,000 × p_in + 8,192 × p_out ≤ 1.00` per trial.
- `p_in`/`p_out` for `openai/gpt-6.2-sol` are **UNKNOWN**: the catalog returns `cost: []`. Until the owner supplies the tariff, the harness correctly refuses to spend, because an unknown cost is not zero (`budget.rs` check).

---

## 3. Minimum Baseline A campaign for the first Phase 1 experiment

The first Phase 1 experiment on the critical path is **HO-05** (grep/glob byte caps; [roadmap.md](roadmap.md) §3, §6). Baseline A is the current harness, so it must exercise the tasks where search and tool output dominate.

### 3.1 Design

| Dimension | Minimum | Why |
|---|---|---|
| Tasks | **2**: `long-context-01`, `debug-01` | The only live fixtures that stress large tool output and multi-step tool use. `long-context-01` carries the 126,671-byte ledger (the HO-05 scenario); `debug-01` exercises shell/test output and retry paths. `review-01` is the recommended third only if budget allows; `team-01` is excluded because it is the most expensive and HO-05 does not need a team. |
| Models | **1** pinned model, identical in A and B | [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §2.1 pins one model for A. A second model buys robustness against model-family regressions (RSK-22), not power at this N. |
| Repetitions | **3** per task per run | The minimum for a stochastic estimate; HarnessTax used 3 on its short sets. 1 repeat is a smoke test, not a comparison. |
| Baseline runs | **2** independent A series | §2.1 requires A twice to estimate noise. |
| Runs (A only) | 2 tasks × 3 repeats × 2 series × 1 model = **12** | |
| Runs for the paired experiment | 12 A + 12 B = **24** | B must use the same tasks, repeats, model and limits. |

Cache conditions are a **recorded variable, not a group**: every run starts a fresh session (first request cold, later steps warm), and the ledger records per request the cache read/write tokens, the prefix hash and the provider cache TTL when reported. No task is assigned to a "cold group" or a "warm group"; both arms see the same distribution, and a resumed session (`--continue`) is marked warm.

### 3.2 Budget formulas

Let `T(task, model)` be the tokens one run consumes, and `C(task, model)` its cost.

```
Tokens(A minimum) = tasks × repeats × baseline_runs × models × E[T]
                  = 2 × 3 × 2 × 1 × E[T]
                  = 12 × E[T]

Paired experiment = 24 × E[T]        (A twice + B twice)

USD = Σ_runs C,   C = (I × p_in + O × p_out + CR × p_cache_read + CW × p_cache_write) / 1,000,000
```

With `E[T]` replaced by the single observation `S = 61,448` (a placeholder, clearly not a reliable estimate):

```
Tokens(A minimum) ≈ 12 × 61,448 = 737,376
Paired experiment ≈ 24 × 61,448 = 1,474,752
```

These are **H**: one observation from one model on one small task. `long-context-01` sends a 126,671-byte file through the window and is plausibly more expensive, so the numbers are more likely a floor than a ceiling.

For USD, the only measured cost is $0.00 (free tier). For a paid model the formula above cannot be evaluated until its tariff exists; a budget should be `k ×` the formula with `k` a headroom factor the owner chooses (no factor is recommended here, because none is measured).

### 3.3 Correcting the 78-trial extrapolation

The earlier proposal ([phase-0-report.md](phase-0-report.md) "Proposed full Baseline A campaign") said 78 trials ≈ 4.8M tokens and then "about 5M tokens per model". Both cannot be right. Exact arithmetic with `S`:

```
13 tasks × 2 models × 3 repeats = 78 trials
78 × 61,448                    = 4,792,944   ≈ 4.79M tokens, COMBINED across both models
39 trials per model × 61,448   = 2,396,472   ≈ 2.40M per model

5,000,000 / 61,448             = 81.37 trials per model
10,000,000 / 61,448            = 162.74 trials combined
162.74 / 78                   = 2.086
```

So **5M per model means 10M combined**, which is 2.09× the 78-trial figure, not the same plan: it corresponds to ~163 trials, i.e. ~81 per model, i.e. ~6.3 repeats per task per model at 13 tasks. The "4.8M" number was a combined total, and "5M per model" doubled it by relabelling. Also note the 13-task basis is not traceable to the tiny dataset (9 tasks); it is a hypothesis from the report, not a pinned set.

All of this remains **H** and is built on one observation.

### 3.4 What the minimum campaign can and cannot decide

- **Can:** estimate run-to-run cost variance for two tasks, check that the ledger reconciles on live runs, and give a directional cost read for HO-05.
- **Cannot:** support a success-rate equivalence claim. Six pairs over two tasks give an almost meaningless bootstrap interval for success; HarnessTax's own 30–63 tasks detect a 10% success gap only about half the time ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §7.6 power note). The result will be "no detectable difference" at best, which is not "equal".

---

## 4. How many repetitions are defensible on a small budget

**Recommendation: 3 repeats per task per arm, 2 tasks, 1 model, two A series (12 A runs).** Fewer than 3 repeats cannot separate a task's difficulty from run noise; more than 3 is worth paying for only when a specific small effect must be resolved, and then it is better to add repeats to the *same* tasks than new tasks with 1 repeat, because the paired design already cancels task difficulty and the remaining variance is within-task.

What [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §7.6 says about underpowered samples, applied here:

- Rule 5 (**inconclusive**): when N is below what the power note says is needed, report the direction, do not rank by CPS, and do not ship on it alone.
- The power note requires every report to state N, repeats and the smallest detectable effect, and to label directional results as such.
- Absence of a detectable difference is not evidence of no difference; equivalence needs rule 3 (TOST with a pre-registered margin).
- Never add runs after seeing the result, and never re-run until a favourable sample appears.

So the minimum is enough to *start* the measurement, not to *decide* a success-rate question. The honest plan is to pre-declare the campaign as inconclusive-unless-the-interval-excludes-0, and to treat CPS as the only metric with any resolution at this N.

---

## 5. Hypotheses and unknowns

**H**
- H1: `S` overestimates the cost of `debug-01` but underestimates `long-context-01`. Not measured.
- H2: repeats reduce variance more than extra tasks at this budget. Not measured.
- H3: a second model changes the ranking of harness variants. Not measured (the pilot has one live model).
- H4: the 78-trial figure is a reasonable order of magnitude for a full campaign. Based on one observation.

**UNKNOWN**
- The tariff (input/output/cache prices) of `openai/gpt-6.2-sol`: the catalog returns `cost: []`.
- The true per-task token distribution `T(task, model)`; only one value exists.
- Whether `debug-01` stays within its 124,192-token reservation.
- The cache-read mismatch from the pilot (step-event JSONL 31,104 vs provider report 0) is still open ([phase-0-report.md](phase-0-report.md) "Accounting finding (open)"); until it is explained, any per-source token split on live runs is provisional.
- Whether the mocked-only tasks can run in live mode at all; the manifest declares them `mocked`, so they are not assumed usable for live trials.

---

## 6. Open questions for the owner

1. Approve the remaining pilot (3 trials) and the DeepSeek cap of 250,000 / Sol cap of 400,000 tokens and $2.00.
2. Provide the Sol tariff, or exclude the Sol arm and say so.
3. Choose the one Baseline A model, and whether the 12-run minimum or the 24-run paired experiment is the first purchase.
4. Accept the stated consequence that the first campaign is underpowered for success rate and can only support a cost/directional decision.
