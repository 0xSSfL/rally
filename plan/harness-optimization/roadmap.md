# Roadmap

- **Status:** planning document. This sequences the work in [optimization-workstreams.md](optimization-workstreams.md); it reports no measurement. As of 2026-12-11, HO-37, HO-38 and HO-39 are implemented locally and uncommitted, and HO-40 is implemented as documentation (see §4 Phase 0 implementation status). The live implementation state of every HO task after the implementation program is in [program-status.md](program-status.md).
- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Inputs:** [optimization-workstreams.md](optimization-workstreams.md) (HO-01–HO-40), [benchmark-and-evaluation.md](benchmark-and-evaluation.md), [target-architecture.md](target-architecture.md), [current-state-audit.md](current-state-audit.md), [risk-register.md](risk-register.md), [open-decisions.md](open-decisions.md), [README.md](README.md).

This roadmap starts from the assignment's initial phase hypothesis and **revises it** using the evidence in the documents above. Every reordering is explained in §1. Every phase lists its goals, its HO IDs, its dependencies, its gates and what evidence it must leave behind.

**Effort and impact are hypotheses, not measurements.** They are marked `H` and use S/M/L only. No token-saving percentage, cost ratio or benchmark score appears anywhere in this document; the only numbers are IDs, task counts and the constraints of the measurement design.

---

## 0. How to read this roadmap

- **HO IDs** are defined in [optimization-workstreams.md](optimization-workstreams.md); the roadmap never repeats their 18 fields, only their sequencing.
- **RSK IDs** are from [risk-register.md](risk-register.md) (RSK-01–RSK-28).
- **D IDs** are from [open-decisions.md](open-decisions.md) (D1–D10).
- **Ablations A–H**, the task categories and the primary metric (cost per verified success, CPS) are from [benchmark-and-evaluation.md](benchmark-and-evaluation.md).
- A phase is a **gate**, not a time box. It exits only when its completion criteria and measurement gate pass, or when the owner explicitly accepts a documented exception.

---

## 1. From the initial phase hypothesis to the evidence-based order

The initial hypothesis was:

> Phase 0 audit/measurement; 1 low-risk token optimization; 2 intelligent context management; 3 repository intelligence; 4 persistent memory; 5 learning/reusable skills; 6 adaptive orchestration; 7 evaluation/hardening.

The revised order is:

> **Phase 0 measurement foundation → 1 containment and estimation → 2 context lifecycle and tool surface → 3 skill learning → 4 persistent memory and notes → 5 repository intelligence → 6 adaptive orchestration and model roles → 7 hardening and combined evaluation.**

Every change and its evidence:

| # | Initial | Revised | Change | Why (evidence) |
|---|---|---|---|---|
| 1 | 0 audit/measurement | **0 measurement foundation** | Kept first, narrowed | The audit is already done: the four notes and [current-state-audit.md](current-state-audit.md) exist. What remains is measurement. [risk-register.md](risk-register.md) §9 names RSK-16 (auxiliary spend invisible) and RSK-25 (unverifiable claims) as blocking the first implementation phase, and [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §9 starts with the ledger, reconciliation and baseline. |
| 2 | 1 low-risk token optimization | **1 containment and estimation** | Kept second, reordered internally | HO-05 is the only P0 item (unbounded grep/glob output, `tool_output.rs:36-38`, `grep.rs:176-178`, `glob.rs:122-124`). Containment (HO-05–HO-07, HO-04) runs before estimation (HO-01–HO-03, HO-10) because the bounds remove variance every later estimate is measured against, and HO-02/HO-03 build on HO-01. |
| 3 | 2 intelligent context management | **2 context lifecycle and tool surface** | Kept third, expanded | The compaction lifecycle (HO-13–HO-18) is the core, and HO-08/HO-09 (deferred tool disclosure, tool-set minimization) join it because both are Experiments that need the measurement from Phase 0 and the estimate from Phase 1. HO-12 moves to Phase 6 because it depends on HO-34. |
| 4 | 3 repository intelligence | **5 repository intelligence** | **Moved later** | HO-19 is an Experiment whose map costs tokens on every request; [open-decisions.md](open-decisions.md) D6 recommends fixing targeted search first (Phase 1) and measuring the map before committing. Nothing depends on it, so moving it costs no other work. |
| 5 | 4 persistent memory | **4 persistent memory and notes** | Same slot | Memory still precedes the speculative repository work, but skills now precede it (see row 6). Memory carries the security surface (RSK-01, RSK-03) and the D1/D10 decisions, so it benefits from the trust patterns built in Phase 3. |
| 6 | 5 learning/reusable skills | **3 skill learning** | **Moved earlier** | HO-26 depends on HO-04 (Phase 1) and HO-16 (Phase 2), both done by the end of Phase 2. It is smaller (M) than memory (L), touches only rally-owned files, and its trust/scan patterns are reused by Phase 4. |
| 7 | 6 adaptive orchestration | **6 adaptive orchestration and model roles** | Kept sixth | It consumes the measurement, context and skill work. HO-28 (landing the team-hardening branches) is an exception: it is release verification of existing fixes, not an optimization, so it may run at any time (D9 is urgency "Now"). HO-34/35/36 (utility models, router guard, quota experiment) join it because HO-12 and HO-33 depend on HO-34. |
| 8 | 7 evaluation/hardening | **7 hardening and combined evaluation** | **Split** | The evaluation half moves into Phase 0 (the measurement foundation). Phase 7 keeps the hardening half: closing the Experiment rows, running the combined ablation H against the sum of A–G, the regression pass and the release. |

The one structural consequence: **Phase 0 is the only measurement foundation.** Phases 1–6 may run different subsets of the benchmark, but none may redefine the metric or the protocol.

---

## 2. The prerequisite rule

**No optimization lands before the measurement items it depends on are done: HO-37, HO-38, HO-39, HO-40 and the baseline (Ablation A on task set v1).**

- "Lands" means merged to `main`, not opened as a draft.
- The rule is a hard gate on Phases 1–6. A task may be *developed* behind a flag while Phase 0 is in flight only if it cannot invalidate the baseline; it cannot be merged or enabled.
- **One documented exception:** HO-28 lands already-written team fixes (the `integration/team-hardening` branch) and is release verification, not an optimization. It may start at any time at the owner's discretion. It still must pass the full suite and the TUI probe before merge.
- Why so strict: a baseline taken before HO-37/HO-38 is understated ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §2.3; RSK-16), and without HO-39/HO-40 every later "improvement" is an unfalsifiable claim (RSK-25).

---

## 3. Phase dependency graph

Solid arrows are hard dependencies (a phase cannot exit before its predecessor exits). The dotted arrow is the HO-28 exception.

```mermaid
flowchart TB
  P0["Phase 0 · Measurement foundation<br/>HO-37 · HO-38 · HO-39 · HO-40 + baseline A"]
  P1["Phase 1 · Containment and estimation<br/>HO-05 · HO-06 · HO-07 · HO-04 · HO-01 · HO-02 · HO-03 · HO-10"]
  P2["Phase 2 · Context lifecycle and tool surface<br/>HO-13–HO-18 · HO-11 · HO-08 · HO-09"]
  P3["Phase 3 · Skill learning<br/>HO-26 · HO-27"]
  P4["Phase 4 · Persistent memory and notes<br/>HO-21–HO-25 · HO-41–HO-46"]
  P5["Phase 5 · Repository intelligence<br/>HO-19 · HO-20"]
  P6["Phase 6 · Adaptive orchestration and model roles<br/>HO-28–HO-36 · HO-12"]
  P7["Phase 7 · Hardening and combined evaluation<br/>Ablation H · Experiment closure · release"]

  P0 --> P1
  P1 --> P2
  P2 --> P3
  P2 --> P4
  P1 --> P5
  P2 --> P6
  P3 --> P6
  P4 --> P6
  P5 -.->|"soft: no shared files"| P6
  P6 --> P7
  P3 --> P7
  P4 --> P7
  P5 --> P7
  P1 --> P7
  P2 --> P7
  H28["HO-28 team hardening<br/>(release, not an optimization)"] -.->|"may start any time"| P6
```

The critical path is `HO-37 → HO-39 → HO-40 → baseline A → HO-05`, because HO-05 is P0 but cannot land before the baseline exists.

---

## 4. Phases

### Phase 0 · Measurement foundation

**Goal:** make cost and success measurable, reconcile the two accounting surfaces, and establish the baseline every later phase is compared against.

| Field | Detail |
|---|---|
| HO IDs | HO-37, HO-38, HO-39, HO-40 |
| Effort (hypothesis `H`) | L — HO-39 is XL and dominates; HO-37/HO-38 are M and S/M |
| Impact (hypothesis `H`) | Highest leverage: it gates every other phase and decides whether any later claim is trustworthy |
| Depends on | nothing (the audit and design documents are complete) |
| Entry criteria | The plan documents are accepted; the owner approves D8 at least for the internal smoke set; the worktree builds and the existing suite is green |
| Completion criteria | HO-37 emits one request-accounting record per request and `rally usage --json` exposes it; HO-38 reconciles session footer vs summed provider rows including auxiliary sources with a passing test; HO-39 produces a pinned result JSON (model, rally commit, dataset/version, adapter, prefix vs accumulated cost) on the smoke set; HO-40 is written with a metric and stopping rule per HO task; baseline A has been run twice on task set v1 with the noise estimate and the measured auxiliary gap published |
| Measurement gate | [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §2.1 baseline protocol, §2.3 three-way reconciliation (ledger, footer, `rally usage`), §7.3 paired statistics. This phase *is* the gate; it exits only when A is reportable in the §7.4 table |
| Risks | RSK-05 (secrets in fixtures), RSK-16 (auxiliary spend), RSK-18 (Bedrock token semantics), RSK-25 (overfitting), RSK-26 (release provenance) |
| Owner decisions | **D8** (benchmark adoption, models, repeats, budget) |
| Expected evidence at exit | The §7.4 table filled for configuration A with intervals (or explicit "to be measured" cells), the auxiliary gap for the baseline run, and a reproducible manifest per run |

Sub-gates inside the phase: **0a accounting** (HO-37, HO-38) and **0b evaluation** (HO-39, HO-40, baseline A). No optimization starts before 0b exits, but 0a alone already fixes the understated cost report.

**Implementation status (2026-12-10)**

| Item | State |
|---|---|
| HO-37 | **Implemented locally** (uncommitted), reviewed. Unit and integration tested (`rally-core` including `tests/request_accounting.rs`, `rally-storage`, `rally-config`, `rally`). No live-provider test. |
| HO-38 | **Implemented locally** (uncommitted), reviewed. The reconciliation test projects the real event path; `rally-core`, `rally-backend`, `rally-tui` and `rally` suites are green. Historical auxiliary rows are recovered only as an explicit all-time remainder. |
| HO-39 | **Implemented locally** (uncommitted) as `crates/rally-eval`, reviewed. Dry-run and mocked-provider runs verified; live mode requires `--live` and a budget file. No live-model benchmark was run. |
| HO-40 | **Implemented (documentation)** — the paired A/B protocol is in [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §7.6–7.7, with the report template at [templates/paired-report.md](templates/paired-report.md). |
| Baseline A | **Run 2026-12-13**: `deepseek-v4.1-flash-free`, `debug-01` ×3 (60,316 / 60,791 / 60,020) and `long-context-01` ×3 (44,488 / 44,486 / 60,077), all PASS with exact reconciliation; 330,178 tokens of the 600,000 cap, $0.00. Baseline B is pending HO-05. |

Phase 0 has **not** exited: 0a is complete, the 0b harness and protocol exist, but baseline A remains. The detailed record is [phase-0-report.md](phase-0-report.md).

---

### Phase 1 · Containment and estimation

**Goal:** bound what the harness sends and make the token estimate describe the request that is actually sent, before changing how context is managed.

| Field | Detail |
|---|---|
| HO IDs | HO-05, HO-06, HO-07, HO-04, HO-01, HO-02, HO-03, HO-10 |
| Effort (hypothesis `H`) | L — eight tasks, two of them M and one L (HO-01) |
| Impact (hypothesis `H`) | High on cost certainty and on the stability of every later measurement |
| Depends on | Phase 0 |
| Entry criteria | Phase 0 exit: baseline A published, ledger and usage reconciled, HO-40 protocol in place |
| Completion criteria | All eight acceptance criteria met; no guardrail regression beyond the pre-registered margin; each task has a before/after record in the ledger; the documentation discrepancies it fixes (read cap, `limit: 0`, tool.rs comment where touched) are corrected |
| Measurement gate | Ablation C (tool discovery/output) plus the prefix portion of Ablation B; primary CPS, with cache-read share and tool-output bytes as secondary reads ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5) |
| Risks | RSK-12 (estimation error), RSK-22 (model-family regressions), RSK-24 (doc drift), RSK-28 (cache instability), RSK-05 (secrets in persisted output) |
| Owner decisions | **D6** (the "fix targeted search first" half; the map half is Phase 5) |
| Expected evidence at exit | Tool-output byte distribution before/after per tool; estimate-error distribution against measured prompts; cache-read share unchanged or improved; one ablation-C row in CPS form |

Internal order: HO-05 → HO-06 → HO-07 (the bound contract), then HO-04 (budgets), then HO-01 → HO-02 → HO-03 (estimate), with HO-10 anytime after Phase 0 because it only reads data that already exists.

---

### Phase 2 · Context lifecycle and tool surface

**Goal:** make compaction an explainable, non-lossy event with an explicit reload contract, and settle the two tool-surface experiments.

| Field | Detail |
|---|---|
| HO IDs | HO-13, HO-14, HO-15, HO-16, HO-17, HO-18, HO-11, HO-08, HO-09 |
| Effort (hypothesis `H`) | L — nine tasks including two L (HO-16, HO-08) |
| Impact (hypothesis `H`) | Highest on quality and continuity; medium on cost (pruning, precompute guard) |
| Depends on | Phase 1 (HO-01–HO-04, HO-10; HO-09 needs HO-37 from Phase 0) |
| Entry criteria | Phase 1 exit; D5 decided |
| Completion criteria | Checkpoint schema with a degraded flag, shadowed range recorded, deterministic pruner, reload contract evented, precompute guard, subagent cache-key policy decided, and the tool-search/tool-set experiments either shipped with a measured win or documented as dropped |
| Measurement gate | Ablation B (prompt/cache), plus scenario categories 8 (long-running) and 10 (context recovery) and Ablation C for HO-08/HO-09 ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §4.2, §5) |
| Risks | RSK-09 (compaction loses work), RSK-17 (background spend), RSK-28 (cache instability), RSK-01 (tool content as injection vector), RSK-05 |
| Owner decisions | **D5** (context strategy: compaction vs handoff and the checkpoint guarantees) |
| Expected evidence at exit | A replay test that reconstructs the post-compaction request from persisted events; degraded-checkpoint rate; discarded precompute cost; a paired long-session CPS row; a decision on HO-08/HO-09 with its interval |

Internal order: HO-14 → HO-15/HO-16 → HO-17, HO-13 → HO-18, HO-11 after HO-10 (done in Phase 1), HO-08 → HO-09.

---

### Phase 3 · Skill learning

**Goal:** give skills a bounded lifecycle and a gated authoring path without turning them into an injection vector.

| Field | Detail |
|---|---|
| HO IDs | HO-26, HO-27 |
| Effort (hypothesis `H`) | M |
| Impact (hypothesis `H`) | Medium now, high over time if effectiveness tracking arrives |
| Depends on | Phase 1 (HO-04 budgets) and Phase 2 (HO-16 reload) |
| Entry criteria | Phase 2 exit; D7 decided |
| Completion criteria | Re-invocation dedupe, post-compaction re-attach budgets, per-skill caps, project-skill trust, and a staged authoring flow where nothing activates without approval |
| Measurement gate | Ablation F (validated skill retrieval): loads followed by success, listing token cost, no untrusted project skill loaded ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5) |
| Risks | RSK-01 (injection), RSK-02 (skill poisoning) |
| Owner decisions | **D7** (skill lifecycle trust) |
| Expected evidence at exit | Skill-load events with outcomes; the listing's token cost; a scanner verdict on every skill; zero unapproved activations in the run |

---

### Phase 4 · Persistent memory and notes

**Goal:** durable, rally-owned memory with a bounded always-on block and an explicit, jailed path to external notes.

| Field | Detail |
|---|---|
| HO IDs | HO-21, HO-22, HO-23, HO-24, HO-25, HO-41, HO-42, HO-43, HO-44, HO-45, HO-46 |
| Effort (hypothesis `H`) | L — HO-21 is L, the rest S/M, HO-25 is XL and deferred; the amendment's 4A–4F add M/L work |
| Impact (hypothesis `H`) | Medium-high on continuity, with the largest security surface in the plan |
| Depends on | Phase 2 (HO-16 reload for memory root files) |
| Entry criteria | Phase 2 exit; **D1** and **D10** decided; **D14** (vault path policy) decided for 4A/4B; a red-team injection fixture exists |
| Completion criteria | Memory store with hard budgets and scanning; project-scoped read-only notes retrieval with a path jail; import and export both explicit and jailed; NO bridge unless the owner re-opens the policy; the Obsidian interface only if D12 authorizes it; write-back only if D13 authorizes it |
| Measurement gate | Ablation E (persistent memory): memory freshness, retrieval accuracy, CPS on repeated tasks; RSK-01/RSK-03 checks are guardrails ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §1.2–1.3, §5) |
| Risks | RSK-01 (injection), RSK-03 (vault/cross-project leakage), RSK-04 (data ownership), RSK-05 (secrets) |
| Owner decisions | **D1** (Obsidian integration model), **D10** (memory trust boundaries) |
| Expected evidence at exit | Injected-memory token cost; stale rate; a passing red-team test that a poisoned memory cannot become a system instruction; no path read outside the configured scope |

Hard constraints carried from [target-architecture.md](target-architecture.md) §1 and [README.md](README.md) §9: `rally.db` stays authoritative for live sessions, teams and runtime; memory is derived and rebuildable; no automatic access to personal or creative vaults; Obsidian is never a team task board.

**Sub-phases (amendment 2026-12-11).** Phase 4 splits as below. The order of the earlier phases and of Phases 5–7 is unchanged.

| Sub-phase | Scope | HO IDs | Depends on | Gate |
|---|---|---|---|---|
| 4A | Knowledge schema and project mapping (Work-vault structure, validation, templates, provenance) | HO-41 | D1, D14 | Validator passes on a fixture vault; nothing in the vault is moved or replaced; no vault content in the repo |
| 4B | Read-only memory retrieval bridge (project-scoped, progressive, budgeted, headless, shared by authorized agents) | HO-21, HO-22, optionally HO-23 | 4A | No GUI required; path jail and token budget proven; a subagent without scope sees nothing |
| 4C | Knowledge consolidation/dashboard and retrieval evaluation | HO-42, HO-43 | 4B | Cross-project leakage and unauthorized access are zero; paired CPS interval does not worsen |
| 4D | Obsidian client integration feasibility study | HO-44 | 4B, D11 | Written choice among options 1/2/3 with licence and maintenance evidence; no fork by default |
| 4E | Optional rally-powered Obsidian interface (separate approval) | HO-45 | 4D, D12 | Pure client over rally's HTTP API/SSE; cannot self-approve; no second runtime or session DB |
| 4F | Reviewed memory write-back (separate architectural decision) | HO-46 (extends HO-24) | 4C, D13 | Per-file human approval; jailed atomic writes; no bridge; policy unchanged |

4E and 4F are gates, not commitments: they run only after their owner decision, and the bridge (HO-25) stays deferred unless the data-ownership policy is re-opened.

---

### Phase 5 · Repository intelligence

**Goal:** give the model a cheap structural view of the repository, only if it pays for its own tokens.

| Field | Detail |
|---|---|
| HO IDs | HO-19, HO-20 |
| Effort (hypothesis `H`) | L (HO-19), S/M (HO-20) |
| Impact (hypothesis `H`) | Uncertain by design: it is an Experiment |
| Depends on | Phase 0 (evaluation) and Phase 1 (search fixes); no other phase shares its files, so it may run in parallel with Phases 3–4 |
| Entry criteria | The improved grep/glob/read bounds have shipped; D6 decided for the map |
| Completion criteria | A symbol map that fits its budget, updates incrementally, and a paired decision to ship or drop it; HO-20 only if HO-19 ships |
| Measurement gate | Ablation D (repository maps): retrieval accuracy, exploration turns, CPS ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5) |
| Risks | RSK-19 (parser dependencies), RSK-20 (crate and layer creep) |
| Owner decisions | **D6** (repository map scope) |
| Expected evidence at exit | Map tokens per request vs read tokens saved; a CPS row; a documented ship/drop verdict |

---

### Phase 6 · Adaptive orchestration and model roles

**Goal:** spend team tokens only when the expected benefit justifies them, and make model selection across roles predictable and bounded.

| Field | Detail |
|---|---|
| HO IDs | HO-28, HO-29, HO-30, HO-31, HO-32, HO-33, HO-34, HO-35, HO-36, HO-12 |
| Effort (hypothesis `H`) | L — ten tasks including HO-28 integration and HO-12/HO-29 |
| Impact (hypothesis `H`) | High on spend control and team correctness |
| Depends on | Phase 0 (measurement), Phase 2 (HO-10 for HO-12), Phase 3/4 (skill and memory patterns for the board), HO-28 before HO-29/HO-30/HO-32, HO-34 before HO-12/HO-33, HO-35 before HO-36 |
| Entry criteria | Phase 2 exit for HO-12; **D2, D3, D4, D9** decided; the team-hardening branch validated |
| Completion criteria | Team budget enforced and displayed; review required before completion; triage verdict recorded; reviewer independence recorded; ladder default recorded; utility-model precedence and router cost guard implemented; HO-36 decided either way |
| Measurement gate | Ablation G (adaptive solo/team): team vs solo efficiency and CPS; a live-provider team smoke test is a completion requirement ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5; RSK-14) |
| Risks | RSK-07 (team races), RSK-08 (provider outages/retries), RSK-13 (false review confidence), RSK-14 (no live team test), RSK-15 (team spend) |
| Owner decisions | **D2** (router default and docs), **D3** (ladder measured outcomes), **D4** (triage policy), **D9** (concurrency limits) |
| Expected evidence at exit | Team CPS vs solo CPS with intervals; budget counters reconciled to usage rows; reviewer model identity on every review; one live-provider team run recorded; router switch targets and prices logged |

HO-28 is the parallel track: it may land before Phase 6's gate, and should, because HO-29/HO-30/HO-32 all touch `host.rs` and are cheaper to build on the hardened code.

---

### Phase 7 · Hardening and combined evaluation

**Goal:** prove the whole stack beats A without hiding an interaction, close every Experiment row, and release a provenance-stamped result.

| Field | Detail |
|---|---|
| HO IDs | none new. It closes the Experiment rows from earlier phases (HO-08, HO-09, HO-11, HO-19, HO-20, HO-22, HO-32, HO-33, HO-36) and runs the combined ablation H |
| Effort (hypothesis `H`) | M |
| Impact (hypothesis `H`) | High on trust in the conclusions, none on runtime behaviour |
| Depends on | Phases 1–6 |
| Entry criteria | All prior phases exited or explicitly abandoned; every Experiment has its decision data |
| Completion criteria | Ablation H is compared with the sum of the per-ablation deltas and the interaction is reported; every Experiment is marked ship/drop with evidence; the regression matrix across model families is green; docs are updated; a tag and a commit-stamped binary record the result |
| Measurement gate | Ablation H against A, with the §7.3 paired statistics; the cross-harness check if the owner approves it ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5–§7) |
| Risks | RSK-22 (family regressions), RSK-24 (doc drift), RSK-25 (overfitting), RSK-26 (release provenance), RSK-28 (cache instability) |
| Owner decisions | Any still open (D1–D10); D8 for the final run's budget |
| Expected evidence at exit | The final §7.4 table for A and H (and B–G where run), a per-task appendix, raw manifests, and a release note that states exactly which model, rally commit, dataset and adapter produced every number |

Phase 7 is also where "no" is a valid outcome: if H does not beat A within the interval, the plan reports that and keeps only the individually proven items.

---

## 5. HO master table

All 40 tasks, grouped by the phase that sequences them. For each task's priority, dependencies and classification, see its entry in [optimization-workstreams.md](optimization-workstreams.md).

| Phase | HO IDs |
|---|---|
| 0 · Measurement foundation | HO-37, HO-38, HO-39, HO-40 |
| 1 · Containment and estimation | HO-01, HO-02, HO-03, HO-04, HO-05, HO-06, HO-07, HO-10 |
| 2 · Context lifecycle and tool surface | HO-08, HO-09, HO-11, HO-13, HO-14, HO-15, HO-16, HO-17, HO-18 |
| 3 · Skill learning | HO-26, HO-27 |
| 4 · Persistent memory and notes | HO-21, HO-22, HO-23, HO-24, HO-25, HO-41, HO-42, HO-43, HO-44, HO-45, HO-46 |
| 5 · Repository intelligence | HO-19, HO-20 |
| 6 · Adaptive orchestration and model roles | HO-12, HO-28, HO-29, HO-30, HO-31, HO-32, HO-33, HO-34, HO-35, HO-36 |
| 7 · Hardening and combined evaluation | none new (closes the Experiment rows and runs Ablation H) |

Total 46 tasks. HO-40 is implemented as documentation (§4); the rest are **planned** and none is implemented in code.

---

## 6. First three tasks to authorize

**HO-37, HO-38, HO-39.**

| Order | HO | Why it is first |
|---|---|---|
| 1 | **HO-37** · Per-request accounting telemetry | It is the substrate: without a record of estimate, measured prompt, output limit and ceiling, nothing later can be explained or attributed. It also unblocks HO-10 and the cost split in HO-39. |
| 2 | **HO-38** · Auxiliary usage attribution | The baseline taken from today's dashboard **understates** cost (RSK-16; [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §2.3), so the three-way reconciliation must exist before the first baseline is trusted. It is independent of HO-37 and can run in parallel. |
| 3 | **HO-39** · Evaluation harness | It is the longest-lead item (XL) and turns every later HO into a decision instead of an opinion. It depends on HO-37, so it starts in the same wave. |

HO-40 is authorized with HO-39 as documentation (it can be drafted before the harness is complete) and the baseline run A is the first deliverable after HO-38 and HO-39. HO-05 is the first *optimization* to authorize once Phase 0 exits.

---

## 7. What would move a phase earlier or later

The order is evidence-based, so it should change when the evidence does:

- **HO-19 (map) moves earlier** if Phase 1's search fixes leave exploration cost unchanged on the exploration tasks (category 3), or if a second consumer needs the symbol index.
- **HO-08/HO-09 move later** if the manifest experiments show hidden tools confuse the model more than they save.
- **Phase 4 (memory) moves earlier** only if D1 and D10 are decided and the red-team fixture already exists; it never moves before Phase 2, because memory root files need the reload contract.
- **HO-28 is already outside the order** (release, not optimization); if the team-hardening branch fails the suite, Phase 6's HO-29/HO-30/HO-32 are blocked and the fix returns to its owning branch.
- **HO-39 can shrink** to the internal smoke set if D8's live budget is not approved; the prerequisite rule still holds because the protocol and the baseline are what matter, not the size of the task set.
- **Any Experiment that fails its gate is dropped, not re-run** until it wins ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5.1 stop rule).

---

## 8. Related documents

All relative to this file, in `plan/harness-optimization/`:

- [README.md](README.md) — the plan's entry point.
- [current-state-audit.md](current-state-audit.md) — what rally does today.
- [competitor-research.md](competitor-research.md) — what other harnesses do.
- [target-architecture.md](target-architecture.md) — the layered target design.
- [optimization-workstreams.md](optimization-workstreams.md) — the 40 HO tasks in full.
- [benchmark-and-evaluation.md](benchmark-and-evaluation.md) — metrics, ablations and statistics.
- [risk-register.md](risk-register.md) — RSK-01–RSK-28.
- [open-decisions.md](open-decisions.md) — D1–D10.
