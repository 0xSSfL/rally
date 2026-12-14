# Paired A/B report — HO-<NN>: <title>

- **Status:** draft | pre-declared | finished
- **Date:**
- **Owner:**
- **Protocol:** [benchmark-and-evaluation.md](../benchmark-and-evaluation.md) §7.6; metric row §7.7 for HO-<NN>.
- **Result JSON:** `<path>` · **Manifest:** `<path>` · **Raw runs:** `<dir>`

A finished comparison fills every field. An unknown field is written `UNKNOWN` with a reason, never
guessed. This template reports a comparison; it is not a measurement by itself.

## 1. Identity tuple

| Field | Arm A (control) | Arm B (treatment) |
|---|---|---|
| rally checkout commit | `<sha>` | `<sha>` |
| rally binary sha256 / version line | `<sha>` / `<line>` | `<sha>` / `<line>` |
| dirty tree | `<true/false>` | `<true/false>` |
| Flags under test (the only difference) | `<flags>` | `<flags>` |
| Adapter name / version | `<name>` / `<ver>` | `<name>` / `<ver>` |
| Dataset name / version / manifest sha256 | `<name>` / `<ver>` / `<sha>` | same |
| Model provider / id / variant | `<provider>` / `<model>` / `<variant>` | same |
| Reasoning effort / parameters | `<value>` | same |
| Context / output limits | `<n>` / `<n>` | same |
| Tool permissions (auto, agent, allowed/denied) | `<record>` | same |
| Config files (path: sha256) | `<list>` | same |
| Budget (tokens / USD / wall clock) | `<values>` | same |
| Price list source / date | `<source>` / `<date>` | same |
| Verifier command / version | `<cmd>` / `<ver>` | same |
| Host / region / run date | `<host>` | same |

If any row differs between arms other than the flags under test, the comparison is not paired and
is excluded from the verdict.

## 2. Pre-declaration (recorded before the first run)

- **HO task:** HO-<NN> · **Metric (from §7.7):** `<metric>` · **Direction:** lower | higher is better
- **Success margin:** ±10 percentage points (fixed by the protocol).
- **Cost-ratio margin:** `<relative %>` or `none registered` (then no cost-equivalence claim).
- **N tasks / repeats:** `<n>` / `<n>` · **Task ids:** `<list or dataset pin>`
- **Stopping rule:** `<pre-declared N, budget, guardrail stop>`
- **Analysis version (script or commit):** `<ref>`
- **Pre-declaration hash / date:** `<sha256>` / `<date>`

Any field changed after the first run: `<yes/no and what>`; a `yes` makes this report exploratory.

## 3. Tasks

| Task id | Category | Fixture sha256 | Expected | Repeats |
|---|---|---|---|---|
| `<id>` | `<category>` | `<sha>` | pass | `<n>` |

## 4. Runs

| | Arm A | Arm B |
|---|---|---|
| Started / kept | `<n>` / `<n>` | `<n>` / `<n>` |
| Pass / fail / error / timeout / interrupted / skipped | `<n>` each | `<n>` each |
| Cap-outs | `<n>` | `<n>` |
| Runs deleted | 0 (no run is ever deleted) | 0 |

Every started run is kept with its manifest. A cap-out is not a success.

## 5. Per-arm results

| Config | Tasks (N) | Repeats | Successes | Success rate [95% CI] | Total cost | CPS [95% CI] | Tokens/success | Cache eff. | Retries | Compactions | Wall clock p50/p90 | Human min | Review accept | Regressions |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| A | | | | | | | | | | | | | | |
| B | | | | | | | | | | | | | | |

An empty cell is a missing measurement, not a zero. Report the cost source (reported vs catalog)
once per comparison; never mix them.

## 6. Paired results

| Quantity | Estimate | 95% CI | Test | Result |
|---|---|---|---|---|
| Success delta (B − A) | `<pp>` | `<lo, hi>` | paired sign-flip p | `<p>` |
| Cost ratio (B / A) | `<ratio>` | `<lo, hi>` | bootstrap | |
| CPS ratio (B / A) | `<ratio>` | `<lo, hi>` | bootstrap, tasks resampled | |
| TOST success (margin ±10 pp) | — | 90% CI `<lo, hi>` | TOST | pass / fail |
| TOST cost (margin `<m>`) | — | 90% CI `<lo, hi>` | TOST | pass / fail / not registered |
| Guardrails (§1.3) | `<counts>` | | | no regression / regression |

Per-task deltas are in the appendix (one row per task and repeat), computed before these aggregates.
If several HO tasks are compared in one batch, report the Holm-corrected p-values.

## 7. Verdict

- **Verdict:** accept improvement | reject | similar (equivalent) | no detectable difference |
  inconclusive (underpowered)
- **Applied rule:** §7.6 rule `<1–5>`
- **One-line rationale:**
- **Consequence:** `<ship / drop / re-scope / collect more data>`

## 8. Power and limitations

- N tasks, repeats, and the smallest effect this design could detect: `<values>`.
- HarnessTax's own power analysis (a true 10% success gap detected about half the time at 30–63
  tasks; arXiv:2612.05657) is a prior for what this design can see; it is not a rally result.
- Contamination (public tasks), model drift, partial/missing fields, rubric subjectivity,
  unmeasured auxiliary spend and anything else that limits the reading: `<list>`.

## 9. Foreign numbers

No number from HarnessTax, SWE-bench, Terminal-Bench or any other project appears as rally's
result in this report. Any external number quoted below keeps its project attribution and pinned
conditions: `<none or attributed list>`.
