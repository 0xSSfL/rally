# Benchmark and evaluation

- **Status:** planning document. It defines how rally measures a harness change; it does not
  report a measurement yet. Every baseline value below is a value **to be taken**, not a value
  known today.
- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Inputs:** [`notes/audit-core.md`](notes/audit-core.md),
  [`notes/audit-orchestration.md`](notes/audit-orchestration.md),
  [`notes/research-b.md`](notes/research-b.md) (HarnessTax, Terminal-Bench and SWE-bench records).
- **Sibling documents:** [README.md](README.md), [current-state-audit.md](current-state-audit.md),
  [competitor-research.md](competitor-research.md), [target-architecture.md](target-architecture.md),
  [optimization-workstreams.md](optimization-workstreams.md), [roadmap.md](roadmap.md),
  [risk-register.md](risk-register.md), [open-decisions.md](open-decisions.md). Some of these are
  written in parallel; a link may not resolve until its document lands.

---

## 0. Purpose and rules

The plan proposes several harness changes (prompt and cache hygiene, tool discovery/output,
repository maps, persistent memory, validated skill retrieval, adaptive solo/team). None of them is
worth shipping unless it can be shown to improve rally **without hiding a regression**. This document
defines the measurement, not the changes.

Rules that hold for every table, chart or sentence produced under this document:

1. **No number without its context.** Any reported value states the model and version, the rally
   commit, the dataset and version, the number of tasks and repeats, the verifier, the cost source
   and the date. A bare percentage is not a result.
2. **Another harness's result is never rally's result.** HarnessTax, SWE-bench, Terminal-Bench and
   every competitor number in this file are attributed to the project that reported them. rally has
   not been run on them as part of this plan.
3. **Baselines are measured, not assumed.** "The current baseline" means Ablation A, run under the
   protocol below. No value is copied from another harness or from intuition.
4. **Failed runs are not free.** Cost per success includes the cost of every failed attempt in the
   numerator. Deleting failures is the easiest way to fake a harness improvement.
5. **A non-significant difference is not equivalence.** It is reported as "no detectable
   difference", with the interval, and equivalence is claimed only with a pre-registered TOST-style
   bound.
6. **Comparisons are paired.** Two harnesses are compared on the same tasks, same model, same time
   budget; unpaired comparisons are descriptive only.

Hypotheses in this document are labelled `H-…` and are proposals, following the convention of
[target-architecture.md](target-architecture.md). Facts about rally carry a `file:line` from the two
audits.

---

## 1. Metrics

### 1.1 Primary metric

**Cost per independently verified successful task (CPS).**

```
CPS = sum of all billed cost over all attempts (successful and failed)
      ───────────────────────────────────────────────────────────────────
      number of tasks whose result was independently verified as correct
```

- **Cost**: the ledger total from §3 (all roles, all recovery spend, cache read/write included,
  actual provider price where reported, catalog price otherwise).
- **Independently verified**: the verifier is not the agent that produced the result and is not a
  free-form self-report. Accepted verifiers are the benchmark's official test script, rally's own
  test suite, a seeded-defect check for review tasks, or a human/rubric review for design tasks.
- **Why a ratio and not a score:** HarnessTax's central finding is that the harness moves cost much
  more than success (cost gaps detectable in 51/72 comparisons, success in 2/72; arXiv:2612.05657).
  A metric that only counts success would hide exactly the effect rally is trying to optimize.

CPS is a ratio of two uncertain quantities. It is reported with a 95% interval from a bootstrap that
resamples **tasks** and recomputes numerator and denominator together (§7.3), never as a point
estimate alone. When a configuration has zero verified successes, CPS is undefined: report
`∞ (0 successes)`, the total spend, and the success rate, and do not rank it by CPS.

`H-B1`: a harness change is accepted only if CPS improves or is equivalent (with a pre-registered
margin) and no guardrail metric (§1.3) regresses. A success-rate gain that costs more than it saves
is a product decision, not an automatic win.

### 1.2 Secondary metrics

All are reported alongside CPS, per configuration, with the same pairing and intervals where
applicable. "Source" says where the value comes from today or what must be added.

| Metric | Definition | Unit | Source |
|---|---|---|---|
| Success rate | verified successes / attempted tasks | % | verifier |
| Tokens per success | (input + output + reasoning + cache read + cache write) over verified successes | tokens | usage records |
| Input tokens | non-cached prompt tokens, per request | tokens | `TokenUsage.input`, `publisher.rs:210-222` |
| Output tokens | visible output only; reasoning is separate (the mapping defines output as output − reasoning) | tokens | `types.rs:963-1007` |
| Reasoning tokens | hidden reasoning, reported separately and priced with output | tokens | `types.rs:963-1007`, `usage.rs:55-77` |
| Cache-read tokens | tokens served from the prompt cache | tokens | `publisher.rs:210-222` |
| Cache-write tokens | tokens written to the prompt cache | tokens | `publisher.rs:210-222` |
| Cache efficiency | cache read / (input + cache read + cache write); plus cache savings in USD when every model has a known price | ratio, USD | `provider_usage.rs:354-377` computes savings only when all prices are known |
| Actual provider cost | the endpoint's reported cost when present (a reported 0 is authoritative), otherwise catalog pricing | USD | `usage.rs:55-77` |
| Catalog-estimated cost | tokens × catalog tier price, recorded separately so the two are never mixed silently | USD | `usage.rs:55-77` |
| Team cost | ledger total across lead, every worker, the reviewer and recovery, for one team generation | USD | must be computed from the ledger; today no team cost exists (see §3.6) |
| Model calls | every request to a model, including subagent, title, compaction and warming calls | count | `StepEnded`/`StepFailed` plus `UsageRecorded` |
| Tool calls | every tool invocation, by tool name | count | tool events |
| Retries | provider retries and their cost | count, USD | `step.rs:423-457`, `retry.rs:76-102` |
| Compactions | compaction events, their trigger (auto / overflow / manual), and their cost | count, USD | `CompactionStarted/Ended/Failed`, `compaction.rs:923-936` |
| Wall clock | start to end of the run, excluding time waiting on a human | seconds | session events |
| Time to success | wall clock of verified-successful runs, median and p90 | seconds | session events |
| Human interventions | approvals answered, questions answered, manual edits after the run, minutes of human time | count, minutes | TUI/approval events |
| Review acceptance | approved reviews / completed reviews; corrections requested; rounds per task | ratio, count | team board review events |
| Regression rate | tasks where a test that passed at the base commit fails after the change, or a previously fixed bug reappears | % | verifier diff |
| Retrieval accuracy | precision/recall of retrieved files, lines or facts against a ground-truth set, and hit@k | ratio | scenario verifier |
| Memory freshness | age of the entries used at retrieval time, and the stale rate (entries contradicted by the current repo) | days, % | memory store + verifier |
| Skill reuse | skill loads, distinct skills, loads followed by success, and the always-listed description cost | count, tokens | skill tool events |
| Team vs solo efficiency | CPS(team) / CPS(solo) and tokens-per-success(team) / tokens-per-success(solo), with intervals | ratio | ledger + verifier |

### 1.3 Guardrail metrics

These do not define success but must not regress: number of permission denials and approval prompts,
safety-policy blocks, context-overflow errors, failed tool calls, dropped/undecodable messages
(`history.rs:106-115` silently drops them today), and crashes or aborted sessions.

---

## 2. Baseline measurement plan

### 2.1 What "baseline" means

Ablation A (§5): the current harness at a pinned commit, default settings, one pinned model, on the
pinned task set. It is measured **before** any change, twice, to estimate noise (the two runs use
identical settings and are compared to each other, not to a target). If the two baseline runs differ
by more than the noise bound the team is willing to live with, the task set or the harness is not yet
stable enough to compare anything, and that is the finding.

The baseline protocol, per run:

1. Pin the rally binary by git commit and record it.
2. Pin model, provider, variant, reasoning effort and account/credential label.
3. Pin the settings files (`cli.json`, `rally.json[c]`, agent definitions) by hash.
4. Pin permissions: approval mode, sandbox, allowed tools, network on/off.
5. Pin limits: step cap, output cap, wall-clock cap, dollar cap.
6. Pin the task: repository commit, task text (hash it), fixture container image, verifier command.
7. Run, record everything in the ledger (§3), keep the full trajectory and the final patch.
8. Verify independently, record the verdict and the reason.
9. Store one manifest per run plus one aggregate per (task, configuration).

### 2.2 Required fields per run

These are the minimum, and every one has a known source or a known gap today:

| Field | What is recorded | Source today | Gap |
|---|---|---|---|
| Input tokens | non-cached prompt tokens | `TokenUsage.input` on `StepEnded`, `publisher.rs:210-222` | none for assistant steps |
| Output tokens | visible output | same | reasoning is a separate field; never add it twice |
| Reasoning tokens | hidden reasoning | same | priced with output in `usage.rs`, so cost ≠ output-only price |
| Cache-read tokens | cached input read | same | no hit-rate metric exists beyond raw read/write (audit-core B8) |
| Cache-write tokens | input written to cache | same | same |
| Actual provider cost | reported cost, else catalog | `usage.rs:55-77` | two sources possible; must record which |
| Team cost | all roles and recovery for one generation | ledger (to be built) | no team-level cost exists today; team state has only message/wake counters (`team.rs:40-51`) |
| Model calls | every request, including auxiliary | `StepEnded` + `UsageRecorded` | auxiliary calls are not in the per-provider report (see §2.3) |
| Tool calls | by tool name | tool events | nested CodeMode calls are only visible inside `execute` |
| Retries | count and cost | `step.rs:423-457` | retry spend is billed but not labelled as retry in usage |
| Compactions | count, trigger, cost | `CompactionStarted/Ended/Failed`; `compaction.rs:923-936` | recorded as auxiliary usage, not per provider |
| Wall clock | duration | session events | human wait time is not separated by default |
| Human interventions | approvals, questions, edits | TUI events | no aggregate exists |
| Success | verified verdict + reason | verifier | no verifier exists for some task categories yet |

### 2.3 The known measurement gap

rally records assistant-step usage on `StepEnded`/`StepFailed` (`step.rs:494-523`) and auxiliary
usage as `UsageRecorded` events: title generation (`title.rs:126`), generate/warming
(`generate.rs:151-156`) and compaction (`compaction.rs:923-936`). The projector folds both into
session totals (`crates/rally-storage/src/projector.rs:275`). But the per-provider usage query reads
**only** `session_message` rows of `type = 'assistant'` (`provider_usage.rs:611-649`). Usage that was
recorded only as `UsageRecorded` therefore has no provider/model row, and `rally usage`
(`crates/rally/src/commands/usage.rs:31-47`), the backend view
(`crates/rally-backend/src/rally_usage.rs:1-32`) and the TUI `/usage` dashboard
(`crates/rally-tui/src/api/mod.rs:272`) cannot attribute it.

Consequences that the baseline must handle explicitly:

- The session footer and the usage dashboard can disagree by exactly the auxiliary spend
  (audit-core D1). A baseline taken from the dashboard would **understate** cost.
- Background compaction summaries are billed even when the held summary is never used
  (`compaction.rs:923-936`, `1497-1513`).
- Warming pings are full-context `generate` requests, recorded as generate usage and not written to
  history (`generate.rs:123-124`, `151-156`). The interval defaults to 4 minutes when it cannot be
  derived from the cache TTL, over a 30-minute window (`warming.rs:29`, `31-36`), so a window can
  hold roughly seven pings (`warming.rs:362-395`).
- Retries re-send the whole request (`step.rs:423-457`), so a retried step is billed more than once.
- Subagents share the parent's prompt-cache key (`runner.rs:927`, `947-948`), so cache savings cannot
  be attributed to one role purely from provider data.
- Bedrock builds an inclusive input total as `inputTokens + cacheRead + cacheWrite` but sets
  `non_cached_input_tokens = inputTokens` (`bedrock_converse.rs:625`, `636-647`). If Bedrock's
  `inputTokens` already includes cache tokens, cost would double count them. The provider semantics
  are UNKNOWN (audit-core H), so Bedrock runs are marked and excluded from cross-provider cost
  comparisons until verified.

`H-B2`: before the first baseline is trusted, run one task and reconcile three totals: the ledger,
the session footer, and `rally usage`. The difference is recorded as the **measured auxiliary gap**
for that run. It is a measurement, not an estimate, and it is reported with every baseline until the
underlying recording is fixed.

---

## 3. Cost attribution

### 3.1 The ledger

`H-B3`: every model request produces exactly one ledger row, keyed by
`(root_session, session, run, turn, step, request_id, message_id)` with the fields:

```
role            parent | worker | reviewer | recovery
recovery_kind   retry | compaction | warming | title | generate | none
provider, model, variant, credential_label
input, output, reasoning, cache_read, cache_write
cost, cost_source (reported | catalog)
regression_of   request_id of the earlier request this one replaces (retries, compaction)
task_id, harness_config, timestamp
```

The invariant: **the ledger total equals the sum of the rows, and every row belongs to exactly one
role.** Team totals, CPS and every ratio are derived from the ledger, never from one session's
footer.

### 3.2 Roles

- **Parent (lead):** the root session's own model and tool calls. It does not include anything its
  children did. A child's spend is never copied into the parent's row set.
- **Worker:** each subagent's own requests, booked to that child session. Its tools, retries and
  compactions belong to it.
- **Reviewer:** the reviewer is a distinct member of the team generation (`host.rs:489-494`,
  `team.rs:257-261`) and gets its own bucket, even when it runs on the same model as the author
  (rally has no runtime check that a reviewer uses a different model: `subagent.rs:20-21,43`,
  `staffing.txt:6`, `agent.rs:189` are advisory only). Review acceptance without the reviewer's
  model identity would be uninterpretable.
- **Recovery:** retries, compaction (manual, overflow and background precompute), warming, title
  generation and other `generate` calls. Recovery is a **tag on the row that incurred it**, not an
  additional row: a retry is one attempt row tagged `retry` plus its original row, both counted once.
  This is how "recovery share = recovery rows / all rows" avoids double counting.

### 3.3 Roll-up rules (no double counting)

1. **One row, one request.** A request is never booked both to a role and to a recovery bucket; it
   has one role and an optional recovery tag.
2. **Parent ≠ sum of children.** The parent row set contains only the parent's requests. The team
   total is `lead + workers + reviewer + recovery across all of them`, computed once at the root.
3. **Cache tokens are part of their request**, never separate requests. Summing input + cache read +
   cache write is the prompt; only `input` is non-cached.
4. **Reasoning is not a second output.** `TokenUsage.output` excludes reasoning (`types.rs:963-1007`),
   so display tokens are `output + reasoning`, while cost already prices `output + reasoning`
   (`usage.rs:55-77`). Metrics that add reasoning twice are wrong.
5. **Forks and seeds do not re-bill the prefix.** A seeded child re-sends the parent's prefix
   (`history.rs:187-220`); the parent's rows already paid for it. `provider_usage` already avoids
   fork double counting with a SQL filter on `session.fork_session_id` and time
   (`provider_usage.rs:611`, `623-625`); the eval ledger applies the same rule.
6. **One cost source per comparison.** Reported cost and catalog cost are never mixed across the two
   sides of a comparison; the `cost_source` field makes the choice auditable.
7. **Provider price list is pinned** by version/date for the whole experiment, because catalog prices
   change over time.

### 3.4 Productive vs billed cost

Two sums are reported for every successful run:

- **Billed:** everything the ledger contains (what the user paid).
- **Productive:** rows on the final successful trajectory (the requests whose results are in the
  final patch/answer chain).

The difference is **overhead share** = 1 − productive / billed. It is descriptive, not a verdict: a
failed exploration can be productive in the sense that it led to the fix. The honest label is
"billed vs final-trajectory", and it is used to explain *where* cost goes (retries, compaction,
dead ends), not to hide it from CPS.

### 3.5 What rally records today (facts)

- Cost prefers the endpoint's reported cost (a reported 0 is authoritative), else catalog tier
  pricing; the tier is chosen by input + cache read + write (`usage.rs:55-77`).
- Step usage rides on `StepEnded`/`StepFailed` (`step.rs:494-523`).
- Title, generate and compaction usage are `UsageRecorded` (`title.rs:126`, `generate.rs:151-156`,
  `compaction.rs:923-936`) and are folded into session totals (`projector.rs:275`).
- `provider_usage` aggregates by provider → model → credential label, counts distinct sessions, and
  avoids fork double counting (`provider_usage.rs:246-352`, `611-625`).
- Cache savings are computed only when every contributing model has a known price
  (`provider_usage.rs:354-377`).

### 3.6 What is missing (facts)

- No per-provider attribution of auxiliary usage (§2.3).
- No team-level cost or effort bound: the roadmap lists it as planned
  (`plan/team-collaboration/roadmap.md:54-56`) and the team state keeps only message/wake counters
  (`team.rs:40-51`).
- No retry/compaction/warming labels in the usage records.
- No aggregate of human interventions.
- No cache hit-rate metric beyond raw read/write tokens; the estimated-vs-measured prompt is a local
  variable (`runner.rs:916-918`).

`H-B4`: the eval ledger is an analysis layer over existing events, not a new source of truth. If a
field cannot be derived, the run is marked `partial` and the missing field is named, never filled
with a guess.

---

## 4. Reproducible benchmark suite

### 4.1 What is pinned for every task

| Dimension | Pinned value recorded |
|---|---|
| Repository | URL + full commit SHA + dirty/clean state |
| Task | Task text, hashed; expected files; hidden or visible tests |
| Fixture | Container image digest, OS, toolchain versions |
| Model | Provider, model ID, variant, reasoning effort, context window |
| Settings | `cli.json`, `rally.json[c]`, agent files, each by hash |
| Permissions | Approval mode, sandbox, allowed/denied tools, network policy |
| Limits | Step cap, output cap, dollar cap, wall-clock cap |
| Harness | rally commit, build profile (debug/release), plugin/MCP set |
| Verifier | Command, version, and whether it is the official benchmark verifier |
| Date and host | Run date, CPU/RAM class, region (for pricing/latency) |

A run that cannot state one of these is not comparable and is excluded from CPS, though it may stay
in the appendix.

### 4.2 Task categories and scenario shapes

Eleven categories. Each scenario entry defines what the task exercises, the fixture type, the
verifier and the failure it is designed to expose. These are designs, not results; no success rate is
claimed.

| # | Category | Scenario shape | Verifier | What it exposes |
|---|---|---|---|---|
| 1 | Simple change | One small, localized edit in a pinned fixture repo (e.g. a failing assertion or a wrong constant) | Existing unit test must pass | Overhead: if a one-line change costs many turns/tools, the harness is bloated |
| 2 | Multi-file implementation | A feature that touches several files and needs a new test to pass | Hidden test suite + existing suite | Coordination, planning, edit tool quality |
| 3 | Repo exploration | Answer a structural question ("where is X handled, and what calls it?") on a pinned repo | Exact file/line set or rubric-checked answer | Repository maps, search tools, context economy |
| 4 | Debugging | A failing test with a real stack trace; fix the cause without breaking the suite | Test passes and full suite stays green | Long tool outputs, hypothesis discipline, regression rate |
| 5 | Architecture | Produce a design decision or plan for a pinned codebase question | Rubric + human review (two reviewers) | Reasoning quality, not unit-testable; human time |
| 6 | Review | A diff with planted defects (wrong boundary, missing null check, security bug) | Seeded-defect recall and false-positive count | Review tooling, reviewer role, precision vs recall |
| 7 | Test repair | Fix broken/flaky tests without changing product behaviour, or fix the product so the test is honest | Tests pass; product diff checked against expected set | Distinguishing symptom from cause |
| 8 | Long-running | A task that cannot finish in one context window; requires many turns and at least one compaction | Final artifact test + continuity checklist | Compaction, handoff, memory, recovery |
| 9 | Memory retrieval | Facts established early ("module X is deprecated", "the key lives in Y") must be recalled after a context change | Exact-fact checks at later turns | Memory write/read, freshness, retrieval precision |
| 10 | Context recovery | Kill or compact mid-task, then resume from persisted state | Task completes; no repeated work; no lost decision | Session durability, progress artifacts, resume |
| 11 | Multi-agent collaboration | A task that justifies a team: independent subtasks + a review | Final artifact test + board state + per-role ledger | Team cost, solo/team decision, review usefulness |

`H-B5`: categories 1–4 are cheap and can carry many repeats; 5 and 11 are expensive and carry few,
so their intervals will be wide and their results are reported as directional unless the task count
is increased. That asymmetry is a property of the budget, and it is stated rather than hidden.

### 4.3 Controls

- **Same task container** for every harness compared.
- **Network off by default** for coding tasks; a task that needs network declares it.
- **No task text edits** after the first baseline run; a changed task is a new task id.
- **Isolated HOME/XDG** so no real config leaks in, as rally's integration tests already do.
- **Fresh session per run**, fresh workspace clone at the pinned commit.
- **Time and cost caps** identical across configurations; a run that hits a cap is recorded as a cap-out, not a success.
- **Repeats:** at least three for short tasks when the budget allows, one for long tasks when it
  does not. This mirrors HarnessTax (3 runs for SWE-bench Lite/TB2, 1 for TB4/TB-Science) and is a
  design choice, not a measurement. Configurations compared to each other always use the same
  repeat count.
- **Verifier isolation:** the verifier runs in a fresh container from the final patch, not in the
  agent's workspace, and never reuses the agent's shell state.
- **Blind review:** for rubric tasks the reviewer does not know which harness produced the artifact.

### 4.4 The memory and notes evaluation (Phase 4)

This is the evaluation for HO-21–HO-25 and HO-41–HO-46. It uses the existing `rally-eval` harness
and the §7.6 protocol; it adds fixtures and reads, not a framework.

**Design.** Equivalent tasks, paired: the same task, model, limits and verifier, run once
**without** retrieved knowledge (arm A) and once **with** it (arm B). The only variable is the
knowledge available. HO-23 can add a third arm (imported memory vs live retrieval) with the same
pairing. The task set is drawn from the existing categories that test this: 3 (repo exploration),
9 (memory retrieval) and 10 (context recovery); a task is only eligible if its verifier can tell
whether the answer used the note or guessed.

**Fixture vault.** Synthetic, never the user's real vault: several projects, canary strings, a
decoy project, a stale note, an oversized note and one poisoned note. The repository contains no
real path, credential or private content.

**Metrics (the eight reads required for this evaluation).**

| Metric | Definition | Source |
|---|---|---|
| Success rate | verified successes / attempted tasks | verifier |
| Tokens per successful task | (input + output + reasoning + cache read + write) over successes | usage records |
| Cost per successful task | CPS (§1.1) | ledger |
| Retrieval relevance | precision, recall and hit@k of retrieved notes against a human-labelled gold set per task | scenario verifier |
| Unnecessary context injection | injected tokens outside the gold set ÷ injected tokens, plus the count of injected notes not used | scenario verifier |
| Knowledge freshness | age of the entry at retrieval time; stale rate = entries contradicted by the vault | memory store + verifier |
| Cross-project leakage | runs where a note from another project appears in any model-visible content (prompt, subagent message, tool output) | canary scan of the run's model-visible records |
| Unauthorized memory access | reads or writes outside the configured scope, or by an agent without the scope | path audit + permission events |

**Decision rule.** §7.6 with CPS as the primary metric. Cross-project leakage and unauthorized
access are not traded against cost: any non-zero count is a **guardrail stop** and the feature
fails. Retrieval relevance and unnecessary injection are reported descriptively unless a threshold
is pre-registered. `H-B8`: the memory and notes features ship only if the paired CPS interval does
not worsen and leakage and unauthorized access are both zero; a success gain alone is not enough.

**Power.** The task count is set by D8. HarnessTax's power analysis (a 10% success gap detected
about half the time at 30–63 tasks; §8.3) is the prior: with few tasks this evaluation reports
intervals and "no detectable difference", never equivalence.

**Runs.** Every run is kept with its manifest (§7.6); the report uses
[`templates/paired-report.md`](templates/paired-report.md). No number from another project is
quoted as rally's.

---

## 5. Ablation studies (A–H)

Each ablation changes **one** thing relative to A. H is the only combined one. Every ablation runs on
the same task set and is reported with the same metrics, so the table reads as one row per
configuration.

| ID | Configuration | Single variable | Hypothesis (to test, not assumed) | Primary read |
|---|---|---|---|---|
| A | Current baseline | none | The reference everything is compared to | CPS, all metrics |
| B | Optimized prompt/cache | Prompt content and ordering, prefix stability, cache-friendly placement | Smaller stable prefix + more cache reads lowers cost without lowering success | cache read/write, prefix vs accumulated cost, CPS |
| C | Tool discovery/output | Advertised tool surface, deferred discovery, output caps/truncation | Fewer advertised tools and bounded outputs cut tokens and failed tool calls | tool-definition tokens, tool calls, output tokens, CPS |
| D | Repository maps | A TOC/map of the repo injected instead of large instruction blobs | Progressive disclosure improves exploration accuracy at lower context cost | retrieval accuracy, exploration turns, CPS |
| E | Persistent memory | Durable memory across sessions | Memory reduces repeated discovery on recurring tasks without stale-fact regressions | memory freshness, retrieval accuracy, CPS on repeated tasks |
| F | Validated skill retrieval | Skills loaded on demand and validated before use | Fewer wrong skill loads, higher success per load | skill reuse, loads followed by success, CPS |
| G | Adaptive solo/team | Solo/team decision driven by measured task signals, not only the keyword heuristic (`triage.rs:122-228`) | Teams are used only when their CPS beats solo | team vs solo efficiency, CPS |
| H | Combined | B–G together | Effects interact; the combined result is not the sum of A–G | CPS, interactions |

### 5.1 Rules for reading ablations

- **Ablation A is run first and repeated.** B–H are compared against the same A run, paired by task.
- **One variable.** If B also changes a tool description, it is C, not B, and the report says so.
- **Interactions are measured, not summed.** The expected combined effect is `A + (B−A) + (C−A) + …`
  only if the variables are independent; the actual H result is compared against that sum and the
  difference is the interaction, reported explicitly.
- **A negative ablation is a result.** If D does not help, the conclusion is "no detectable
  improvement under this task set", and the feature is re-scoped or dropped, not re-run until it wins.
- **Stop rule.** An ablation is stopped early when a guardrail regresses badly (safety block,
  regression rate) even if cost improves.

---

## 6. Cross-harness comparisons

`H-B6`: where practical, the same model and the same tasks are run through Claude Code, Codex, Pi
and Aider, with every environment difference documented. This is a context check for rally's
design, not a leaderboard submission.

### 6.1 What must be documented for each harness

| Field | Why |
|---|---|
| Harness name, version, commit | Harnesses change weekly; a versionless number is meaningless |
| Model ID and variant | The same model must be used; provider-side routing can still differ |
| System prompt / rules files (as shipped) | The prompt is part of the harness; never transplant another harness's prompt |
| Tool list | A harness difference may be a tool difference |
| Permission/approval mode | Interactive approvals change both cost and success |
| Sandbox and network | A sandboxed run is not the same task as an unsandboxed one |
| Time, step and cost limits | Different caps make different tasks |
| Price source and date | Cost is only comparable with the same price list |
| What usage data the harness exposes | Some harnesses expose per-call records, some only totals (HarnessTax notes Cursor CLI does not expose per-call records) |

### 6.2 Fairness caveats

- **Compare harnesses, not models.** A result is "model X in harness Y"; there is no "harness Y score".
- **Do not port features between harnesses** (no giving Pi a subagent it does not ship, no giving
  rally Claude Code's prompt). The comparison is of the shipped configurations, plus rally's
  ablations as separate rows.
- **Environment differences are listed, not argued away.** If one harness cannot run in the same
  container, the difference is recorded and the comparison is marked non-equivalent.
- **Low power.** HarnessTax states its test detects a 10% success gap only about half the time on
  30–63 tasks. With even fewer tasks per harness here, report intervals and say "no detectable
  difference", never "equal".
- **Aider is not researched in this planning pass.** Its version, configuration and defaults must be
  filled in from its own documentation at run time and marked UNVERIFIED until then. It is included
  only if it can be pinned and documented like the others; otherwise it is dropped and the reason is
  recorded.

### 6.3 What the comparison can and cannot answer

- It can answer "is rally's cost per success in the same order of magnitude as other harnesses on the same model/tasks?".
- It cannot answer "which harness is better" with a small task set, and it cannot attribute a difference to a single mechanism. That is what the A–H ablations are for.

---

## 7. Success metrics and comparison methodology

### 7.1 What counts as success

A task is successful only when the independent verifier says so. Agent self-reports, "looks done"
messages, and partial patches are failures. For review tasks, success is seeded-defect recall above
a pre-registered threshold with zero false positives on the planted set, plus the reviewer's findings
being routed to the owner; review approval alone is not success, because rally does not require a
review to complete a task (`host.rs:1478-1504` gates completion on ownership only).

### 7.2 Pairing

Every configuration is compared to A on the **same task ids**. Per-task differences are computed first
(cost, success, latency, tokens), and only then aggregated. This cancels task difficulty, which is the
largest source of variance.

### 7.3 Intervals and tests

Follow the HarnessTax methodology, which is documented in the paper:

- **Paired sign-flip test** over tasks at the 5% level for "is there a difference".
- **95% paired bootstrap** for the size of the difference.
- **Holm correction** when many configurations are compared at once.
- **TOST-style equivalence** only when claiming "similar": a 90% interval of the difference inside
  ±10 percentage points for success rate. For CPS, the equivalence margin is pre-registered
  (a percentage of CPS, set before the run, not after seeing the result).
- **Power is reported.** With N tasks, state the smallest effect the design could detect, using the
  paper's observed power as the prior: at 30–63 tasks a 10% success gap is detected only about half
  the time. If N is smaller, say so.

`H-B7`: for CPS, bootstrap the task set and recompute both numerator and denominator in every draw.
Do not attach the success-rate interval to a ratio of point estimates. For zero-success tasks, use
the rule in §1.1.

### 7.4 Reporting table

Every comparison lands in this table, one row per configuration:

| Config | Tasks (N) | Repeats | Successes | Success rate [95% CI] | Total cost | CPS [95% CI] | Tokens/success | Cache eff. | Retries | Compactions | Wall clock p50/p90 | Human min | Review accept | Regressions |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| A | to be measured | | | | | | | | | | | | | |
| B | … | | | | | | | | | | | | | |

An empty cell is a missing measurement, not a zero.

### 7.5 Anti-patterns this methodology forbids

- Quoting another harness's benchmark number as rally's.
- Comparing two models and calling it a harness comparison (or two harnesses and calling it a model comparison).
- Reporting CPS without success rate and total spend.
- Reporting the mean of a skewed cost distribution without also reporting the median and the total.
- Dropping failed runs, timeouts or cap-outs.
- Re-running until a favorable sample appears.
- Claiming equivalence from p > 0.05.
- Mixing reported and catalog cost sources in one comparison.
- Mixing provider price lists across dates.

### 7.6 The paired A/B protocol (HO-40)

This is the decision rule for every HO experiment. It defines how a comparison is read; it is not
a measurement and reports no number. A finished comparison uses
[`templates/paired-report.md`](templates/paired-report.md).

**Design.** Two arms, A (control) and B (treatment), are the same rally build with one difference:
two commits, or one commit with one flag on/off. A pair is `(task id, repeat)`. Both arms use the
same task text hash, fixture image digest, model pin (provider, model, variant, reasoning effort),
permissions, limits, price list and verifier. Tasks are the resampling unit; turns or individual
requests are never resampled. A run that cannot state its identity tuple (§4.1) is not comparable.

**Pre-declaration, before the first run.** The report header records, and is hashed into the
manifest: the HO id and its metric from §7.7 with its direction; the margin; N tasks, repeats, model,
task-set version, both rally commits/flags; the token, dollar and wall-clock budget; the stopping
rule; and the analysis version. The success margin is fixed at **±10 percentage points** (the same
TOST bound as §7.3). The cost-ratio margin is **pre-registered by the owner** as a relative
percentage; if no cost margin is registered, no cost-equivalence claim may be made. Any change to a
pre-declared field after the first run makes the comparison exploratory and it must say so.

**Per-pair quantities, computed before aggregation.** For each pair: success (verifier verdict),
billed cost (ledger), CPS contribution, tokens, wall clock, and guardrail counts (§1.3). Then:

- success delta = success rate(B) − success rate(A), with a 95% paired bootstrap interval over tasks;
- cost ratio = total cost(B) / total cost(A), with a 95% paired bootstrap interval that recomputes
  both sums in every draw;
- CPS ratio, bootstrapping tasks and recomputing numerator and denominator together (§7.3, `H-B7`);
- a paired sign-flip test at 5% for "there is a difference"; Holm correction across the HO tasks in
  one batch.

**Decision rule, applied in order.**

1. **Guardrail stop.** A guardrail regression beyond its pre-registered bound ends the comparison:
   the verdict is *reject*, whatever the cost.
2. **B improves.** The 95% interval for the success delta lies above 0 (higher is better), or the
   95% interval for the cost ratio lies below 1, and the other metric does not cross its margin in
   the wrong direction.
3. **B is similar (equivalence).** TOST passes: the 90% interval for the success delta lies inside
   ±10 pp **and** the 90% interval for the cost ratio lies inside the pre-registered cost margin.
   "Similar" may be written only here.
4. **No detectable difference.** Neither 2 nor 3: report both intervals and the power note. Never
   write "equal".
5. **Inconclusive (underpowered).** N is below what the power note says is needed: report the
   direction, do not rank by CPS, and do not ship on it alone.

**Stopping rule.** Stop when the pre-declared N/repeats or budget is exhausted, or early on a
guardrail regression. Never stop because the result looks good, never add runs after seeing the
result unless a new pre-declaration covers them, and never re-run until a favorable sample appears
(§7.5). Every started run is kept: failures, timeouts and cap-outs stay in the numerator with their
cost, and a cap-out is not a success.

**Power note.** HarnessTax reports that its own design detects a true 10% success gap only about
half the time on 30–63 tasks (arXiv:2612.05657, quoted in §8.3; this is their analysis, not a rally
measurement). A rally comparison with fewer tasks is less powered than that. Every report states N,
repeats and the smallest effect the design could detect, and labels directional results as such.
Absence of a detectable difference is not evidence of no difference; equivalence needs rule 3.

**Raw runs and manifest.** Every run directory is kept unmodified, one manifest per run, and the
aggregate is computed only from them. A run's identity is the `rally-eval` `RunIdentity`: adapter
name/version; rally binary sha256, checkout commit, dirty flag and version line; dataset name,
version and manifest sha256; model provider/id/variant, parameters and limits; tool permissions;
config-file hashes; budget; execution record. The report also keeps the final patch, verifier
output and `rally usage --json` before/after. Nothing is deleted or overwritten; a missing field is
named in `usage.missing`, never zero.

**Foreign numbers.** No number from HarnessTax, SWE-bench, Terminal-Bench or any other project is
ever written in rally's result column, compared as if the harness were the same, or repeated
without its project attribution and pinned conditions (§6.2, §8).

### 7.7 Metric and decision per HO task

The metric column is derived from each task's **Benchmark method** in
[optimization-workstreams.md](optimization-workstreams.md); nothing is added. Decision classes:
**P** = paired comparison under §7.6; **E** = equivalence (TOST) under §7.6; **G** = gate
(correctness/release criterion decides it; no performance claim); **O** = left open.

| HO | Task | Metric it moves | Decision | Note |
|---|---|---|---|---|
| HO-01 | Provider-aware token estimation | Estimation error per model; overflow-compaction frequency; success | P | Error distribution is descriptive; the A/B is the paired part |
| HO-02 | Complete, single-source estimate | Estimate equality (unit); `length` finishes; continuations; success | P | Unit equality is a gate before the paired run |
| HO-03 | One estimate per step, incremental history | Step latency on recorded-session replay | P | Latency only; no success claim |
| HO-04 | Instruction-source budgets | Prompt tokens; success with oversized AGENTS.md/skills | P | |
| HO-05 | grep/glob byte caps | Bytes returned; success | P | Byte measurement is descriptive; success is paired |
| HO-06 | `read` output bounds | Output bytes; success on large generated files | P | |
| HO-07 | Bound semantics / nested CodeMode | Fixture bytes; success with large outputs | P | |
| HO-08 | Deferred MCP/plugin disclosure | Prompt tokens per request; success on a fixed MCP set | P | |
| HO-09 | Tool-set minimization | Cost; success per role, full vs preset tools | P | |
| HO-10 | Cache accounting metric | Data correctness against fixture totals | G | No benchmark |
| HO-11 | Subagent cache-key policy | Cache-read share; total cost | P | |
| HO-12 | Utility models / warming guard | Cache-read share; cost | P | |
| HO-13 | Deterministic tool-result pruning | Summary rubric score; post-compaction success; cost | P | Rubric verifier, blind to arm |
| HO-14 | Structured checkpoint schema | Continuation rubric score; cost | P | Rubric: repeated work, lost constraint, false completion |
| HO-15 | Shadow-range compaction event | Correctness only | G | No performance claim |
| HO-16 | Post-compaction reload contract | Continued without repeated work; cost | P | |
| HO-17 | Durable handoff artifacts | Completion; repeated-work rate across compactions | P | |
| HO-18 | Precompute guard / summary window | Discarded held summaries and their cost; latency; cost | P | |
| HO-19 | Symbol map with graph ranking | Reads; prompt tokens; success, map on/off | P | |
| HO-20 | Map-driven file request loop | Reads; prompt tokens; success, map-only vs map+loop | P | Same setup as HO-19 |
| HO-21 | rally-owned memory store | Repeated mistakes; user restatements; success | P | |
| HO-22 | Read-only Obsidian retrieval | Grounding (rubric); correctness | P | Rubric verifier; D1 must be decided |
| HO-23 | Opt-in one-way import | Success/grounding, retrieval-only vs imported | P | D1 must be decided |
| HO-24 | Human-approved export | Scripted end-to-end pass; usability check | G | Usability is a human pass/fail; no interval is defined |
| HO-25 | Bidirectional bridge | None defined | O | Benchmark method says "None until the decision to build exists"; D1 decides, and the task may be dropped |
| HO-26 | Skill lifecycle budgets | Tokens; success across a compaction | P | |
| HO-27 | Agent-authored skills | Repetition; success | P | D7 trust gate applies |
| HO-28 | Team-hardening integration | Correctness and release | G | No benchmark |
| HO-29 | Team effort budget | Counter correctness; team cost/success equivalence for normal budgets | E | "No change for normal budgets" is an equivalence claim |
| HO-30 | Review before completion | Defect rate per completed task; total cost | P | Scripted team runs |
| HO-31 | Triage hardening | Classification accuracy vs hand labels; cost; success | P | Accuracy is a point estimate on a fixed fixture set |
| HO-32 | Reviewer independence | Seeded-defect detection, same-model vs cross-model | P | Measures the mechanism, not a real model's ability |
| HO-33 | Ladder enforcement | Cost; success per role, parent-default vs cheapest rung | P | |
| HO-34 | Utility-model precedence | Auxiliary cost; cache-read share; summary quality | P | Summary quality is a rubric |
| HO-35 | Router cost guard | Switch target; cost per turn on replayed failures | P | |
| HO-36 | Quota-aware model choice | Completed turns; cost under scripted exhaustion | P | |
| HO-37 | Request accounting | Schema correctness | G | Measurement substrate |
| HO-38 | Auxiliary attribution | Accounting equality | G | |
| HO-39 | Evaluation harness | Smoke-run validation of the pinned result JSON | G | Builds the method |
| HO-40 | Paired A/B protocol | The protocol itself; acceptance is the review that each task has a metric and stopping rule | G | This section |

Counts: **30 P, 1 E, 8 G, 1 O** (40 tasks). A task whose Benchmark method changes gets a new row
and a new pre-declaration; an O task is revisited only when its blocking decision is made.

---

## 8. HarnessTax: findings, limitations and relevance

Source: arXiv:2612.05657v1 (HarnessTax: How Much Does the Harness Matter for Coding Agents?), Pan
et al., UC Berkeley/Arena, submitted 3 Dec 2026. Everything in this section is theirs; none of it is
rally's result. Full record in [`notes/research-b.md`](notes/research-b.md).

### 8.1 Setup (as reported)

Eight models (Claude Fable 5, Opus 5.5, Opus 4.8, Sonnet 4.6, Haiku 4.5, GPT-5.6 Sol, GPT-5.6 Luna,
Kimi K3) in three harnesses (Claude Code, Codex CLI, Pi), on SWE-bench Lite, Terminal-Bench 2.0,
Terminal-Bench 4.0 and Terminal-Bench Science 0.1; 7,092 runs; paired statistics with TOST for
equivalence; plus one-at-a-time ablations of subagents, tool set, tool-output handling, tool
descriptions and compaction.

### 8.2 Findings (as reported)

1. **Cost moves, success mostly does not.** Cost gaps were detectable in 51/72 comparisons
   (37 after Holm), success gaps in 2/72 (0 after Holm). Median harness tax 1.33×, maximum 5.1×
   among comparisons with similar success.
2. **A minimal harness is competitive.** Pi, with four tools, was on the cost–success Pareto frontier
   on all four benchmarks.
3. **Provider harnesses are not required.** Models were competitive outside their provider's harness,
   often cheaper (provider harness cost more than Pi in 17/21 comparisons).
4. **The prefix and accumulated context dominate.** System prompt, tool definitions (including unused
   tools) and re-sent history drive the extra cost; on long tasks, accumulated context and output
   dominate.
5. **Subagents multiply cost.** Enabling subagents in Codex raised cost 3.0× on TB2 with no success
   improvement.
6. **Smaller tool sets are cheaper.** Lower cost in 10/12 comparisons when calling a smaller tool set
   directly.
7. **Shorter tool descriptions showed no detectable cost change** on TB2 with two GPT-5.6 models.
8. **Compaction is a trade-off.** Compacting earlier made TB4 runs longer; moderate compaction raised
   cost; aggressive compaction lowered success (each detectable).
9. **Harness ≠ capability.** Success-rate SD across harnesses was 1.8 points vs 15.9 across models.

### 8.3 Limitations (as stated by the paper)

Public benchmarks (possible contamination); no measurement of user experience, safety or real
sessions; only three full harnesses (plus Cursor CLI on a subset); limited power (10% success gap
detected about half the time at 30–63 tasks); safety refusals cap success on TB4/TB-Science; cost
excludes sandbox compute and uses one price list.

### 8.4 Which findings are relevant to rally's design

| Finding | rally design area | How this plan uses it |
|---|---|---|
| Cost moves more than success | B (prompt/cache), C (tools/output) | CPS is the primary metric; a success-only claim is insufficient |
| Prefix + accumulated context dominate | B, C | Measure prefix vs accumulated cost separately, and cache read/write |
| Subagents multiply cost without automatic gain | G (adaptive solo/team) | Team results must beat solo on CPS, not only on success |
| Smaller tool sets are cheaper | C | The ablation measures the advertised surface, not just tool quality |
| Shorter descriptions had no detectable effect | B, C | Do not spend effort on description rewrites without measuring |
| Compaction trade-offs | 8 (long-running), 10 (context recovery) | Compaction policy is a scenario variable, not a fixed default |
| Pi's four-tool Pareto result | overall architecture | Keep the model-facing surface small as a design constraint, even with a rich TUI |
| Models work outside their provider harness | multi-provider premise | Always compare the same model across harnesses |
| Harness SD 1.8 vs model SD 15.9 | planning priority | Model choice dominates capability; harness work should target cost and reliability |

The limitations matter for reading the table: a rally result on public benchmark tasks could be
contaminated, a small task set cannot prove equivalence, and cost excluding sandbox compute is not
total cost of ownership.

---

## 9. Deliverables and sequence

1. **Ledger + reconciliation** (H-B2, H-B3): derive the ledger from existing events; reconcile against the session footer and `rally usage`; record the auxiliary gap.
2. **Task set v1**: categories 1–4 and 9–10 first (cheap, testable), then 5, 6, 7, 8, 11.
3. **Baseline A**: two identical runs on task set v1; publish noise and gap.
4. **Ablations B–F** one at a time; G after team cost exists; H last.
5. **Cross-harness check** after the rally ablations, with the environment table.
6. **Report**: the table in §7.4 plus per-task appendix and the raw manifests.

Nothing in this sequence creates a number until step 3 finishes. Until then, every value is
`to be measured`.

---

## 10. Open questions

Tracked in [open-decisions.md](open-decisions.md). The ones this document raises:

- Which task set is authoritative: rally's own fixtures, public benchmarks, or both?
- What is the minimum number of verified successes before CPS is reportable?
- What is the equivalence margin for CPS?
- Is Aider in scope, and can it be pinned?
- Do we monetize human minutes, or report them separately?
- How is shared parent/child cache attributed (`runner.rs:927`, `947-948`)?
- Is Bedrock cost usable before the input-token semantics are verified (`bedrock_converse.rs:625`)?
- Does the team reviewer run on a different model by default, or only when configured?
- How many repeats per category does the budget allow?

## 11. Risks

Tracked in [risk-register.md](risk-register.md). The ones this document raises:

- **Understated baseline** because auxiliary usage is missing from the per-provider report (`provider_usage.rs:611-649`).
- **Overstated cost** if Bedrock input already includes cache tokens and is counted again.
- **False confidence** from small N and non-significant tests.
- **Contamination** on public benchmarks.
- **Model drift** (a provider updates a model mid-experiment); pin and re-record the version.
- **Unbounded team spend** while no team cost bound exists (`plan/team-collaboration/roadmap.md:54-56`).
- **Review metric misleading** because review approval is not required for task completion (`host.rs:1478-1504`).
- **Fixture maintenance** as the task set ages.
