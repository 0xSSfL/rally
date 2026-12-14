# Harness optimization plan

- **Status:** planning in progress. No source code has been changed by this plan, and no benchmark has been run for rally.
- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization` (based on `main` at `cd02d1e`)
- **Location:** `plan/harness-optimization/`
- **Inputs:** the four research notes in [`notes/`](notes/) — `audit-core.md`, `audit-orchestration.md`, `research-a.md`, `research-b.md`.

---

## 1. What this plan is, and what it is not

**It is** a design and evidence package for making rally's agent harness cheaper, more reliable and more effective per task: an audit of what exists, a survey of how other harnesses solve the same problems, a layered target architecture, a prioritised task backlog, a measurement design, a risk register and a list of decisions that need the owner.

**It is not:**

- **Code.** No crate, schema, migration or prompt has been changed. Every task in [optimization-workstreams.md](optimization-workstreams.md) is marked *planned*.
- **A benchmark result.** rally has not been evaluated here. No number in this folder is rally's score; every quoted benchmark number belongs to the project or paper that reported it (see [competitor-research.md](competitor-research.md) and [benchmark-and-evaluation.md](benchmark-and-evaluation.md)).
- **A commitment.** Hypotheses are labelled `H-…` and recommendations are the author's, not decisions. The owner decides, tracked in [open-decisions.md](open-decisions.md).
- **A rewrite.** The target architecture keeps rally's existing crates and runtime; only one new crate (`rally-repomap`) is proposed, and only because of its parser dependencies ([target-architecture.md](target-architecture.md) §5, §7).

---

## 2. Executive summary

### 2.1 Verified strengths

These are things the two audits found genuinely well built, and the detailed evidence is in [current-state-audit.md](current-state-audit.md) §Strengths. In short: a harness that owns its own data and storage, real provider breadth, a default-on reactive router with a health model, a pre-emptive account scheduler, host-enforced team collaboration, a Factory Board that reads only rally's own state, deliberate prompt-cache discipline, and background compaction off the critical path. The plan should protect them, not redesign them.

### 2.2 The most important architectural gaps

From [current-state-audit.md](current-state-audit.md) §11 and the layer facts in [target-architecture.md](target-architecture.md):

1. **The estimate describes a different request than the one sent.** It is a character heuristic (`compaction.rs:250-257`), omits the family prompt and identity block (`compaction.rs:746-752` vs `prompt.rs:77-81`), counts the wrong tool set (`runner.rs:878-885`) and is computed before hooks and the step-limit message (`runner.rs:903-917`). Three full estimates run per step (`runner.rs:916`; `compaction.rs:1350,1476`).
2. **Every step re-derives everything.** Discovery, the tool snapshot and the full history window are rebuilt per step (`runner.rs:595-647,815,1179`; `history.rs:92-116`), including a 2 s MCP flush and a CodeMode interpreter construction (`runner.rs:605-606,634`).
3. **Instruction sources have no budgets.** AGENTS.md files, every skill description and every loaded skill body are unbounded (`discovery.rs:54-67`; `instructions.rs:291-320`; `skill.rs:67-89`).
4. **Tool-output bounds are inconsistent.** A tool that sets a `truncated` key opts out of the generic bound (`tool_output.rs:36-38`); grep can return ~200 KB (DERIVED, audit-core §C7); nested CodeMode output is bounded only by the outer result (`runner.rs:2234-2238`).
5. **Compaction is a summary row, not an explainable event.** There is no shadowed range, no reload contract, and nested-instruction dedupe scans all stored messages so a path may never be re-injected (`lower.rs:377-396`; `host.rs:103-125`).
6. **Auxiliary spend is unattributable.** `provider_usage` reads only assistant messages (`provider_usage.rs:611-649`), so compaction, warming and title usage is in session totals but absent from the usage dashboard.
7. **No persistent memory, no repository map, no benchmark harness.** The audits found none; the target layers L5, L4 and L8 are where they would live.
8. **Team effort is unbounded and unverified end to end.** No total team cost bound exists (`plan/team-collaboration/roadmap.md:54-56`), the reviewer-different-model rule is advisory (`subagent.rs:20-21,43`), and no live-provider team test exists ([current-state-audit.md](current-state-audit.md) §9).

### 2.3 Biggest token and cost opportunities

All are hypotheses with unmeasured magnitude; the task backlog names the measurement for each ([optimization-workstreams.md](optimization-workstreams.md), method HO-40 in [benchmark-and-evaluation.md](benchmark-and-evaluation.md)):

1. **Tool-output efficiency** (workstream 2): worst-case outputs are unbounded today, and every result is re-sent on every later step.
2. **Instruction-source budgets** (workstream 1): one large AGENTS.md or skill index is paid on every request.
3. **Estimate correctness and one estimate per step** (workstream 1): fewer overflow retries, fewer wasted continuation round-trips, no three-way disagreement.
4. **Cache accounting and policy** (workstream 3): no hit-rate metric exists, warming and compaction-model choices are unmeasured.
5. **Compaction cost guards** (workstream 4): background summaries are billed even when unused (`compaction.rs:923-936,1497-1513`).
6. **Deferred tool disclosure and tool-set minimization** (workstream 2): promising but must be measured, because hidden tools can make the model think a capability does not exist (research-a.md §4.3).

The published evidence points the same way: HarnessTax (arXiv:2612.05657) found that the harness moves cost far more than success, with the prefix and accumulated context dominating the extra cost. The full findings, their limitations and their relevance are recorded in [competitor-research.md](competitor-research.md) §9, and none of it is rally's result.

### 2.4 Which improvements most likely raise task quality

A ranked hypothesis, not a measurement; each item links to the task that must prove it:

1. **Post-compaction reload contract + structured checkpoint + durable handoff** (HO-14, HO-16, HO-17): the audit found silent loss across compaction, and Anthropic reports that compaction alone was not sufficient for long-running work. HO-16 is described in the workstream document as the largest quality lever in that workstream.
2. **Estimation and request alignment** (HO-01, HO-02): fewer overflow retries and truncated answers; a reliability gain more than a capability gain.
3. **Deterministic pruning before summarization** (HO-13): a better summary for the same budget, because the model summarizes conversation instead of stale shell dumps.
4. **Persistent memory** (HO-21): continuity across sessions, but with a real risk of staleness and poisoning; it is a P1 experiment, not a proven improvement.
5. **Repository map** (HO-19): a plausible navigation gain, kept as an experiment because the map costs tokens on every request.
6. **Smaller advertised tool set** (HO-09): mostly a cost lever; quality is expected to be neutral only if the preset matches the task.

---

## 3. Objectives and scope

The owner's nine objectives, and where each is addressed. "Addressed" means a design or a measurement exists in the plan, not that a result exists.

| # | Objective | What success looks like | Where it is addressed |
|---|---|---|---|
| 1 | **Token reduction** | Fewer input tokens per task at equal success: smaller prefixes, bounded tool output, bounded instruction sources. | Workstreams 1–3 ([optimization-workstreams.md](optimization-workstreams.md)); [target-architecture.md](target-architecture.md) L2/L3 |
| 2 | **Cost per success** | The primary metric (cost per independently verified successful task) improves or stays equivalent with a lower total spend. | [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §1.1, §7 |
| 3 | **Quality** | Higher verified success rate and fewer regressions on the same model and tasks. | Ablations in [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §5; workstreams 4–6 |
| 4 | **Context and long sessions** | A session after compaction behaves like the same session: explicit reload, shadowed range, no silent loss. | [target-architecture.md](target-architecture.md) L2; HO-13–HO-17 |
| 5 | **Persistent memory** | Durable facts across sessions with a bounded, scanned, rally-owned store; no memory becomes a system rule. | L5; HO-21–HO-25; [open-decisions.md](open-decisions.md) D1, D10 |
| 6 | **Multi-agent** | Teams only when their cost per success beats solo, with enforced budgets and independent review. | L7; [target-architecture.md](target-architecture.md) H-AO1–H-AO6; [risk-register.md](risk-register.md) RSK-13, RSK-15 |
| 7 | **Learning from success** | Skills and effectiveness data that improve future tasks, with human-gated promotion. | L6; H-SL1–H-SL5; [open-decisions.md](open-decisions.md) D7 |
| 8 | **Adaptivity** | Staffing, model roles and routing respond to measured task signals, not only keywords. | L7; H-AO1–H-AO4; D3, D4 |
| 9 | **Speed, independence and Rust architecture** | Lower per-step latency, model/provider independence, and no gratuitous crates or non-Rust dependencies. | HO-03; one new crate only (`rally-repomap`, L4); [target-architecture.md](target-architecture.md) §5, §7 |

**In scope:** rally's own harness (runtime, context, tools, repository intelligence, knowledge, skills, orchestration, evaluation), its documentation inside this folder, and the evaluation of changes against pinned benchmarks.

**Out of scope:** changing rally's data-ownership policy, making Obsidian a team board or an automatic context source, replacing SQLite with JSONL, provider-specific intelligence, and any claim about rally's performance that has not been measured.

---

## 4. Method

The plan follows one pipeline; each step produced one document, and each document feeds the next.

| Step | Question | Output | Rule applied |
|---|---|---|---|
| 1. Audit | What exists, where, and how well is it proven? | [current-state-audit.md](current-state-audit.md) | Facts only, with `file:line`; unknown stays UNKNOWN |
| 2. Competitor research | How do other harnesses solve the same problems? | [competitor-research.md](competitor-research.md) | Primary sources only; adopt/adapt/experiment/defer/reject verdict per mechanism |
| 3. Architecture | What should own each responsibility? | [target-architecture.md](target-architecture.md) | One owner per layer; facts separated from `H-…` hypotheses |
| 4. Workstreams | What exactly do we build, in what order? | [optimization-workstreams.md](optimization-workstreams.md) | One `HO-NN` row per task with problem, change, tests, rollback, priority |
| 5. Benchmarks | How do we know it worked? | [benchmark-and-evaluation.md](benchmark-and-evaluation.md) | Primary metric, cost attribution, paired statistics; no invented numbers |
| 6. Roadmap | When does each phase happen? | [roadmap.md](roadmap.md) | Sequencing by dependency and risk |
| 7. Risks | What can go wrong? | [risk-register.md](risk-register.md) | Evidence + status tag, likelihood, impact, owner, residual |
| 8. Decisions | What needs the owner? | [open-decisions.md](open-decisions.md) | Alternatives, recommendation, consequences, settling evidence |

A step can send work back: a hypothesis with no motivating fact is deleted ([target-architecture.md](target-architecture.md) §6), and a task whose benchmark method cannot be defined does not ship ([benchmark-and-evaluation.md](benchmark-and-evaluation.md) §0).

---

## 5. Major decisions

The full list is D1–D10 in [open-decisions.md](open-decisions.md). The three that change the architecture or the evidence base most are:

1. **D5 — context strategy: compaction vs fresh-context handoff, and the checkpoint guarantees before any reset.** This is the core of L2, the largest audit surface, and it decides whether a reset can ever be trusted. The recommendation is *both*, with seven checkpoint guarantees (shadowed range, balanced tool pairs, re-derivable disk context, recoverable dropped content, window-relative dedupe, measured headroom, a replay test) as acceptance criteria.
2. **D8 — benchmark adoption: task set, models, repeats and the live-provider budget.** Every other claim in this plan depends on it, and it needs the owner's budget and credentials. The recommendation is an internal deterministic smoke set first, then Terminal-Bench 2.0 with pinned versions, SWE-bench Lite second, and a HarnessTax-style paired study only for specific claims.
3. **D10 — memory trust boundaries: can model-generated observations become system instructions?** The recommendation is a categorical **no**: memory is labelled data with provenance, never a system message or an instruction-baseline entry; only a human editing a rally-owned instruction file can promote it.

D1 (Obsidian integration), D2 (router documentation), D9 (concurrency accounting) and the others matter too and can proceed in parallel; they are recorded with their alternatives in [open-decisions.md](open-decisions.md).

---

## 6. Document index

All links are relative to this folder.

| Document | What it is |
|---|---|
| [README.md](README.md) | This entry point: what the plan is, objectives, method, status. |
| [current-state-audit.md](current-state-audit.md) | Inventory of what rally does today: strengths, `file:line` evidence, limitations, documentation-vs-code discrepancies. |
| [competitor-research.md](competitor-research.md) | Fourteen coding and general-purpose harnesses plus six paper/benchmark records, organised by mechanism, each with a rally verdict. |
| [target-architecture.md](target-architecture.md) | rally's proposed future design: eight layers, one owner each, facts separated from design hypotheses (`H-…`). |
| [optimization-workstreams.md](optimization-workstreams.md) | The prioritised task backlog: shared `HO-NN` numbering, with problem, proposed change, acceptance criteria, tests, benchmark method, rollback and priority per task. |
| [benchmark-and-evaluation.md](benchmark-and-evaluation.md) | How every claim is measured: metrics, baseline protocol, cost attribution, scenario suite, ablations A–H, paired statistics, cross-harness fairness. |
| [roadmap.md](roadmap.md) | Sequencing and phases: phase order, gates, dependencies and the evidence each phase must leave behind. |
| [phase-0-report.md](phase-0-report.md) | Implementation record of Phase 0 (HO-37/38/39): what landed, accounting semantics, tests, limits and the proposed live budget. |
| [risk-register.md](risk-register.md) | 28 risks across security, reliability, cost, complexity, compatibility and maintenance, each with evidence, likelihood, impact, mitigation, trigger, owner and residual risk, plus a top 10. |
| [open-decisions.md](open-decisions.md) | D1–D10 decisions that need the owner, each with context, alternatives, a recommendation, consequences and the evidence that would settle it. |
| [notes/](notes/) | Source material: two read-only audits and two primary-source research notes. Not part of the plan's conclusions by themselves; every claim drawn from them is cited. |

---

## 7. How to read the plan

**If you are implementing** (an agent or engineer about to write code):

1. [optimization-workstreams.md](optimization-workstreams.md) — pick the next `HO-NN` by priority; it has the problem, the proposed change, acceptance criteria, required tests, rollback and dependencies.
2. [target-architecture.md](target-architecture.md) §3 for the owning layer of the files you will touch (and §5 for the crate).
3. [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §4–§5 for how your change will be judged, and [risk-register.md](risk-register.md) for the risk row that names your area.
4. Read the relevant `notes/audit-core.md` / `notes/audit-orchestration.md` section for the exact `file:line` evidence before changing anything.

**If you are reviewing** (a maintainer checking the plan or a PR against it):

1. [current-state-audit.md](current-state-audit.md) §11 (the limitations) and §10 (the doc-vs-code discrepancies).
2. [target-architecture.md](target-architecture.md) §6 (facts → hypotheses ledger): a hypothesis with no motivating fact is not ready.
3. [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §7 (comparison methodology and the anti-patterns it forbids).
4. [risk-register.md](risk-register.md) §0.2 (proven vs hypothesis vs UNKNOWN) and §8 (top 10).

**If you are the owner** (deciding what happens next):

1. This README, then [open-decisions.md](open-decisions.md) §Summary table (D1–D10 with urgency and recommendations).
2. [roadmap.md](roadmap.md) for sequencing.
3. [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §1 (what will be measured) and §8 (what the published evidence does and does not support).
4. [risk-register.md](risk-register.md) §9 (the three risks that must be mitigated before the first implementation phase).

---

## 8. Status of the plan

As of 2026-12-10:

| Document | Status |
|---|---|
| README.md | **Written** (this file) |
| current-state-audit.md | **Written** |
| competitor-research.md | **Written** |
| target-architecture.md | **Written** |
| optimization-workstreams.md | **Written** (HO-01–HO-40 across ten workstreams) |
| benchmark-and-evaluation.md | **Written** |
| roadmap.md | **Written** |
| risk-register.md | **Written** |
| open-decisions.md | **Written** (D1–D10) |

All nine plan documents are written. No implementation has started: no code changed, no benchmark run, no worktree created for a workstream. The plan's first implementation phase is the measurement foundation described in [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §9.

---

## 9. Constraints carried from rally's rules

Every document and future implementation is bound by rally's non-negotiable rules: rally owns its data and writes only to its own XDG directories, `rally.db` is authoritative for live state, Obsidian is never a team task board, personal and creative vaults are never accessed automatically, and the upstream compatibility surfaces keep their names. The full list, with paths and rationale, is [target-architecture.md](target-architecture.md) §1.

---

## 10. Evidence conventions

- `[Proven]` / `[Hypothesis]` / `[UNKNOWN]` mark the evidence status of a risk or claim ([risk-register.md](risk-register.md) §0.2).
- Numbers from other projects are always attributed and never presented as rally's.
- A missing value is written as "to be measured" or UNKNOWN, never guessed.
- Vendor documentation describes mechanisms, not measured outcomes ([competitor-research.md](competitor-research.md) §12).
