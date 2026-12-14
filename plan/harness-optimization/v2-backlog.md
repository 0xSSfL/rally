# Optimization V2 backlog

- **Date:** 2026-12-14
- **Status:** backlog only. Nothing here is implemented in the V1 release candidate.
- **Evidence:** [next-cycle-research.md](next-cycle-research.md) (primary sources, access date 2026-12-14) and the V1 documents in this directory.
- **Rule:** a proposal lands only through the paired protocol (`benchmark-and-evaluation.md` §7.6) with a pre-declared metric. Unverified sources stay UNKNOWN.

## Candidate work

| ID | Capability | What Rally has today | Gap / hypothesis (H) | Risk | Evaluation requirement | Class |
|---|---|---|---|---|---|---|
| V2-01 | Command-aware deterministic output compression (RTK-style) | Generic output bounds and artifact spill (`tool_output.rs`), no command-aware compression | H: compressing known-verbose commands (tests, builds, listings) deterministically before the model sees them lowers accumulated context without lowering success | Losing lines the task needed; the marker must keep the full output reachable | Paired tasks on large-output fixtures; success must not drop beyond the margin | Experiment |
| V2-02 | Searchable tool artifacts (Context Mode-style) | Artifacts are saved and addressable by path; no index or search over them | H: an FTS/BM25 index over saved artifacts reduces re-reads and context injection on long sessions | Retrieval can surface the wrong artifact; index storage | Paired long-session tasks; measure re-reads, injected tokens, success | Experiment |
| V2-03 | More efficient Code Mode | Code Mode exists with a catalog budget and nested bounds; every eligible built-in is not necessarily code-callable | H: widening the code-callable set and narrowing the eager tool list cuts tool-schema tokens | Model misuse of the bridge; permission path must stay the real tool | Deterministic tool-permission tests plus paired tool-heavy tasks | Adapt |
| V2-04 | Typed tool-result schemas | Both `outputSchema` and `structuredContent` are stored and consumed, but results are not validated and schemas are not advertised | H: validating MCP tool results and advertising their schemas reduces malformed-result repairs | Providers that violate their own schema would start failing | Fixture tests with valid/invalid results; paired tasks | Adapt |
| V2-05 | Task-adaptive reasoning effort | Effort variants are selectable but never chosen per task | H: raising effort only for tasks the profile marks complex lowers cost without lowering success | Wrong profile silently lowers quality | The HO-40 protocol with success as the guardrail | Experiment |
| V2-06 | Critical-path profiling | Spans and request latency exist; no critical-path analysis | H: identifying the critical path in a turn focuses optimization on the step that dominates wall time | Profiling overhead; misreading parallel work | Instrumentation correctness tests, then a paired comparison | Experiment |
| V2-07 | Selective tool execution and batching | Tool calls are forked and joined per step; no cross-call batching or selection policy | H: batching independent calls and skipping redundant reads reduces requests and latency | Correctness of ordering and permissions | Deterministic tests plus paired tasks | Experiment |

## Deferred (prerequisites or evaluation criteria not established)

- EfficientSkill-style instruction compression.
- AutoSaddler-style automatic harness modification.
- Offline harness optimization loops.
- Any autonomous skill distillation or self-modification.

These wait for a trustworthy evaluation ledger and an explicit approval gate; none may change trusted instructions automatically.

## Reuse first

V2 must extend, not duplicate: `tool_output.rs` (V2-01/02), Code Mode and the registry (V2-03), the MCP decode path (V2-04), `ladder`/`triage` (V2-05), the trace spans (V2-06), and `step.rs` (V2-07).
