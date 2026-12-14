# Next-cycle research addendum

- **Date:** 2026-12-14
- **Purpose:** the optimization backlog after this release candidate. Nothing here is implemented.
- **Method:** each topic was checked against primary sources (official docs, repositories, papers) with URL, access date, publication date, version and license where available, then compared with rally's actual integrated implementation.
- **Rules:** unverifiable names are marked UNKNOWN, and no benchmark number belongs to rally.

---

# Next-cycle research 1

- **Date:** 2026-12-14 (every source accessed on this date)
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Scope:** six candidate mechanisms for the next optimization cycle, each checked against a
  primary source and against rally's current plan
  ([current-state-audit.md](../current-state-audit.md),
  [target-architecture.md](../target-architecture.md),
  [optimization-workstreams.md](../optimization-workstreams.md)).
- **Method:** web search was unavailable in this session, so projects were found through the
  GitHub REST search API and then read from their own repositories, READMEs, LICENSE files and
  official documentation pages. Nothing is taken from a secondary blog.
- **Number rule:** every benchmark number below belongs to the project that reported it. None is
  rally's result.

Classification legend: **MISSING CAPABILITY** · **EXISTING EQUIVALENT** · **EXPERIMENT** ·
**DEFER** · **REJECT**.

---

## 1. RTK

### What was verified (name resolution)

**RTK = "Rust Token Killer"**, the CLI token-reduction proxy at
<https://github.com/rtk-ai/rtk>. I searched the GitHub repository index for `RTK llm agent` and
for `"Rust Token Killer"`; this is the project those results and several agent plugins refer to.
The alternative reading in the brief, "Radix Tree KV", was **not** verified: no project of that
name was found in the searches, and whether one exists is **UNKNOWN**. This entry describes only
`rtk-ai/rtk`.

| Field | Value |
|---|---|
| Primary source | <https://github.com/rtk-ai/rtk> (README fetched from the `develop` branch) |
| Accessed | 2026-12-14 |
| Publication date | repository active; README undated |
| Version / commit | latest release **v1.3.0** (2026-11-30); `develop` commit **b52473392ef1** (2026-12-13) |
| License | dual: `rtk` = **Apache-2.0 + BUSL-1.1**; `rtk-oss` = **Apache-2.0 only**; `rtk-proxy` = **BUSL-1.1** (README "Editions and licence") |

### The exact mechanism

A CLI proxy installed into a coding agent as a hook (`rtk init -g`, with per-agent variants for
Claude Code, Codex, Gemini CLI, Copilot, Cursor, etc.). The hook **rewrites shell commands**:
`git status` becomes `rtk git status`, and RTK prints a compressed version of the command's
output, which is what the agent reads. The README claims 100+ commands, under 25 ms per command.
Built-in tools such as Read/Grep/Glob pass through unless a "pipeline" handles them. An optional
separate `rtk-proxy` daemon applies the same idea to provider-API traffic. `rtk gain` reports the
savings it recorded locally.

### What it solves

Command output (tests, diffs, logs, builds) is a large share of the input tokens a coding agent
accumulates, and most of it is re-sent every later step. Compressing at the source reduces every
subsequent request, not just the next one.

### Tradeoffs and limitations

- **Lossy at the source.** The agent reads the compressed output; whether the original is still
  retrievable by the agent is not stated on the README. A compressed test log that hides the exact
  failing assertion is a real failure mode.
- **Estimated savings.** The README says token counts are estimated as `bytes / 4`, so the
  percentages are reliable and the absolute numbers approximate. The "up to 90% less command
  output" figure is the project's own claim, not rally's.
- **Command rewriting is a trust surface.** The hook changes what the agent executes, and the
  README warns that a pipeline can rewrite commands and send content to models it declares.
- **Licence is split.** The full `rtk` edition and the proxy carry BUSL-1.1 terms; only `rtk-oss`
  is Apache-2.0. Production use is stated to be free, but offering it as a commercial product is
  restricted.

### Rally today

rally bounds tool output but does not compress or rewrite it: the generic output bound and
persisted overflow live in `crates/rally-tools/src/tool_output.rs`, shell output is tail-marked in
`crates/rally-tools/src/shell/result.rs`, and `read` has its own caps
(`crates/rally-tools/src/tools/read.rs`). Per-tool byte caps for grep/glob are planned as HO-05,
`read` bounds as HO-06, nested CodeMode output as HO-07
([optimization-workstreams.md](../optimization-workstreams.md)).

### Classification: EXPERIMENT

- **Measurable hypothesis:** routing large shell outputs through a *recoverable* compressor (the
  full output stays in rally's own spill file; the model sees a compressed view plus a pointer)
  lowers tokens per successful task without lowering success.
- **Implementation risk:** the compressor hides the one line the model needs; command rewriting
  changes execution semantics across platforms; the compressed form may be worse for reasoning
  than plain truncation.
- **Evaluation requirement:** paired tasks that require finding an error in a large log, with and
  without compression, using the HO-40 protocol: success, tokens per success, CPS; guardrail: no
  rise in failed tool calls. Compare against rally's existing truncation, not against nothing.
  Never adopt the project's percentage as rally's.

---

## 2. Context Mode

### What was verified

The project is **`mksglu/context-mode`**, a local plugin for coding agents (the README lists 11
hosts: Claude Code, Codex, Gemini CLI, Qwen Code, Pi, OMP, OpenCode, Copilot CLI, Kiro, VS Code,
ZCode).

| Field | Value |
|---|---|
| Primary source | <https://github.com/mksglu/context-mode> (README), <https://raw.githubusercontent.com/mksglu/context-mode/main/LICENSE> |
| Accessed | 2026-12-14 |
| Publication date | repository active; README undated |
| Version / commit | **v2.2.20** (2026-12-13); `main` commit **8567571bfbb2** (2026-12-14) |
| License | **Elastic License 2.0 (ELv2)** — source-available, not an OSI licence (README badge and LICENSE; GitHub reports `NOASSERTION`) |
| Other metadata | npm package `context-mode`; Node **24.15.0+** |

### The exact mechanism

A plugin (hooks + MCP server + skills) that keeps tool output out of the model's context:

1. A `PreToolUse` hook intercepts calls in a fixed order (user deny list, WebFetch/curl/wget,
   inline HTTP/build commands, a full-file Read over `OUTPUT_CAP` 16,384 B, one-file shell dumps).
   It refuses the call and tells the agent the exact `ctx_*` call to use instead.
2. `ctx_execute` runs the agent's script in a local sandbox; only what the script prints returns.
   This is the "Code Mode" step.
3. Full output is chunked (≤ 4,096 B) into SQLite FTS5 at `~/.context-mode/context.db` (one DB
   per project): a Porter-stemmed table plus a trigram table.
4. `ctx_search` ranks with BM25 and fuses the two lists with Reciprocal Rank Fusion (`k = 60`);
   snippets are ≤ 800 B.
5. `ctx_index`, `ctx_batch`, `ctx_resume` read the index. After compaction the agent gets a state
   block of at most 2,048 B, with `ctx_resume(seq)` pointers to full rows; a prompt-match block
   restores journal rows by BM25.

### What it solves

Every tool result is copied back through the model. Running the work in a sandbox and returning
only the asked-for slice (or a search hit) keeps the context small while the full data stays on
disk and searchable.

### Tradeoffs and limitations

- **Extra round trips and learning cost.** The agent must use the `ctx_*` tools and write good
  queries; content it does not search for is invisible.
- **Its own store.** The index lives under `~/.context-mode`, outside rally's XDG directories.
  Adopting the design means re-implementing it in rally's own store, not pointing rally at this
  one (rally's data-ownership rule).
- **Licence.** ELv2 is source-available, with restrictions on providing it as a service; it is not
  an open-source licence.
- **Reported numbers are theirs.** The README reports a 99.4% median byte reduction on its 36
  bench rows with ≥ 10 KB of raw output, and a 98% claim from its Hacker News thread. Both are the
  project's measurements, not rally's.

### Rally today

rally has the pieces but not the retrieval loop: Code Mode lives in `crates/rally-codemode`, the
generic tool-output bound and spilled overflow in `crates/rally-tools/src/tool_output.rs`, and
compaction in `crates/rally-core/src/compaction.rs`. There is no full-text index over spilled
outputs and no query tool that lets the model retrieve a slice instead of re-reading a file.

### Classification: EXPERIMENT

- **Measurable hypothesis:** indexing every spilled tool output in rally's own SQLite (FTS5) and
  exposing one search tool reduces prompt tokens and failed "find the line" turns on long-session
  tasks.
- **Implementation risk:** index growth and retention, ranking quality, a new tool the model must
  learn, and keeping everything under `~/.local/share/rally` (never `~/.context-mode`).
- **Evaluation requirement:** paired tasks with large tool outputs (logs, test runs, large files)
  under HO-40: success, tokens per success, CPS, retrieval relevance; guardrails: no increase in
  turns-to-find and no cross-project hits. The 99.4% figure is not a rally target.

---

## 3. Agency

### What was verified (name resolution)

"Agency" is ambiguous. I verified exactly one project: **`operand/agency`** at
<https://github.com/operand/agency>. Other repositories with the same word exist (for example
`ryszard/agency`, a Go agent library, and `jnMetaCode/agency-agents-zh`, a collection of agent
roles); **which one the brief meant is UNKNOWN**. This entry describes only `operand/agency`.

| Field | Value |
|---|---|
| Primary source | <https://github.com/operand/agency> (README) |
| Accessed | 2026-12-14 |
| Publication date | repository active; README undated |
| Version / commit | latest release **v1.6.3** (2024-04-24); `main` commit **02dc556579b1** (2026-03-15) |
| License | **MIT** |

### The exact mechanism

A Python **Actor-model framework** for agent-integrated systems. Every entity is an `Agent`
(AI agents, software interfaces and humans alike). Actions are methods annotated `@action`; other
agents discover them at runtime and invoke them by sending a message
(`{'to': 'CalcAgent', 'action': {'name': 'add', 'args': {...}}}`). Actions can declare access
policies (`ACCESS_PERMITTED`, `ACCESS_REQUESTED`, …). It supports multiprocessing and threading,
AMQP for networked agent systems, lifecycle callbacks and logging; a Gradio demo and Docker setup
are included.

### What it solves

A small, language-level foundation for multi-agent applications: message passing, discovery and
access control as first-class objects, instead of one prompt loop with ad-hoc tool calls.

### Tradeoffs and limitations

- It is a general agent framework, not a coding harness: no model routing, no context
  management, no code-editing loop, no benchmark.
- AMQP/networked mode adds operational complexity.
- The latest release is from 2024 even though the repository received commits in 2026, so release
  maturity and activity disagree.

### Rally today

rally already has multi-agent orchestration: durable team generations with a task board, claims,
review and direct messaging in `crates/rally-core/src/team.rs`, and the subagent tools in
`crates/rally-tools/src/tools/subagent.rs`, `subagent_control.rs` and `team.rs`. Rally's model is
session/team based, not an actor runtime, but the capability space (spawn, discover, message,
restrict) overlaps.

### Classification: EXISTING EQUIVALENT

No new hypothesis is needed for the core capability. The one idea worth an optional experiment is
the actor-style **per-action access policy as a first-class object**: rally's permission rules are
per tool/resource ([current-state-audit.md](../current-state-audit.md) §5.2), not per action of an
agent; if a future cycle wants that granularity, it should be its own proposal, not a framework
adoption.

---

## 4. Beyond Plain MCP

### What was verified

"Beyond Plain MCP" is the title of a **pre-registered study** whose harness, tasks, traces and
analysis are in **`abhishek085/mcp-decision-layer`**. The README describes a paper but does not
link one; its location is **UNKNOWN**.

| Field | Value |
|---|---|
| Primary source | <https://github.com/abhishek085/mcp-decision-layer> (README) |
| Accessed | 2026-12-14 |
| Publication date | repository pushed 2026-11-13; no paper link |
| Version / commit | no release; `main` commit **a86e26293ecd** (2026-11-13) |
| License | **Apache-2.0** |

### The exact mechanism

A controlled comparison of four MCP set-ups: **A** plain MCP, **B** a router (decision layer) with
JSON calls, **C** code mode, **D** router + code mode. Three open-weight agents, a sealed test
split of **119 tasks × 3 agents × 5 set-ups**, pre-registered in `docs/PREREG.md` with a frozen
tag. Success is checked against the final state of a simulated world (12 servers, 42 tools), not
the model's claim. The utility is `U = success − 0.01 × tokens/1000 − 0.002 × latency_s`.

### What it solves

It asks which architecture actually pays: hiding tool descriptions behind a router, letting the
model write one script (code mode), or both.

### Reported results (the study's, not rally's)

- H1 (code mode beats plain MCP) supported for two agents, with code mode cutting tokens by
  **70–90%** for all three.
- H3 (router + code mode beats code mode alone) **not confirmed** for any agent.
- H4 (router + code mode beats router + JSON) supported for one agent.
- Removing **return-shape hints** from the stubs lowered code-mode success by **22.7 points**
  and **39.5 points** for two agents.
- Exploratory: an unbounded fallback made the decision layer **14× slower** at 2,000 tools; a
  prompted LLM router could be **hijacked by a poisoned tool description**.

### Tradeoffs and limitations

The authors state them: a synthetic world with instant tools, template families shared between
development and test, one run per cell at temperature 0, quantised agents run without thinking,
and no real third-party MCP servers or external benchmarks. The repository is early (0 stars at
fetch), and the paper was not located.

### Rally today

rally has code mode (`crates/rally-codemode`), the CodeMode catalog with its inline/update budgets
(`crates/rally-codemode/src/catalog.rs`), and planned deferred tool disclosure (HO-08) and tool-set
minimization (HO-09). It has no decision-layer router beyond those plans, and no study of stub
return-shape hints.

### Classification: EXPERIMENT

- **Measurable hypothesis:** giving CodeMode stubs explicit return-shape hints raises task success
  more than adding a tool router, at equal or lower cost.
- **Implementation risk:** hint maintenance per tool; router latency at large tool counts;
  poisoned tool descriptions if a model-based router is used; another moving part in the request
  path.
- **Evaluation requirement:** paired tasks in the HO-40 design across plain, code, and
  code + router arms: success, tokens per success, CPS, latency; guardrail: no increase in
  wrong-tool selection. The study's percentages are not rally's targets.

---

## 5. Adaptive reasoning effort

### What was verified

Two official API docs describe the effort control:

| Field | Anthropic | OpenAI |
|---|---|---|
| Primary source | <https://platform.claude.com/docs/en/build-with-claude/effort> (from the `docs.anthropic.com` redirect) | <https://developers.openai.com/api/docs/guides/reasoning> |
| Accessed | 2026-12-14 | 2026-12-14 |
| Publication date | undated docs page | undated docs page |
| Version / commit | not applicable (hosted API docs) | not applicable |
| License | vendor documentation, all rights reserved | vendor documentation, all rights reserved |

Related Anthropic page: <https://platform.claude.com/docs/en/build-with-claude/extended-thinking>
(manual thinking is legacy; adaptive thinking is the recommended mode).

### The exact mechanism

- **Anthropic:** `output_config.effort` on a request (or per-message effort, which preserves the
  prompt cache). Levels are `max`, `xhigh`, `high`, `medium`, `low`; defaults are model-dependent
  (`high` on most, `medium` on some). Effort affects **all** output tokens: text, tool calls and
  thinking. It is "a behavioural signal, not a strict token budget".
- **OpenAI:** `reasoning.effort` in the Responses API (or `reasoning_effort` in Chat Completions),
  with model-dependent values among `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`.
  The guide says models also reason adaptively across efforts, using fewer tokens on simpler
  tasks. A `configuration_update` item can change effort mid-conversation while preserving the
  prompt prefix for caching.

### What it solves

One knob to trade quality, latency and cost per request instead of switching to a smaller or
larger model. It matters most for harnesses that fan out subagents and steps with different
difficulty.

### Tradeoffs and limitations

- Not a hard budget: the model may stop well before the budget or overshoot at `max` effort.
- Changing top-level effort between requests can invalidate prompt-cache prefixes (Anthropic);
  per-message updates exist only on some models.
- Defaults differ per model, so an unset effort is not a constant.
- Low effort can skip checks or searches in long agent prompts (Anthropic's Haiku guidance).
- Provider support is uneven; rally's model catalog spans providers.

### Rally today

rally can already *select* an effort: Claude Agent models expose effort variants
(`crates/rally-core/src/claude_agent/mod.rs` maps `efforts` to `Variant` settings `{"effort": …}`)
and the bridge validates the values (`crates/rally-core/src/claude_agent/bridge.rs:121-124`). The
staffing ladder has an `effort` field but always passes `None` because there is no per-session
effort accessor (`crates/rally-core/src/ladder.rs`; [current-state-audit.md](../current-state-audit.md)
§4.4). Nothing raises or lowers effort from task difficulty.

### Classification: EXPERIMENT

- **Measurable hypothesis:** choosing effort from a task profile (files touched, ambiguity,
  failure streak, role) lowers CPS without lowering success compared with a fixed `high` effort.
- **Implementation risk:** a wrong low effort silently lowers success; top-level changes can break
  the cache; only some providers expose effort, so the policy must degrade to a no-op.
- **Evaluation requirement:** paired sessions at fixed vs adaptive effort under HO-40: success,
  CPS, tokens, latency, cache-read share; guardrail: success not worse than the TOST margin. Log
  the chosen effort and its reason per step.

---

## 6. Typed tool-result schemas

### What was verified

| Field | Value |
|---|---|
| Primary source | <https://modelcontextprotocol.io/specification/2026-07-28/server/tools> (the `latest` URL resolves to this revision) |
| Accessed | 2026-12-14 |
| Publication date | MCP specification revision **2026-07-28** |
| Version / commit | spec revision 2026-07-28 |
| License | MCP specification, published by the Model Context Protocol project (its repository terms apply; not re-verified here) |

### The exact mechanism

A tool definition may carry an optional **`outputSchema`** (JSON Schema; defaults to 2020-12 when no `$schema` is
present). A tool result may carry **`structuredContent`**, any JSON value that must conform to the
tool's `outputSchema` when one is declared. Servers **MUST** provide structured results that
conform; for backwards compatibility a tool returning structured content **SHOULD** also return the
serialized JSON in a `TextContent` block. The spec explicitly distinguishes `structuredContent`
(server-produced result data) from LLM "structured outputs" (schema-constrained generation).

### What it solves

Tool results stop being prose the harness has to parse: the client can validate, render, route and
persist them as data, and a mismatch is detectable instead of silently trusted.

### Tradeoffs and limitations

- Optional: servers that declare no schema get no validation.
- The backwards-compatibility text copy can double the tokens of a large result.
- Schema drift and versioning are the server's problem; a client that validates must decide what to
  do on a mismatch.
- Validation is only as good as the schema; a permissive `{}` proves nothing.

### Rally today

rally already carries typed results and reads MCP structured content: `rally-mcp` parses
`structuredContent` (`crates/rally-mcp/src/types.rs:231-253`) and stores `outputSchema`
(`types.rs:124-151`); `rally-mcp/src/naming.rs:124-161` uses the schema when shaping tool output;
`ToolResult` has a structured `output` value (`crates/rally-tools/src/tool.rs`). Two gaps remain:
the MCP client does **not** validate `structuredContent` against `outputSchema`
(`crates/rally-mcp/src/protocol.rs:1106` says so explicitly), and rally never sends output schemas
to the model (`crates/rally-core/src/runner.rs:2620-2625`, per the audit).

### Classification: EXISTING EQUIVALENT (partial)

The typed result path exists. The two gaps are small follow-up experiments, not new capability:

- **Measurable hypothesis:** validating MCP results against `outputSchema` and surfacing a typed
  error (with the raw text kept) reduces silent tool-result misinterpretation.
- **Implementation risk:** servers with broken schemas would start failing; the fallback must be
  explicit and logged, not a hard failure of the turn.
- **Evaluation requirement:** replay real MCP transcripts through the validator and count
  mismatches; a paired task run only if the mismatch rate is material. Advertising output schemas
  to the model is a separate question and should be measured before shipping (schema tokens are
  a per-request cost).

---

## UNKNOWN and limits

- **RTK as "Radix Tree KV":** not found in the GitHub searches; UNKNOWN whether such a project
  exists. The verified RTK is Rust Token Killer.
- **"Agency":** only `operand/agency` was verified; the intended project is UNKNOWN among several
  same-named repositories.
- **"Context Mode":** I verified `mksglu/context-mode`; other projects with the same name may
  exist and were not checked.
- **Beyond Plain MCP:** the study's paper was not linked from its repository; its venue and
  publication date are UNKNOWN.
- No web search was available this session; discovery relied on the GitHub search API and known
  primary documentation URLs. A name not found this way is marked UNKNOWN, not assumed absent.
- No benchmark was run for rally, and no number above is rally's.

## Summary

| # | Topic | Verified project | Rally today | Classification |
|---|---|---|---|---|
| 1 | RTK | rtk-ai/rtk (Rust Token Killer) | output bounds, no compression | EXPERIMENT |
| 2 | Context Mode | mksglu/context-mode | CodeMode + spill, no output index/search | EXPERIMENT |
| 3 | Agency | operand/agency (intended one UNKNOWN) | team/subagent orchestration | EXISTING EQUIVALENT |
| 4 | Beyond Plain MCP | abhishek085/mcp-decision-layer | CodeMode + HO-08/HO-09 plans | EXPERIMENT |
| 5 | Adaptive reasoning effort | Anthropic effort docs, OpenAI reasoning guide | effort variants, no adaptive policy | EXPERIMENT |
| 6 | Typed tool-result schemas | MCP spec 2026-07-28 | structured results stored/used, not validated or advertised | EXISTING EQUIVALENT (partial) |

---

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
