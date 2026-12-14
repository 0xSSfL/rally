# Next cycle research 2

- **Status:** research notes. No code was written or changed.
- **Date:** 2026-12-14
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Access date for every source below:** 2026-12-14.
- **Method:** primary sources only (official documentation, official repositories, arXiv pages). Each topic records URL, access date, publication date, repo state and license where the source has one. rally equivalents come from the plan documents in this directory and are cited by section, not repeated.
- **Classification legend:** `MISSING CAPABILITY` · `EXISTING EQUIVALENT` · `EXPERIMENT` · `DEFER` · `REJECT`.
- **Attribution rule:** every number quoted from a paper or project is theirs, with its source. No benchmark number is rally's.

---

## 1. Programmatic tool pipelines

**Primary source (verified).** Anthropic, "Programmatic tool calling", <https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling>, accessed 2026-12-14. No publication date is shown (feature status "stable"); no repository or license applies to vendor documentation.

**Exact mechanism.** A tool definition gets `allowed_callers: ["code_execution_20260120"]` (or the code-execution version that supersedes it). The model then writes Python inside a code-execution container instead of issuing one tool call per model round trip. Tools become async Python functions (`await query_database({"sql": ...})`, parallel with `asyncio.gather`). When the running code calls a tool, execution pauses and the API returns a `tool_use` block whose `caller.tool_id` names the code-execution run; the host returns a `tool_result` and the program continues. Intermediate results stay out of the model context: only the program's final output returns. The container id must be passed back while a call is pending, the pending call times out after about four minutes, and containers expire 30 days after creation.

**What it solves.** Token and latency cost of N model round trips for N tool calls; lets the model filter, aggregate, loop and branch over tool output before it reaches the context window. The page's own example is 20 employee lookups collapsing "hundreds of kilobytes" to a few lines.

**Tradeoffs / limitations (documented).** Requires the code-execution tool; incompatible with `strict` structured outputs, forced `tool_choice`, and `disable_parallel_tool_use`; tools whose input schema has a recursive `$ref` cannot be called programmatically; MCP-connector tools and computer/browser tools cannot; responses while a call is pending may contain only `tool_result` blocks; `allowed_callers` is guidance, not a security boundary (the doc says so explicitly); data is not ZDR-eligible (retained up to 30 days per the page's metadata). The page also reports its own benchmark numbers on BrowseComp and DeepSearchQA (+11% performance, −24% input tokens); those are Anthropic's, not rally's.

**rally equivalent: YES.** CodeMode exists: `crates/rally-codemode`, the `execute` tool, a budgeted catalog, and MCP/machine/Console tools are CodeMode by default. Evidence in the plan: `plan/harness-optimization/current-state-audit.md` §3.3–3.4 and `target-architecture.md` L3 (H-TI1, catalog budget). The gap versus Anthropic's model is granularity: rally's built-in direct tools are not callable from `execute` unless a tool opts in.

**Classification: EXISTING EQUIVALENT** (with an optional extension below).

**H (optional extension).** Making a defined subset of direct built-ins callable from `execute` reduces model calls per verified task without lowering success. Metric: model calls and CPS per HO-40. **Implementation risk (low):** catalog growth and hidden tools (RSK-21), and per-tool schema duplication. **Evaluation requirement:** paired A/B on tasks that use several tools, with success and CPS intervals; no claim from a single task.

---

## 2. Searchable tool artifacts

**Primary source (verified).** Ke Zhang, Sahchit Chundur, Jerry Peprah Owusu, Mohammad Javad Abdolhosseini Qomi, Maziar Raissi, "Same Simulation, Different Evidence: Where Retrieved Tool Output Costs LLM Agents Accuracy", arXiv:2610.26836, <https://arxiv.org/abs/2610.26836>, v1 2026-10-19, v2 2026-11-16, accessed 2026-12-14, CC BY 4.0.

**Exact mechanism studied.** Agent harnesses keep long tool outputs out of the context window, save them to files, and let the agent retrieve them on demand (outline, search, ranged read). The paper holds a deterministic scientific simulator (PHREEQC) fixed, so every printed value is traceable, and compares in-context reports with section-index retrieval on 158 execution-verified multiple-choice items, then re-runs all 11,007 logged simulator calls to see where accuracy is lost.

**What it solves.** Context overflow from large tool outputs while keeping the full evidence addressable.

**Reported result (theirs, not rally's).** With retrieval, GPT-5.1 and GPT-5.2 lose 11.3 and 7.9 points, while Claude Opus 4.6 and Sonnet 4.6 show no detectable cost. Both GPT models still computed the keyed value about as often; what changed was the evidence they answered from ("evidence substitution": they skip the report, answer from their own higher-precision output files, and misround). With the simulation fixed, retrieval still costs GPT-5.2 9.4 points. Naming the authoritative output raises accuracy 6.3–7.9 points over plain retrieval for three GPT models; inlining outputs that fit works as well for GPT-5.1/5.2, while asking for correct rounding does not.

**Tradeoffs / limitations.** Model-dependent; retrieval interfaces can be worse than no retrieval if the agent substitutes its own artifacts for the authoritative one; one simulator and one task family; the harness, not the model, decides what is "authoritative".

**rally equivalent: PARTIAL.** rally persists oversized tool output to `<data>/tool-output/tool_<12 hex>` for 7 days with a marker and the path (`plan/harness-optimization/current-state-audit.md` §3.9), and generic file tools can read it if the model follows the path. There is no artifact outline/search/ranged-read layer: `optimization-workstreams.md` HO-07 is about bounding output, not retrieving it. So the artifact store exists; searchable retrieval does not.

**Classification: EXPERIMENT** (a missing retrieval layer over an existing artifact store).

**H.** An artifact outline/search/ranged-read tool over persisted tool output lowers accumulated-context tokens per task at equal success, and naming the authoritative artifact avoids the evidence-substitution loss. Metric: tokens per verified success and task accuracy on fixtures that force a large tool output, with an "authoritative named" vs "plain retrieval" condition. **Implementation risk (medium):** extra round trips, models ignoring the pointer, storage growth (already 7-day retention), and a retrieval index that duplicates the files. **Evaluation requirement:** paired A/B per HO-40 on tasks with oversized outputs, with the verifier independent of the tool that produced the artifact.

---

## 3. Critical-path profiling

**Primary sources (verified).**
- Agency, <https://github.com/agency-project/Agency>, accessed 2026-12-14. Public repo, 454 commits on `main` (no commit SHA is shown on the page), **license: UNKNOWN** (no license appears in the fetched About section or file list). README describes an interposition layer with a profiler over agent traces and a Web UI.
- Park, Yu, Zhou, Hong, Kim, Afifi, Wong, Stoica, Cheung, "System Optimizations for Cost-Efficient Agent Harnesses", arXiv:2611.12122, <https://arxiv.org/abs/2611.12122>, submitted 2026-11-09, accessed 2026-12-14, CC BY 4.0.

**Exact mechanism (verified part).** Capture every LLM call, tool invocation and decision as a replayable trace, then analyze cost-accumulation patterns across traces to find where tokens and calls go. The Agency paper frames this as finding "system opportunities to reduce token use and LLM calls without modifying the model or affecting task accuracy" (abstract). The specific "Critical Path Profiler" label appeared only in a search snippet; the fetched paper HTML contains no "critical path" string, and the NVIDIA NeMo Agent Toolkit profiler page (<https://docs.nvidia.com/nemo/agent-toolkit/1.6/workflows/profiler.html>) was **unreachable** on 2026-12-14. So the *general* mechanism is verified; that named feature is **UNKNOWN**.

**What it solves.** You cannot optimize what you cannot attribute: it finds the few calls that dominate end-to-end latency or cost.

**Tradeoffs / limitations.** Trace capture costs overhead and storage; attribution depends on complete spans (uninstrumented work shows up as "other"); wall-clock attribution on a busy machine is noisy; a profiler is diagnostic, not an optimization by itself.

**rally equivalent: PARTIAL.** rally has one trace root per drain, spans per compaction and request accounting with duration/latency (`plan/harness-optimization/current-state-audit.md` §7.3; `target-architecture.md` L8 `H-EV1`). There is no critical-path analysis and no report that attributes a run's time to its dominant chain.

**Classification: EXPERIMENT** (low cost, builds on existing spans).

**H.** A critical-path report derived from existing spans attributes the majority of a run's wall time to a short ranked list, and optimizing the top item reduces wall time more than optimizing a random item. Metric: `coverage = attributed time / wall time` and wall time before/after on replayed sessions. **Implementation risk (low):** incomplete spans make attribution misleading; do not present it as exact. **Evaluation requirement:** replay recorded sessions (no live cost), compare the derived ranking with a manual trace review, and pre-register the coverage threshold before looking at the data.

---

## 4. EfficientSkill

**Primary source (verified).** Deep Shah, Sanket Badhe, Nehal Kathrotia, Priyanka Tiwari, "EfficientSkill: Learning Skills for Token-Efficient Multi-Turn Agents", arXiv:2611.19823, <https://arxiv.org/abs/2611.19823>, submitted 2026-11-15, accessed 2026-12-14, CC BY 4.0.

**Exact mechanism (from the abstract).** A two-step framework: first discover a reliable skill without token penalties, then warm-start *accuracy-guarded pruning* from that skill to (a) compress instructions, (b) bound agent turns, and (c) offload reusable code into workspace utilities at zero implementation prompt cost. It is a skill optimizer, not a harness: it changes what the agent's instructions say and what lives in its workspace.

**What it solves.** Reflective skill optimizers accumulate edge-case rules, bloating prompts and pushing agents into long error-prone loops.

**Reported result (theirs, not rally's).** Across four models on MATH-500, ALFWorld and SpreadsheetBench, output tokens fall versus unconstrained EvoSkill in 11 of 12 configurations (up to 80%) while mean accuracy rises on every benchmark (including +14.3 and +17.5 points on SpreadsheetBench for Gemini 3.8 Flash and Grok 4.1 Fast). Total token usage and serving cost fall in every configuration, with or without full-prefix KV caching.

**Tradeoffs / limitations.** Needs many rollouts to discover and prune a skill; the accuracy guard is what makes pruning safe, so it needs a verifier; the abstract does not report the pruning thresholds or the failure cases; benchmarks are three, and a skill optimized on them may not transfer.

**rally equivalent: PARTIAL.** rally has skills and a planned lifecycle: budgets, authoring gate, effectiveness tracking, and post-compaction re-attach (`plan/harness-optimization/target-architecture.md` L6 `H-SL1`–`H-SL5`; `optimization-workstreams.md` HO-26/HO-27). There is no learned or pruned skill optimizer; HO-27's effectiveness tracking is the prerequisite.

**Classification: DEFER** (blocked on HO-26/HO-27 and effectiveness data, plus a verifier).

**H.** Accuracy-guarded pruning of an over-grown skill reduces listing and body tokens per success without reducing success. Metric: tokens per verified success, success rate. **Implementation risk (medium–high):** skill poisoning (RSK-02), regressions hidden by the guard's noise, and rollout cost. **Evaluation requirement:** offline replay of skill loads plus a paired live A/B per HO-40, with the skill's effect on success required to be non-negative before any token claim.

---

## 5. AutoSaddler

**Primary sources (verified).**
- Sungho Park et al., "AutoSaddler: Automatic Harness Optimization with Durable Updates from Agent Execution Traces", arXiv:2608.23041, <https://arxiv.org/abs/2608.23041>, submitted 2026-08-24, accessed 2026-12-14, CC BY 4.0. NeurIPS 2026 (per the repo README).
- Repository: <https://github.com/microsoft/AutoSaddler>, accessed 2026-12-14. Public, `main`, **14 commits** (no SHA is shown on the page), **MIT license**.

**Exact mechanism.** Harness improvement is formulated as an *offline learning problem* over prompts, tool definitions/implementations, middleware and agent-loop logic. Iterations use mini-batches of training tasks and three session types: **Diagnosis-Patch** (inspect failed traces and the harness code, propose structured Capability patches for code/infrastructure and Steering patches for textual behaviour), **Reflection** (compare pre/post traces, classify fixed/regressed/still-failing/still-passing, record reusable lessons) and **Evolution** (consult an EvoDAG to synthesize candidates from successful components across lineages). Candidates are immutable and content-addressed, verified on sampled training cases, and gated on a development split; the highest-ranked development candidate is returned when the rollout budget ends. Runs are durable: append-only `events.jsonl` is authoritative, with resumable state and forking by run id + event sequence.

**What it solves.** Manual, expensive harness design: it turns "try a prompt or tool change" into a repeatable, evidence-gated loop.

**Reported result (theirs, not rally's).** GAIA2 +9.0 pp (53.0 → 62.0), SWE-Bench Pro +9.6 pp (37.3 → 46.9), Terminal-Bench 2.0 +10.0 pp (40.0 → 50.0) over the base harnesses. Ablations suggest deep debugging beats shallow reflection, targeted beats unconstrained edits, and generalization-aware selection beats trajectory-specific repair.

**Tradeoffs / limitations.** Needs a benchmark, a large rollout budget, and a harness that can be expressed as code; the development split can overfit (the paper's own selection is dev-gated, not a guarantee); results are on three benchmarks with specific base harnesses; it optimizes whatever the evaluator rewards.

**rally equivalent: PARTIAL.** rally has the evaluation substrate (rally-eval HO-39, the experiment ledger `H-EV4`, the paired protocol HO-40) but no automatic harness optimizer. Evidence: `plan/harness-optimization/target-architecture.md` L8 and `benchmark-and-evaluation.md` §7.6.

**Classification: DEFER** (needs a working benchmark, Baseline A, a budget, owner approval, and an overfitting guard).

**H.** An AutoSaddler-style offline loop improves CPS on held-out tasks compared with manual harness edits at equal rollout budget. Metric: CPS and success on a held-out split. **Implementation risk (high):** overfitting the dev split (RSK-25), large live spend, non-reproducible candidates, and a "harness as code" surface larger than the current one. **Evaluation requirement:** HO-39/40 first, a pre-registered train/dev/test split, and every candidate reported with its full identity tuple; no candidate ships on offline numbers alone.

---

## 6. Offline harness optimization

**Primary sources (verified).**
- AutoSaddler (above): formulates harness optimization as offline mini-batch learning.
- Mingyu Lu, Timothy Ossowski, Tristan Naumann, Hoifung Poon, Peniel Argaw, "HERO: Harnessing Evidence for Test-time Refinement and Prompt Optimization in Program Generation", arXiv:2610.19184, <https://arxiv.org/abs/2610.19184>, v1 2026-10-13, v2 2026-10-17, accessed 2026-12-14, CC BY 4.0.

**Exact mechanism (HERO).** Two stages: offline, learn reusable prompt updates from execution-verified successes and failures and validate candidate revisions before adoption; at test time, treat the generated code as an instance-specific harness and refine it with execution feedback. The common idea across both sources: use recorded executions to propose harness changes, validate them offline against evidence, and only then adopt them.

**What it solves.** Harness changes are otherwise guesses; offline optimization can screen many candidates against logged or cheaply replayed evidence before paying for live runs.

**Tradeoffs / limitations.** The offline-to-online gap (a candidate that wins offline can lose live), overfitting to the logged task mix, non-determinism, and the need for enough traces. HERO's numbers are theirs: +7.6 pass@1 over the initial prompt offline, +2.0 more at test time across four SQL/Cypher/Python benchmarks.

**rally equivalent: PARTIAL.** rally has replay from the event log (`H-EV2`), an experiment ledger (`H-EV4`), rally-eval and the paired protocol: `plan/harness-optimization/target-architecture.md` L8, `benchmark-and-evaluation.md` §7.6. It has no optimizer that proposes and screens harness variants.

**Classification: DEFER** (same gate as AutoSaddler; it is the general formulation of which AutoSaddler is one implementation).

**H.** Offline candidate screening predicts the online ordering of harness variants on held-out tasks well enough that only candidates with a positive offline delta are run live, cutting live spend without losing a winner. Metric: rank correlation between offline and online deltas, and CPS on the survivors. **Implementation risk (high):** the offline/online gap can invert the ranking, and a small task batch makes it noise. **Evaluation requirement:** pre-register the split and the screening rule, keep every candidate's online result (including the ones offline rejected, on a sample) to test the prediction, and never adopt a harness change from offline evidence alone.

---

## Verified sources and classifications

| Topic | Primary source | Date | License | rally equivalent | Classification |
|---|---|---|---|---|---|
| Programmatic tool pipelines | platform.claude.com docs, programmatic tool calling | none shown | N/A (vendor docs) | CodeMode (`crates/rally-codemode`) | **EXISTING EQUIVALENT** |
| Searchable tool artifacts | arXiv:2610.26836 | v1 2026-10-19, v2 2026-11-16 | CC BY 4.0 | tool-output files, no retrieval layer | **EXPERIMENT** |
| Critical-path profiling | agency-project/Agency; arXiv:2611.12122 | 2026-11-09 | repo UNKNOWN; paper CC BY 4.0 | trace roots + spans + request latency | **EXPERIMENT** |
| EfficientSkill | arXiv:2611.19823 | 2026-11-15 | CC BY 4.0 | skills + HO-26/27, no optimizer | **DEFER** |
| AutoSaddler | arXiv:2608.23041; github.com/microsoft/AutoSaddler | 2026-08-24 | paper CC BY 4.0; repo MIT | rally-eval + experiment ledger | **DEFER** |
| Offline harness optimization | AutoSaddler; arXiv:2610.19184 (HERO) | 2026-08-24; 2026-10-13 | CC BY 4.0 | replay + ledger, no optimizer | **DEFER** |

## UNKNOWN / unverified

- The Agency repository's **license** is not shown on the fetched page: **UNKNOWN**.
- The "**Critical Path Profiler**" label: seen only in a search snippet; the fetched paper HTML has no "critical path" text and the NVIDIA NeMo profiler page was unreachable: **UNKNOWN**.
- Exact commit SHAs of `microsoft/AutoSaddler` and `agency-project/Agency`: not shown on the fetched pages: **UNKNOWN** (commit counts only: 14 and 454 on `main`).
- EfficientSkill's pruning thresholds and failure cases are not in the abstract: **UNKNOWN** without the full paper.
- Whether rally's CodeMode can be extended to direct built-ins without catalog bloat: **H**, not measured.
