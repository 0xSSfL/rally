# Optimization workstreams

- Date: 2026-12-10
- Worktree: `wt/harness-optimization`, branch `feat/harness-optimization`
- Evidence base: [current-state-audit.md](current-state-audit.md), built from `notes/audit-core.md`,
  `notes/audit-orchestration.md`, `notes/research-a.md` and `notes/research-b.md`.
- This is a planning document. Every task below is **planned**; none is implemented.

## How to read this document

Forty tasks are grouped into ten workstreams. Every task has the same fields, and every task is one row
of the shared `HO-NN` numbering. Nothing here changes code.

**Classification** (what rally should do with the mechanism):

| Code | Meaning |
|---|---|
| **Adopt** | Implement the mechanism as discovered; it fixes a defect or is clearly right as-is |
| **Adapt** | Borrow the mechanism but change it for rally's constraints (data ownership, SQLite, multi-provider) |
| **Experiment** | Implement behind a flag and keep it only if the paired evaluation shows a win |
| **Defer** | Real idea, not worth the security/complexity cost now; revisit with stated preconditions |
| **Reject** | Not doing it |

**Priority:** P0 = correctness/context-blowout risk, do first; P1 = high value, next; P2 = worthwhile when
the dependencies are done; P3 = speculative, after evidence.

**Benchmark method** shorthand: all methods refer to the paired protocol defined by HO-40 and
[benchmark-and-evaluation.md](benchmark-and-evaluation.md). No task below claims a token-saving percentage
or a benchmark result. Every impact statement is a **hypothesis** to be measured. Numbers that appear in
research references belong to the cited project or paper, never to rally.

**Evidence convention:** `file:line` citations point into this worktree. Where a claim comes from a notes
file I name the section, e.g. `(audit-core §B4)`.

---

## Workstream 1 — Context budget

The context budget is where rally's per-request cost is decided: the token estimate sizes the output
limit, decides when to compact and when to precompute. The audit found the estimator exact only for
ASCII-ish prose and several places where the estimate describes a different request than the one sent.

### HO-01 · Provider-aware token estimation and calibration

| Field | Detail |
|---|---|
| Problem | `token_estimate` is `(UTF-16 units + 2) / 4` with no tokenizer and no script awareness, so CJK text (roughly one token per character in real tokenizers) is underestimated while ASCII prose is roughly right (audit-core §B4; `crates/rally-core/src/compaction.rs:250-257`). Media is a flat 1 500 tokens per image and 2 000 per PDF regardless of size (`compaction.rs:263-272`) while `read` accepts 20 MiB (`crates/rally-tools/src/tools/read.rs:17`). Every window decision (output limit, compaction due, precompute) depends on this number. |
| Existing implementation | `token_estimate` and `estimate_part` in `crates/rally-core/src/compaction.rs:250-274`; media constants at `:263-272`; measured anchors already exist in `estimate_prompt_view` (`compaction.rs:368-429`). No tokenizer crate is used. |
| Proposed change | Introduce a `TokenEstimator` seam with three layers: (1) a script-aware heuristic (per-script character weights, bytes fallback for unknown scripts); (2) optional provider tokenizers when a model's catalog entry declares one, offline by default and never fetched at request time; (3) calibration against measured anchors: when a response reports prompt tokens, record the estimated/measured ratio per `(provider, model)` in rally's kv and apply a clamped correction to later estimates. Media estimates become byte/dimension-derived and are clamped to the provider's declared input caps where the catalog knows them. Deterministic and identical on replay. |
| External research | Hermes Agent, usage-anchor compression: the provider's last prompt counts plus a rough estimate of appended messages. <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching> |
| Affected crates / files | `rally-core` (`compaction.rs`, `runner.rs`), `rally-ai` (model capabilities), `rally-config` (estimator settings), kv storage for calibration state |
| Expected benefit | Window decisions become conservative for non-Latin and media-heavy prompts, so fewer overflow rejections and fewer premature compactions; the output limit reflects what the provider will actually count. |
| Token and cost impact (hypothesis) | Fewer overflow-triggered compaction requests and fewer wasted continuation round-trips. Magnitude unmeasured; evaluated by HO-40. |
| Quality impact (hypothesis) | Fewer mid-turn context-overflow retries and fewer truncated answers; over-estimation could compact earlier than needed, which the calibration clamp bounds. |
| Complexity | L |
| Dependencies | none (HO-02 builds on it) |
| Risks | Tokenizer artifacts add binary weight and licensing questions; calibration can oscillate if the ratio is noisy (multimodal requests); a per-provider ratio can be poisoned by a single odd request; must stay deterministic for tests. |
| Acceptance criteria | Estimate error is reported on a fixed corpus (ASCII, CJK, emoji, code, mixed) for each script; CJK is never underestimated by more than the calibrated band; media estimates scale with input; no network access unless a tokenizer is configured; a stored ratio survives a restart. |
| Required tests | Unit tests for script weights and clamps in `rally-core`; property test that `estimate(a + b) ≈ estimate(a) + estimate(b)` within one token; golden tests against recorded provider usage fixtures; `cargo test -p rally-core`. |
| Benchmark method | Replay recorded sessions with known provider-reported prompt tokens, report the error distribution per model; then a paired A/B of overflow-compaction frequency and task success per HO-40. |
| Rollback | Config `context.estimator = "legacy" \| "calibrated"`, default `legacy` until the paired evaluation passes. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — borrow the usage-anchor idea; rally keeps an offline heuristic by default instead of trusting a network tokenizer. |

### HO-02 · Complete, single-source the request estimate

| Field | Detail |
|---|---|
| Problem | The estimate that sizes the output limit describes a different request than the one sent: it omits the model-family prompt and identity block (`compaction.rs:746-752` vs `prompt.rs:77-81`), the step-limit assistant message and any post-hook changes (`runner.rs:903-917` vs `:1722`); `estimate_tools` uses `DefinitionContext::default()` (`runner.rs:878-885`), so it counts `patch` even when the request swaps it for `edit`/`write`, counts the shell description without the resolved shell name, the subagent tool without the agent list and web search even when disabled. The test at `crates/rally-core/tests/compaction.rs:856-863` asserts exactly this divergence. The anchor also validates only the provider, not the model (`compaction.rs:368-373` vs the stricter `990-1007`). |
| Existing implementation | The request is already assembled in `Runner::request` (`runner.rs:888-921`); the estimate is built beside it from a parallel reconstruction. |
| Proposed change | Compute the estimate from the assembled request itself: use the same `definition_context(loaded)` and the same `prompt::system_parts` output (family prompt + identity included), add the step-limit message when it will be sent, and apply the estimate after `session.context` hooks if the step path allows it (otherwise record a documented margin and verify it with HO-37 telemetry). Tighten the anchor check to model/variant/agent like `measured_prompt`. Invert the divergence test to assert equality. |
| External research | none |
| Affected crates / files | `rally-core` (`runner.rs`, `compaction.rs`, `prompt.rs`), test `crates/rally-core/tests/compaction.rs` |
| Expected benefit | Output limits that match the real prompt; no more over- or under-reserving caused by counting the wrong tool set. |
| Token and cost impact (hypothesis) | Avoids one continuation round-trip per truncated response in the cases where the limit was too high, and avoids wasted room where it was too low. Qualitative until measured. |
| Quality impact (hypothesis) | Fewer `length` finishes and fewer premature stops. |
| Complexity | M |
| Dependencies | HO-01 (same files; do the estimator seam first) |
| Risks | Moving the estimate after hooks may couple `runner` to the plugin pipeline; if hooks can grow the request arbitrarily the margin must be conservative. |
| Acceptance criteria | For every scripted request in the test suite, `estimate == estimate(request_as_sent)` component by component (system, messages, tools); the old divergence test now asserts equality; a documented margin covers pre-hook differences. |
| Required tests | `crates/rally-core/tests/compaction.rs` (rewritten assertion), a test comparing estimate to the request for the patch/edit swap, the shell-name case, the disabled web search case and the subagent agent-list case; `cargo test -p rally-core`. |
| Benchmark method | Unit-level equality first; then paired tasks with long outputs to count `length` finishes and continuations per HO-40. |
| Rollback | Pure refactor behind the existing estimate function; revert the commit. |
| Priority | P1 |
| Status | planned |
| Classification | **Adopt** — this is a correctness fix aligning the estimate with the request that is actually sent. |

### HO-03 · One estimate per step, incremental history read

| Field | Detail |
|---|---|
| Problem | Up to three full prompt lowerings/estimates run per step (`runner.rs:916`; `compaction.rs:1350`, `1476`). The whole history window since the last compaction is read and decoded per step with no pagination (`history.rs:92-116`, called from `runner.rs:815`). `select` re-discovers instructions, agents, skills, MCP tools and the tool snapshot from scratch every step (`runner.rs:595-647`), calls `mcp.flush()` waiting up to 2 s for connecting servers (`runner.rs:605-606`), and rebuilds the CodeMode catalog by constructing a whole interpreter just to render signatures (`runner.rs:634` → `codemode.rs:229-240`). |
| Existing implementation | All of the above is the current per-step path; there is no memoisation (audit-core §A1). |
| Proposed change | (1) Compute `estimate_prompt` once per step and pass it to the output-limit, due and precompute checks. (2) Cache the decoded history window per session keyed by newest message sequence + active compaction checkpoint, invalidated on new rows. (3) Cache `select` within a turn keyed by instruction-source hashes; wait on MCP only when a server is actually `connecting`; build the CodeMode catalog from the snapshot without instantiating a runnable interpreter (or memoise by snapshot hash). |
| External research | none |
| Affected crates / files | `rally-core` (`runner.rs`, `compaction.rs`, `history.rs`, `codemode.rs`) |
| Expected benefit | Lower CPU/IO and latency per step; one source of truth for the estimate. |
| Token and cost impact (hypothesis) | None expected on tokens; the win is latency and fewer chances for the three estimates to disagree. |
| Quality impact (hypothesis) | Neutral if the caches are correct; a staleness bug would be a correctness regression, hence the invalidation tests. |
| Complexity | M |
| Dependencies | HO-02 |
| Risks | Cache invalidation bugs (new message, compaction, instruction change); memoising `select` may hide mid-turn MCP tool changes. |
| Acceptance criteria | Exactly one `estimate_prompt` invocation per step (instrumented counter); at most one history window decode per step; `select` runs once per step or is served from cache with an explicit invalidation key; MCP flush is skipped when no server is connecting. |
| Required tests | Instrumented unit tests for call counts; history invalidation tests; an MCP test with a slow server proving the step does not block when nothing is connecting; `cargo test -p rally-core`. |
| Benchmark method | A recorded-session replay timing step latency before/after with the same binary settings; report only measured latency, no claimed numbers until run. |
| Rollback | No flag is needed: the change only removes duplicate estimates of the same request (one assembly and one estimate per step). |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — keep rally's per-step snapshot semantics but memoise within a step. |

### HO-04 · Instruction-source size budgets

| Field | Detail |
|---|---|
| Problem | Instruction files are read whole with no size cap (`discovery.rs:54-67`); the skill listing includes every eligible skill's full description (`instructions.rs:291-320`); loaded skill content (`skill.rs:67-89`) and MCP server instructions have no budget either. All of it sits in the baseline of every request until a compaction supersedes it. The CodeMode catalog is the only instruction source with a budget (audit-core §B2; `catalog.rs:61-64`). |
| Existing implementation | CodeMode's 2 000-token summary budget and 1 000-token delta budget (`rally-codemode/src/catalog.rs:61-66`) are the existing precedent; other sources have none. |
| Proposed change | Add a per-source budget configuration (`instructions.budget.<source>`: chars or tokens, hard cap, truncation strategy). Truncation is deterministic, keeps head and tail, and appends an explicit marker naming the file and how to read the rest. The skill listing gets a per-description cap and a total budget; full descriptions stay reachable through the skill tool. Skill bodies get a cap plus their reference-file list. A truncation emits a visible event so the user knows what was cut. |
| External research | Claude Code skills: per-skill and combined post-compaction budgets (5 000 tokens per skill, 25 000 total, newest-first) <https://code.claude.com/docs/en/skills>; Hermes Agent's oversized-skill lint at ~24k chars <https://hermes-agent.nousresearch.com/docs/user-guide/features/skills> |
| Affected crates / files | `rally-core` (`discovery.rs`, `instructions.rs`), `rally-tools` (`skill.rs`), `rally-config` (`schema.rs`) |
| Expected benefit | Bounds the worst-case baseline: one huge AGENTS.md or a large skill index can no longer crowd out the task. |
| Token and cost impact (hypothesis) | Lower baseline input tokens when sources are large; no change for typical repositories. Magnitude to be measured with HO-37. |
| Quality impact (hypothesis) | Positive in the large-file case, negative if the cut removes a rule the model needed; the marker and on-demand read mitigate it. |
| Complexity | M |
| Dependencies | none |
| Risks | Cutting project rules silently; users may not notice the marker; budgets may need per-source tuning. |
| Acceptance criteria | Each source obeys its configured budget; the marker names the source and the omitted size; no source can exceed the hard cap; a default configuration leaves normal repositories unchanged. |
| Required tests | Unit tests per source with an oversized fixture; a test that the marker appears and the full content remains readable; `cargo test -p rally-core -p rally-tools`. |
| Benchmark method | Paired tasks on a repository with a deliberately large AGENTS.md and skill set, measuring prompt tokens and success per HO-40. |
| Rollback | Budgets default to the legacy behaviour (no cap) until the user opts in; per-source override. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — take the documented budget policy, not the specific external numbers. |

---

## Workstream 2 — Tool-output efficiency

Tool output is the fastest-growing part of a long session: every result is re-sent on every later step. The audit found several paths where a tool either has no byte cap or opts itself out of the generic one.

### HO-05 · Per-tool byte caps for grep and glob

| Field | Detail |
|---|---|
| Problem | `grep` and `glob` put a `truncated` key in their metadata (`grep.rs:176-178`; `glob.rs:122-124`), and the generic bound returns untouched any result that already has that key (`tool_output.rs:36-38`). Neither tool has a byte cap of its own: a grep result can reach ~100 × 2 KB ≈ 200 KB of match text (DERIVED, audit-core §C7), and glob paths are unbounded per entry. |
| Existing implementation | 100-result default limit, 2 000 UTF-16 units per match line and 100 submatches (`grep.rs:16,139`; `ripgrep.rs:15,177-187`; `glob.rs:110`), plus the generic 2 000 lines / 50 KiB bound that they bypass. |
| Proposed change | Give both tools their own byte budget (default 50 KiB, configurable) applied before returning, with a marker that states the bound and the full-output file. Set the truncation metadata **only when they actually bounded**. Route the full output through the existing `tool-output/` file mechanism (`tool_output.rs:13-31,207-245`) so nothing is lost, only paged. |
| External research | HarnessTax reports that capping tool outputs lowers cost in its ablations (the paper's own result, not rally's) <https://arxiv.org/abs/2612.05657> |
| Affected crates / files | `rally-tools` (`grep.rs`, `glob.rs`, `ripgrep.rs`, `tool_output.rs`) |
| Expected benefit | Worst-case tool output drops from ~200 KB to the configured bound, with the full result still addressable on disk. |
| Token and cost impact (hypothesis) | Lower accumulated context on large searches. Magnitude unmeasured. |
| Quality impact (hypothesis) | Neutral to positive if the marker tells the model where the rest is; negative if the model needed the omitted matches and does not follow the marker. |
| Complexity | S |
| Dependencies | none (HO-07 depends on it) |
| Risks | Truncating matches the task needed; mitigated by the saved full output and a clear marker. |
| Acceptance criteria | A synthetic search returning more than the bound yields ≤ bound + marker bytes; metadata reflects the real bound; the full output file exists and is readable; a small result is unchanged. |
| Required tests | Unit tests in `grep.rs`/`glob.rs` with a large fixture; a test that the saved file contains every match; `cargo test -p rally-tools`. |
| Benchmark method | Generate a tree with many matches, measure bytes returned with and without the cap, then a paired task eval to confirm success does not drop (HO-40). |
| Rollback | `tool_output.grep_max_bytes = 0` restores the legacy behaviour. |
| Priority | P0 |
| Status | planned |
| Classification | **Adopt** — the current contract lets a tool opt out of the only bound it has. |

### HO-06 · read output bounds

| Field | Detail |
|---|---|
| Problem | The 50 KiB cap applies to raw page text; `"{n}: "` line prefixes are added afterwards (`read.rs:501`), so the model-facing text exceeds the cap (DERIVED: up to ~6 bytes × 2 000 lines). Directory listings are paged by entry count only with no byte cap (`read.rs:255-271`). A file with one enormous line is read to EOF before the clamp (`read.rs:212-214,346-388`). The schema allows `limit: 0` while execute rejects it (`read.rs:893-895`), negative offsets work but are undocumented, and the description omits the 50 KiB cap (`read.rs:25`). |
| Existing implementation | 2 000 lines / 50 KiB per page, 2 000-char line clamp, 20 MiB media ingest, 256 KiB first chunk, tail behaviour past the end (`read.rs:15-22,113-116,179-191,317-339`). |
| Proposed change | Charge line prefixes to the page budget; byte-cap directory listings with the same bound; for a single over-long line, read only up to the clamp plus a small tail and return a marker with the byte offset to continue, instead of reading to EOF; align the schema (`minimum: 1`, or accept `0` as "header only"); document negative offsets; mention the 50 KiB cap in the description. |
| External research | none |
| Affected crates / files | `rally-tools` (`read.rs`, `schemas/read.json`) |
| Expected benefit | Read output is truly bounded, and directories cannot return unbounded text. |
| Token and cost impact (hypothesis) | Lower worst-case read tokens; no change for normal files. |
| Quality impact (hypothesis) | Slightly less context for pathological files; the continuation marker keeps them accessible. |
| Complexity | S |
| Dependencies | none |
| Risks | Behaviour change for scripts relying on `limit: 0`; the huge-line path must keep the continuation correct. |
| Acceptance criteria | For every path, `len(returned text) ≤ max_bytes + marker`; a 1 GiB single-line file returns without reading it all; directory listings respect the byte cap; schema and execute agree. |
| Required tests | Extend `read.rs:932-1616` unit tests with an oversized single-line file, a huge directory listing and a prefixed page; `cargo test -p rally-tools`. |
| Benchmark method | Unit byte measurements; paired tasks on a repository with large generated files (HO-40). |
| Rollback | Configurable cap with the legacy value as default until the release note ships. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — fix the existing tool, no external mechanism needed. |

### HO-07 · Bound semantics and nested CodeMode output

| Field | Detail |
|---|---|
| Problem | The generic bound skips any result that merely contains a `truncated` key (`tool_output.rs:36-38`), so a tool reporting `truncated: false` opts out. The marker is appended after the cut, so the final content can exceed `max_bytes` by the marker length (`tool_output.rs:57-115`). Nested CodeMode tool results are bounded only through the outer `execute` result (`codemode.rs:446`; `runner.rs:2234-2238`). Media data URIs expand ~4/3 and are never evicted except images, which have a separate budget (`prompt.rs:195-259`). |
| Existing implementation | `tool_output::truncate` (`tool_output.rs:36-115`), `LocalTools::run` application point (`runner.rs:2199-2200,2234-2238`), CodeMode execution (`rally-codemode/src/execute_tool.rs`, `rally-core/src/codemode.rs`). |
| Proposed change | Replace the presence check with an explicit `OutputBound` on `ToolResult` (`Unbounded` by default, `Bounded { by, full_output_path }`), so only a tool that actually bounded its output is exempt and the metadata records the bound. Reserve the marker inside the byte budget. Inside CodeMode, apply the same bound per nested call and keep a per-program aggregate cap. Extend the image budget to all inline media with oldest-first eviction and a configurable per-request cap. |
| External research | none |
| Affected crates / files | `rally-tools` (`tool.rs`, `tool_output.rs`), `rally-codemode` (`execute_tool.rs`), `rally-core` (`codemode.rs`, `runner.rs`, `prompt.rs`) |
| Expected benefit | One consistent contract: every tool result is either provably bounded or gets the generic bound. |
| Token and cost impact (hypothesis) | Lower worst case for nested output and media-heavy requests. |
| Quality impact (hypothesis) | Media eviction may remove an image the model still needs; the cap must be generous and the eviction visible. |
| Complexity | M |
| Dependencies | HO-05, HO-06 |
| Risks | Touching the `ToolResult` type ripples through every tool; media eviction could remove needed context. |
| Acceptance criteria | No result can exceed `max_bytes` including the marker unless it declares a bound; a nested call returning 10 MB is bounded inside the program; media over the cap is evicted oldest-first with an event. |
| Required tests | Type-level tests for `OutputBound`, nested CodeMode fixture with a huge nested result, media eviction test; full `cargo test -p rally-tools -p rally-codemode -p rally-core`. |
| Benchmark method | Fixture byte counts plus paired tasks with large tool outputs (HO-40). |
| Rollback | The new bound type is additive; keep the old presence check behind a config flag for one release. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — same idea as the generic bound, made explicit. |

### HO-08 · Deferred MCP/plugin tool disclosure

| Field | Detail |
|---|---|
| Problem | Every connected MCP server's tools are advertised each request (`runner.rs:717-726`) and their names are in the CodeMode catalog, so an MCP-heavy setup pays for all servers on every step. When `execute` is not advertised, CodeMode tools become direct (`registry.rs:182-188`), so deferral disappears entirely. There is no tool-search bridge. |
| Existing implementation | CodeMode already defers MCP tools behind `execute` when enabled (`runner.rs:717-726`; `machine.rs:59-61`; `mcp_resource.rs:39-41`), and the catalog has a 2 000-token budget (`catalog.rs:61-64`). The proposal must not duplicate that: it targets the direct case and adds a queryable bridge with a manifest. |
| Proposed change | An opt-in `tool_search` mode for MCP and plugin tools: bridge tools `tool_search(queries, limit)`, `tool_describe(names)`, `tool_call(calls)`; tiered manifest (names + descriptions within a budget → names only → one line per server); BM25 over name, server, description and parameter names; the bridge unwraps so permissions, hooks and guards run against the real tool. Core built-ins stay eager. Keep the catalog's existing namespace tree rather than inventing a second manifest where possible. |
| External research | Hermes Agent Tool Search <https://hermes-agent.nousresearch.com/docs/user-guide/features/tool-search>; Claude Code deferred MCP schemas <https://code.claude.com/docs/en/how-claude-code-works> |
| Affected crates / files | `rally-tools` (`registry.rs`, `tool.rs`), `rally-mcp`, `rally-core` (`runner.rs`), `rally-config` |
| Expected benefit | A much smaller tool array for MCP-heavy sessions in the direct-tool case. |
| Token and cost impact (hypothesis) | Lower per-request input tokens proportional to deferred schemas, offset by a lookup round-trip. HarnessTax's smaller-tool-set finding is supporting evidence from another project, not rally's result. |
| Quality impact (hypothesis) | Risk: models ignore hidden tools or write bad queries (Hermes documents both); the manifest tiers exist to mitigate the first. |
| Complexity | L |
| Dependencies | none (HO-09 can use it) |
| Risks | Extra round trips; cache invalidation when the toolset changes; a bad search query loses a tool the task needed. |
| Acceptance criteria | With N MCP servers, the request carries the bridge plus the manifest within its budget instead of every schema; a searched tool executes with its normal permission checks; disabling the feature restores the current behaviour exactly. |
| Required tests | Bridge unwrapping and permission tests against a fake MCP server; manifest tier tests at each budget; a scripted-provider test where the model searches then calls; `cargo test -p rally-tools -p rally-mcp -p rally-core`. |
| Benchmark method | A fixed MCP server set (for example five servers with a known tool count): prompt tokens per request and paired task success per HO-40. |
| Rollback | `tools.tool_search = false` by default; removing the flag restores the old path. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — the mechanism is proven elsewhere but the lookup cost and model behaviour must be measured on rally.

### HO-09 · Advertised tool-set minimization

| Field | Detail |
|---|---|
| Problem | Every direct tool is advertised to every agent unless a condition shrinks it. The direct-by-default schemas sum to ~16.4 KB if all were advertised at once (DERIVED, audit-core §C2), and most are irrelevant per task. Existing conditions cover only `patch` vs `edit`/`write`, disabled web search and lead-only subagent controls (`patch.rs:26-30,323-325`; `edit.rs:481-483`; `write.rs:60-62`; `websearch.rs:153`; `subagent_control.rs:111-113,220`). |
| Existing implementation | `Snapshot::snapshot` + `definitions(advertised)` (`registry.rs:171-203,245-265`) and the per-step registry build (`runner.rs:670-728`). |
| Proposed change | Per-agent tool presets in agent definitions (a small core set plus opt-ins), measured against real usage: use HO-37 telemetry to see which tools are actually called per task type, then default unused tools off. Keep permissions as the safety layer; this is a token change, not a security one. |
| External research | HarnessTax: calling a smaller tool set lowers cost in 10 of 12 comparisons (the paper's result) <https://arxiv.org/abs/2612.05657>; Pi's four-tool harness <https://github.com/earendil-works/pi> |
| Affected crates / files | `rally-tools` (`registry.rs`, `tool.rs`), `rally-config` (agent schema), `rally-core` (`runner.rs`) |
| Expected benefit | Smaller prefix on every request for agents that do not need the full catalog. |
| Token and cost impact (hypothesis) | Lower per-request input tokens; magnitude depends on the preset. |
| Quality impact (hypothesis) | None if the preset matches the task; negative if a needed tool is hidden. Measure success as well as cost. |
| Complexity | M |
| Dependencies | HO-37 (to know what is used), HO-08 (an alternative for rarely used tools) |
| Risks | Hiding a tool the agent needed and cannot discover; preset drift. |
| Acceptance criteria | A preset agent's advertised schema total is measurably smaller; the paired evaluation shows no success regression beyond the pre-declared margin; a user can override the preset. |
| Required tests | Snapshot tests per preset; a scripted-provider task solved with a preset; `cargo test -p rally-tools -p rally-core`. |
| Benchmark method | Paired tasks per agent role with the same model, comparing full vs preset tool sets on cost and success (HO-40). |
| Rollback | Presets are opt-in config; the default stays the full set. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — cost is likely to fall, but success must prove unchanged.

---

## Workstream 3 — Prompt caching

rally already has good cache discipline (stable source order, image cut, compaction reusing the prefix). What is missing is measurement and explicit policy for the cases where the cache is shared or broken.

### HO-10 · Cache accounting and hit-ratio metric

| Field | Detail |
|---|---|
| Problem | There is no cache-hit-rate metric beyond raw read/write tokens, and nothing logs the estimated vs measured prompt of a request (`runner.rs:916-918` keeps it local). Cache policy is sent only when the model or provider sets `cache.ttl` (`runner.rs:2613-2618`; `catalog/resolve.rs:150-154`). Without a ratio, no later cache decision can be evaluated. |
| Existing implementation | Cache read/write tokens are recorded from provider usage (`publisher.rs:210-222`) and priced (`usage.rs:55-68`); `provider_usage` already aggregates per provider/model/credential (`provider_usage.rs:246-352`). |
| Proposed change | Derive `cache_hit_ratio = cache_read / (cache_read + non_cached_input)` per request and aggregate it per session, provider, model and day. Show it in `rally usage --json` and the TUI `/usage` view, with estimated cache savings where prices are known. Log a debug line when the estimated/measured prompt ratio leaves a configured band. |
| External research | none (Hermes' usage-anchor idea is the nearest, already cited in HO-01) |
| Affected crates / files | `rally-core` (`usage.rs`, `publisher.rs`), `rally-storage` (`projector.rs`), `rally-tui` (`ui/usage_view.rs`), `rally` CLI (`commands/usage.rs`) |
| Expected benefit | Every cache-related task becomes measurable; users can see whether their setup actually hits the cache. |
| Token and cost impact (hypothesis) | No direct saving; it enables HO-11, HO-12 and the evaluation tasks. |
| Quality impact (hypothesis) | None. |
| Complexity | S/M |
| Dependencies | none |
| Risks | A ratio can mislead when providers report cache fields inconsistently (Bedrock is already UNKNOWN, audit-core §D2); display the raw fields alongside. |
| Acceptance criteria | The ratio appears for every request that reports cache tokens, aggregates correctly with empty buckets, and is absent (not zero) when the provider reports nothing. |
| Required tests | Unit tests over recorded usage fixtures including a zero-input request and a provider without cache fields; `cargo test -p rally-core -p rally-backend`. |
| Benchmark method | Not a benchmark: a data-correctness test against fixture totals. |
| Rollback | Display-only; revert the commit. |
| Priority | P1 |
| Status | planned |
| Classification | **Adopt** — pure observability over data that already exists.

### HO-11 · Subagent cache-key policy

| Field | Detail |
|---|---|
| Problem | A subagent shares its parent's `prompt_cache_key` (`runner.rs:927,947-948`), but the child's request differs (its own system prompt and brief), so sharing may help (fork/seed children) or hurt (fresh children) and nothing measures it. |
| Existing implementation | `request_cache` derives the key from the session id (own id, fork parent, or parent) (`runner.rs:924-949`). |
| Proposed change | Make the policy explicit and configurable: `subagent.cache_key = "parent" \| "own"` (default measured winner), with the rule that forked/seeded children keep the parent key and fresh children get their own. Record the chosen key on the request accounting event so a paired eval can compare. |
| External research | none |
| Affected crates / files | `rally-core` (`runner.rs`) |
| Expected benefit | Cache hits where the prefix is shared, no false sharing where it is not. |
| Token and cost impact (hypothesis) | Higher cache-read share for subagent-heavy sessions if the current sharing is wrong; could be neutral. Unmeasured. |
| Quality impact (hypothesis) | None expected. |
| Complexity | S |
| Dependencies | HO-10 |
| Risks | Provider cache-key semantics differ; a wrong key could lower hit rate temporarily. Behind a flag, no risk to users. |
| Acceptance criteria | The policy is visible in config and telemetry; the paired eval picks a default with a stated interval or keeps the current one. |
| Required tests | A test asserting the key for fresh, fork and seed children; `cargo test -p rally-core`. |
| Benchmark method | Paired runs of the same subagent-heavy task with each policy, comparing cache-read share and total cost (HO-40). |
| Rollback | Config flag; default remains the current behaviour until the eval says otherwise. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — no evidence yet which policy is better.

### HO-12 · Cache-compatible utility models and warming guard

| Field | Detail |
|---|---|
| Problem | Compaction reuses the session prefix only when the compaction model is the session model; a `compaction` agent with its own model gets a different cache (audit-core §B5 cost note; `compaction.rs:1-10,938-984`). Warming pings spend a full context request each interval (`warming.rs:362-395`; `generate.rs:125-158`) and stop only after a ping reads less cache than it writes (`warming.rs:386-391`); there is no upfront expected-value check and `"auto"` is 90 % of ttl or 4 min (`warming.rs:31-36`). |
| Existing implementation | `warming.rs` (opt-in, default 30 min duration, stops on a bad ping, never warms subagents at `:174-177,275-278`), compaction caching behaviour in `compaction.rs`. |
| Proposed change | (1) Utility-model caching rule: compaction and warming default to the session model unless a configured utility model is declared cache-compatible; the resolution is visible in telemetry (HO-34). (2) Warming guard: require a first-ping hit ratio above a threshold to continue, cap total warming spend per session, and surface it in usage as its own source. |
| External research | Amp system models for non-agent work <https://ampcode.com/docs/models-and-subagents> |
| Affected crates / files | `rally-core` (`warming.rs`, `compaction.rs`, `runner.rs`), `rally-config` |
| Expected benefit | Stop paying for cache writes that will not be read; keep the compaction prefix shared when it can be. |
| Token and cost impact (hypothesis) | Lower warming spend and lower compaction input cost when the cache is shared. Magnitude unmeasured. |
| Quality impact (hypothesis) | A cheaper compaction model could summarize worse; the rule defaults to the session model. |
| Complexity | M |
| Dependencies | HO-10, HO-34 |
| Risks | Warming exists to keep a cache alive for a user who will return; an aggressive guard could remove the benefit. Default off and measured. |
| Acceptance criteria | Warming stops when the measured hit ratio is below the threshold or the spend cap is reached; compaction uses a cache-compatible model by default; usage shows the warming source separately. |
| Required tests | `crates/rally-core/tests/warming.rs`, `warming_engine.rs` extended; a compaction test asserting the model choice; `cargo test -p rally-core`. |
| Benchmark method | Paired idle-gap sessions measuring cache-read share and cost with warming on/off and model choices (HO-40). |
| Rollback | Warming remains opt-in; the guard thresholds are config with the legacy behaviour available. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the mechanism exists; the policy and its measurement are what is added.

---

## Workstream 4 — Compaction, checkpoints and handoff

Compaction is where a long session is either continued faithfully or quietly loses the thread. rally already has a real compaction engine (triggers, sizing, background precompute, cache reuse). The audit found that the summary is free-form-ish, that what survives is implicit, and that there is no external handoff artifact.

### HO-13 · Deterministic tool-result pruning before summarization

| Field | Detail |
|---|---|
| Problem | Compaction goes straight to an LLM summary (with flattening only when the whole conversation does not fit); old tool results are summarized rather than pruned cheaply first (audit-core §B5; `compaction.rs:543-696,1065-1098`). There is no deterministic pruner. |
| Existing implementation | `flatten_and_drop_oldest` shortens exchanges oldest-first through five levels (`compaction.rs:64-72,543-696`); the generic tool-output bound keeps full output in `tool-output/` files (`tool_output.rs:13-31,207-245`). |
| Proposed change | A deterministic pre-pass before the summary request: replace oversized tool results older than the last K user turns (and not referenced by `metadata.keepID`) with a pruned result that keeps head and tail, cites the saved full-output path when it exists, and carries a marker. Tool-call/result pairing is preserved; the pruned text is measured in code points, like DeepSeek's pruner. The same pruned view feeds the flatten path. |
| External research | DeepSeek Harness compaction pruner <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md>; Hermes Agent compression phase 1 (prune old tool results) <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching> |
| Affected crates / files | `rally-core` (`compaction.rs`, maybe `lower.rs`) |
| Expected benefit | A smaller and less noisy summary request, and a better summary because the model spends its budget on conversation rather than on stale shell dumps. |
| Token and cost impact (hypothesis) | Lower summary-request input tokens and a smaller post-compaction context. Magnitude unmeasured. |
| Quality impact (hypothesis) | Better summary fidelity; a risk that a pruned tool result was the only copy of a fact (the file path mitigates it). |
| Complexity | M |
| Dependencies | none |
| Risks | Pruning something the task still needs; pairing must never break (providers reject orphaned tool results). |
| Acceptance criteria | Tool-call/result pairs are always intact; `keepID` messages are never pruned; the same input produces byte-identical pruned output; the summary request shrinks on a fixture with large tool dumps. |
| Required tests | Snapshot tests for the pruner, pairing tests with interleaved calls, a keepID test, an end-to-end compaction test in `crates/rally-core/tests/compaction.rs`; `cargo test -p rally-core`. |
| Benchmark method | Paired long-session tasks comparing summary quality (a rubric applied to the summary), post-compaction success and cost (HO-40). |
| Rollback | `compaction.prune_tool_results = false`. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — borrow the deterministic-prune-first order; rally's pruner cites its own saved output files. |

### HO-14 · Structured checkpoint schema with verbatim user messages

| Field | Detail |
|---|---|
| Problem | The summary is generated from a template, with a nudge retry when the reply does not fill it (`compaction.rs:1065-1098`); there is no fixed heading schema, no guaranteed verbatim user messages, no degraded flag and no update-in-place for later compactions (audit-core §B5). |
| Existing implementation | Summary prompt + template validation (`compaction.rs:1065-1098`), `filled_template_detection` test, summary turned into a `<conversation-checkpoint>` user message on lowering (`lower.rs:377-396`). |
| Proposed change | A fixed heading schema in a documented order (Goal, Pending asks, In progress, Next, Done, Decisions, Constraints, Exact identifiers, Unverified), a strict parser, and a `qualityDegraded` flag when headings are missing or content was omitted to fit. User messages are kept verbatim and cited by message number. A later compaction updates the previous checkpoint instead of regenerating from scratch. |
| External research | OpenClaw checkpoint compaction <https://docs.openclaw.ai/concepts/compaction>; Hermes phase 3–4 structured summary <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching> |
| Affected crates / files | `rally-core` (`compaction.rs`), prompt assets |
| Expected benefit | A predictable, testable summary that keeps exact identifiers and the user's own words. |
| Token and cost impact (hypothesis) | The checkpoint may be slightly larger than a free-form summary but should need fewer nudge retries; net effect unmeasured. |
| Quality impact (hypothesis) | Higher continuity across compaction, visible degradation instead of silent loss. |
| Complexity | M |
| Dependencies | none (HO-15 and HO-16 build on it) |
| Risks | A rigid schema could fit some conversations worse than free-form; the degraded flag must not become a routine excuse. |
| Acceptance criteria | Every summary parses into the schema or is flagged degraded; user messages appear verbatim; a second compaction updates the first checkpoint; the nudge retry rate is measured before/after. |
| Required tests | Parser tests for each heading and for malformed replies; a test that user text is byte-identical; an update-in-place test; `cargo test -p rally-core`. |
| Benchmark method | Paired long sessions scored on a continuation rubric (does the next turn repeat work, lose a constraint, or hallucinate a completed task) plus cost (HO-40). |
| Rollback | `compaction.checkpoint_schema = "legacy" \| "structured"`, default legacy until the eval. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — take the fixed-heading idea; rally keeps its own template validator and cache-aware request shape. |

### HO-15 · Compaction as a shadow-range event

| Field | Detail |
|---|---|
| Problem | History starts at the newest completed compaction the model can replay (`history.rs:66-88,119-151`), so old rows remain in the database, but there is no explicit record of the range a summary replaced, no lock that makes a crash detectable, and no recovery path that can show shadowed messages on demand (audit-core §B3, §B5). |
| Existing implementation | Compaction rows and checkpoint replay (`history.rs:66-151`), `CompactionStarted/Ended/Failed` events (`runner.rs:1094-1102`; `compaction.rs:1243-1277,1382-1388`). |
| Proposed change | Record `shadowed = {start_seq, end_seq, token_count, provider, model}` in the compaction row's metadata (no schema migration if metadata JSON suffices), plus a compaction lock row so a crash leaves a detectable orphaned start rather than a false end. Add an explicit recovery command/tool that reads shadowed messages on demand (never automatically re-injected). |
| External research | DeepSeek Harness compaction events and lock <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md>; OpenHands Condensation event <https://docs.openhands.dev/sdk/arch/condenser>; Pi summary entry <https://pi.dev/docs/latest/how-pi-works> |
| Affected crates / files | `rally-core` (`compaction.rs`, `history.rs`), `rally-storage` (metadata use; migration only if an index is needed) |
| Expected benefit | Compaction stays non-destructive and explainable: what the model no longer sees is recorded, recoverable and debuggable. |
| Token and cost impact (hypothesis) | None directly; it enables safer aggressive compaction because nothing is lost. |
| Quality impact (hypothesis) | Positive for debugging and for recovery after a bad summary. |
| Complexity | M |
| Dependencies | HO-14 |
| Risks | A lock must not wedge a session after a crash; the recovery path must not leak shadowed content into context automatically. |
| Acceptance criteria | Every compaction row names its shadowed range; an interrupted compaction is detected and recoverable; a shadowed message is retrievable explicitly and never appears in the normal request. |
| Required tests | Crash-simulation test (start without end), range-boundary tests at tool pairs, recovery test; `cargo test -p rally-core -p rally-storage`. |
| Benchmark method | Correctness tests only; no performance claim. |
| Rollback | Metadata is additive and the shadowed rows stay in rally.db; the compaction lock is unconditional (it only refuses a genuinely concurrent compaction and clears an orphan). |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the event/log idea, implemented in rally's existing SQLite model rather than a JSONL log. |

### HO-16 · Post-compaction reload contract

| Field | Detail |
|---|---|
| Problem | What survives a compaction is implicit. Nested-instruction dedupe scans all stored messages (`host.rs:103-125`), so a nested AGENTS.md may never be re-injected even though the synthetic message is no longer in the window; loaded skill bodies are gone after compaction and not re-attached; there is no documented list of what is reloaded, re-attached with a budget, or deliberately dropped (audit-core §B2, §C8). |
| Existing implementation | Instruction baseline is recomputed into the system prompt each request (`runner.rs:816-817,895-900`), so disk-backed instructions already reload; skill content is a user message (`lower.rs:345-361`); the image budget exists (`prompt.rs:195-259`). |
| Proposed change | Define and implement a reload table. **Reload from disk:** baseline instructions, path-scoped rules on demand, git status snapshot, the handoff artifact (HO-17), memory root files (HO-21). **Re-attach with a budget:** the most recent invocation of each skill (the skill-specific policy and caps are HO-26), the last few user messages verbatim, recent files read or edited (up to five by recency). **Deliberately drop:** old tool outputs, reasoning, superseded instruction updates. Emit a `CompactionReloaded` event listing restored and dropped items, shown in the TUI. Fix the nested-instruction dedupe to consider only the current model window. |
| External research | Claude Code context window and post-compaction reload <https://code.claude.com/docs/en/context-window>; Hermes `tail_mode: lean` <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching> |
| Affected crates / files | `rally-core` (`compaction.rs`, `runner.rs`, `host.rs`, `instructions.rs`), `rally-tools` (`skill.rs`), `rally-tui` (event display) |
| Expected benefit | A session after compaction behaves like the same session, not a stranger with a summary. |
| Token and cost impact (hypothesis) | Re-attaching costs tokens (bounded by the budgets); it should save turns that would otherwise repeat work. Net effect measured. |
| Quality impact (hypothesis) | The largest quality lever in this workstream. |
| Complexity | L |
| Dependencies | HO-14 |
| Risks | Re-attachment can re-fill the window (the thrash Claude Code documents); budgets must be enforced and the reload must not repeat on every step. |
| Acceptance criteria | After compaction, the documented items are present, the dropped items absent, and the event lists both; the total re-attached budget is respected; nested AGENTS.md is re-injected when it left the window. |
| Required tests | Compaction round-trip tests in `crates/rally-core/tests/compaction*.rs`, a skill re-attach test, a nested-instruction test crossing a compaction, `cargo test -p rally-core`. |
| Benchmark method | Paired long sessions with a mid-task compaction; score whether the task continues without repeated work and compare cost (HO-40). |
| Rollback | `compaction.reload_contract = false` restores today's behaviour. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — the explicit reload table, sized for rally's own sources. |

### HO-17 · Durable handoff artifacts across context windows

| Field | Detail |
|---|---|
| Problem | Continuity across context windows relies on the summary. rally keeps no external working-set artifact (progress log, structured task list with pass flags, decision log) that the next window reads first. Session export/import moves a whole session (`context.md:255-261`) but is not a working handoff. The team worktree already gets `.rally/team.md` (`context.md:217-229`), which is team-scoped, not a compaction handoff. |
| Existing implementation | Session export/import, compaction summaries, `.rally/team.md` for task worktrees. |
| Proposed change | A rally-owned handoff file per task/session (in the worktree under `.rally/` or in rally's data dir), updated through a small tool or at turn end: current objective, progress log, task list with statuses (JSON, so the model is less likely to rewrite it), decisions, next step, open questions. Re-injected by HO-16 and on resume. Completed items are committed with `rally-git`. The database remains authoritative: every handoff write is an event, and the file is a derived artifact. |
| External research | Anthropic, effective harnesses for long-running agents (progress file + feature list + git log) <https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents>; OpenAI harness engineering (docs as system of record) <https://openai.com/index/harness-engineering/> |
| Affected crates / files | `rally-core` (new module), `rally-tools` (handoff tool), `rally-git`, `rally-storage` |
| Expected benefit | A new context window starts from an accurate, structured state instead of a lossy summary. |
| Token and cost impact (hypothesis) | A small fixed cost per turn and per reload; saves whole repeated turns. Net measured. |
| Quality impact (hypothesis) | Fewer "declared done too early" and repeated-work failures, the exact failure modes Anthropic documents. |
| Complexity | M |
| Dependencies | HO-16 |
| Risks | A stale or wrong handoff is worse than none; the model must not mark unverified work done (structured statuses help). |
| Acceptance criteria | The handoff is written after each turn, reloaded after compaction and on resume, and its contents match the session's real state in a scripted multi-window test. |
| Required tests | Multi-window simulation test, resume test, a test that the model cannot mark a task done without a verification field; `cargo test -p rally-core`. |
| Benchmark method | Long tasks forced across several compactions, scored on completion and repeated-work rate (HO-40). |
| Rollback | `handoff.enabled = false`. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the artifact pattern, stored in rally's own directories and event-sourced. |

### HO-18 · Precompute cost guard and summary-window check

| Field | Detail |
|---|---|
| Problem | Background summaries are billed as they arrive even if never used (`compaction.rs:923-936,1497-1513`), and precompute starts within 60k tokens of the ceiling when the cache has 30 s to live (`compaction.rs:77-90,1479-1523`). Separately, a summary model with a smaller window than the main model can drop middle turns without a summary (Hermes documents exactly this failure); whether rally checks it is **UNKNOWN** (audit-core §H). |
| Existing implementation | Precompute conditions (`compaction.rs:77-90,1448-1567`), one held summary per session, give-up after 2 failures (`compaction.rs:89-90`). |
| Proposed change | (1) Start precompute only when the session is likely to continue (recent activity, pending tool work) and the held summary is likely to be used; otherwise skip and account the decision. (2) Before a summary request, require the summary model's context window ≥ the main model's; if not, shrink the summarized range to fit and record why. (3) Attribute precompute usage to a separate `precompute` source visible in usage (ties to HO-38). |
| External research | Hermes context-compression limitations <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching> |
| Affected crates / files | `rally-core` (`compaction.rs`, `runner.rs`) |
| Expected benefit | Stop paying for summaries that are discarded; never summarize with a model that cannot hold the input. |
| Token and cost impact (hypothesis) | Lower wasted compaction spend. Magnitude depends on the discard rate, which HO-10/HO-37 make measurable. |
| Quality impact (hypothesis) | Prevents a silent lossy summary; no downside when the guard passes. |
| Complexity | S/M |
| Dependencies | HO-13 |
| Risks | A too-conservative guard removes the latency benefit of precompute; the threshold must be measured. |
| Acceptance criteria | A held summary that is never used is not produced under the guard's conditions; a small summary model triggers range shrinking with a recorded reason. |
| Required tests | `crates/rally-core/tests/compaction_background.rs` extended with a discard scenario and a small-window model; `cargo test -p rally-core`. |
| Benchmark method | Count discarded held summaries and their cost across a recorded-session replay; paired long-session latency/cost (HO-40). |
| Rollback | `compaction.precompute = "legacy" \| "guarded"`. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — guard the existing mechanism rather than remove it. |

---

## Workstream 5 — Repository intelligence

rally already has git tooling and a read tool; what it lacks is a cheap structural view of the repository that the model can navigate by. Both tasks are experiments: the map costs tokens on every request, so it must prove it saves more than it spends.

### HO-19 · Symbol map with graph ranking under a token budget

| Field | Detail |
|---|---|
| Problem | The model learns repository structure by reading files. There is no symbol index or repository map, so exploration is serial and expensive. `rally-git` provides git helpers but no structural index. |
| Existing implementation | none (`rally-git` covers git operations only). |
| Proposed change | Build a symbol graph: nodes are files, edges are references; extract definitions and signatures (Rust first with `syn`; other languages via tree-sitter only if a grammar is added). Rank by reference frequency (a graph-ranking pass), cut to a configurable token budget (default small; expand when no files are in context, as Aider does). Expose it as an optional instruction source (`repo_map`) with a budget, cached by git HEAD + working-tree hash and updated incrementally. Respect `.gitignore` and a size cap. |
| External research | Aider repository map <https://aider.chat/docs/repomap.html> and <https://aider.chat/2023/10/22/repomap.html> |
| Affected crates / files | `rally-core` (new module) or `rally-git`, `rally-config`, `rally-tools` |
| Expected benefit | Fewer exploratory reads; the model sees the API surface in one place. |
| Token and cost impact (hypothesis) | Costs N tokens per request; should save more than N in reads on exploration-heavy tasks. Unproven; that is why it is an experiment. |
| Quality impact (hypothesis) | Better navigation on large repositories; neutral on small ones (the budget can be zero). |
| Complexity | L |
| Dependencies | none (HO-20 builds on it) |
| Risks | The ranking may favour central symbols and omit the leaf the task needs; the map can crowd out the task; Rust-only coverage initially. |
| Acceptance criteria | On a large repository the map fits its budget, includes the definitions of a requested module, and updates after an edit without a full rebuild; a paired evaluation decides whether it ships. |
| Required tests | Symbol extraction fixtures per language, ranking determinism, budget-cut tests, incremental invalidation; `cargo test -p rally-core` (or the owning crate). |
| Benchmark method | Paired tasks on a large repository with the map on/off, measuring reads, prompt tokens and success (HO-40). |
| Rollback | `repo_map.enabled = false` by default. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — structural maps are promising but the token trade-off is task-dependent. |

### HO-20 · Map-driven file request loop

| Field | Detail |
|---|---|
| Problem | A map is only useful if the model can act on it. rally's read tool can open any path, but there is no explicit distinction between read-only context files and editable files, and no guidance that turns the map into follow-up reads. |
| Existing implementation | `read` (`rally-tools/src/tools/read.rs`); the TUI has file-context concepts (`context.md:54-65`). |
| Proposed change | After HO-19, add a prompt section that teaches the model to use the map and a lightweight `context_files` concept: files requested from the map are attached read-only with a budget, separate from files the agent may edit. |
| External research | Aider "map as navigation affordance" <https://aider.chat/2023/10/22/repomap.html> |
| Affected crates / files | `rally-core` (`runner.rs`, prompt assets), `rally-tools` (`read.rs`) |
| Expected benefit | Turns the map into fewer, more targeted reads. |
| Token and cost impact (hypothesis) | Small; the map already carries the paths. |
| Quality impact (hypothesis) | Better file selection on large repositories. |
| Complexity | S/M |
| Dependencies | HO-19 |
| Risks | More context requested than needed; needs a budget per turn. |
| Acceptance criteria | A scripted task shows the model requesting a map path and the file arriving read-only within budget. |
| Required tests | A scripted-provider test for the request loop; budget tests; `cargo test -p rally-core`. |
| Benchmark method | Same paired setup as HO-19, comparing map-only vs map+request loop (HO-40). |
| Rollback | Prompt/feature flag. |
| Priority | P3 |
| Status | planned |
| Classification | **Experiment** — only worth it if HO-19 ships. |

---

## Workstream 6 — Persistent memory and Obsidian options

Hard rules for this whole workstream:

- **The database stays authoritative** for live sessions, teams and runtime. Memory notes are derived artifacts; every memory write is also an event in rally's DB.
- **Never automatic access to personal or creative vaults.** rally does not discover vaults in `$HOME`, does not read a vault root by default, and only touches a path that is explicitly configured per project, inside a declared subdirectory, with a path jail.
- Obsidian is an external file store owned by the user; rally treats it as untrusted input and never writes without human approval.

### Options evaluated

| Option | What it would be | Tasks | Security implications | Sync implications | Conflict implications | Verdict |
|---|---|---|---|---|---|---|
| 1. Read-only, project-scoped retrieval | Configure an explicit vault subdirectory per project; search/read Markdown through tools | HO-22 | Read exposure of secrets in notes; path traversal/symlink escape; untrusted note content is prompt-injection material | Reads whatever the sync client last wrote (possibly partial or stale) | None (no writes) | **Experiment** |
| 2. Opt-in import | A user-invoked copy of selected notes into rally memory with provenance | HO-23 | Copies secrets and hostile text into rally's store; must scan and show a preview | One-shot snapshot, no watcher | Divergence from the source is tracked by hash, not resolved | **Adapt** |
| 3. rally-owned memory, Obsidian as export | Memory lives in rally's own directory; approved notes can be exported | HO-21 + HO-24 | Memory is rally-owned; export is the only write path and is jailed | Export is one-shot; the sync client may then propagate it | rally's copy is authoritative; the exported note records its origin hash | **Adapt** |
| 4. Human-approved export back | Per-file diff approval before writing into the vault | HO-24 | Write jail, symlink refusal, overwrite requires a diff | One-shot write | Refuses to overwrite a note edited since export unless re-approved | **Adapt** |
| 5. Controlled bidirectional bridge | Watchers and two-way sync between rally memory and a vault folder | HO-25 | Largest surface: continuous file access plus writes | Continuous; must survive partial sync states | Deletes/renames propagate; conflict markers and a lock are mandatory | **Defer** (owner approval required) |

### HO-21 · rally-owned memory store

| Field | Detail |
|---|---|
| Problem | There is no persistent memory across sessions beyond files and instruction discovery. No memory tool exists (`crates/rally-tools/src/tools/` has no `memory.rs`; verified). Every session starts from disk state and the model re-learns the same facts. |
| Existing implementation | none. Instruction discovery (`discovery.rs`) reads AGENTS.md/CLAUDE.md and configured entries, the closest existing mechanism, but it is static text, not agent-maintained memory. |
| Proposed change | A memory directory under `~/.local/share/rally/memory/` with global and project scopes, a Markdown tree with `MEMORY.md` indexes: root files are injected into the baseline under a hard token budget, deeper files are read on demand through `memory_read`/`memory_search`. Writes go through a `memory` tool (add, patch by substring, remove; no read action because content is injected) with a hard character budget that errors and lists current entries instead of silently evicting. Every entry is scanned for prompt-injection/exfiltration patterns and invisible Unicode before acceptance. Optional git history of the memory tree. The snapshot is frozen for the session to preserve caching; a write is announced in the next user message and takes effect next session or after compaction. Per-agent profile scoping. |
| External research | Letta MemFS <https://docs.letta.com/concepts/memfs>; Hermes Agent memory <https://hermes-agent.nousresearch.com/docs/user-guide/features/memory> |
| Affected crates / files | `rally-core` (new memory module), `rally-tools` (`memory.rs`), `rally-config`, `rally-storage` |
| Expected benefit | Durable facts and user preferences survive sessions without a vector database or an external service. |
| Token and cost impact (hypothesis) | A small fixed cost per request (the root files); saves repeated discovery and user restatement. Net measured. |
| Quality impact (hypothesis) | Better long-run continuity; risk of stale or wrong memory. The frozen snapshot and the error-on-overflow policy make it visible rather than silent. |
| Complexity | L |
| Dependencies | none (HO-23/24 build on it) |
| Risks | Memory poisoning from untrusted content; stale entries; prompt budget creep; privacy (memory derived from sessions). All entries are rally-owned and scannable. |
| Acceptance criteria | Root files are injected within the budget; an over-budget write fails with a listing; a poisoned entry is rejected; a memory written in session A is visible in session B and not mid-session; the DB records every write. |
| Required tests | Budget tests, injection-scanner tests (including invisible Unicode), scope tests (global vs project), restart persistence; `cargo test -p rally-core -p rally-tools`. |
| Benchmark method | Paired multi-session tasks with and without memory, scored on repeated mistakes and user restatements (HO-40). |
| Rollback | `memory.enabled = false` by default; the store is inert without the tool. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — borrow the bounded-files-plus-index design; rally owns the store and keeps the DB authoritative. |

### HO-22 · Read-only project-scoped Obsidian retrieval

| Field | Detail |
|---|---|
| Problem | Users keep project knowledge in Obsidian, but rally has no retrieval from it. Any access to a vault is a privacy and security boundary, and automatic access to personal or creative vaults is unacceptable. |
| Existing implementation | none (verified: no Obsidian or vault code in `crates/`). The instruction-entry mechanism (`discovery.rs:124-148`) can read arbitrary files but has no vault concept, no jail and no write protection. |
| Proposed change | Per-project config `memory.obsidian.sources[]`, each with an explicit absolute path, a required subdirectory scope and read-only mode. No vault auto-discovery; a vault root is refused unless the user passes an explicit confirmation flag, and personal/creative vaults are refused outright by policy. Canonicalize and jail every path (refuse symlinks that escape), ignore `.obsidian/` and hidden files, cap file size. Retrieval through `notes_search` (BM25 over Markdown) and `notes_read`; an index cached under rally's cache dir keyed by path+mtime. Never auto-attached to context: only via an explicit tool call or a configured instruction entry. A settings screen lists exactly which paths are exposed. Retrieval is progressive: the cheap index (path, title, frontmatter, headings) is returned first and note bodies load only on demand under an explicit per-task token budget; an over-budget request is refused with the remaining budget named, never silently truncated. The index is project-scoped and shared read-only by authorized agents in the same project generation; an agent without that scope cannot see it. Everything is headless: no Obsidian GUI is required for indexing, retrieval or memory work, and the GUI can never block them. |
| External research | none for Obsidian specifically; the index pattern follows Letta MemFS <https://docs.letta.com/concepts/memfs> |
| Affected crates / files | `rally-core` (retrieval module), `rally-tools` (`notes.rs`), `rally-config` |
| Expected benefit | Project knowledge is available when configured, without copying it. |
| Token and cost impact (hypothesis) | Only on demand (tool calls), so no baseline cost. |
| Quality impact (hypothesis) | Better answers grounded in the project's own notes. |
| Complexity | M |
| Dependencies | HO-21 (shares the memory/retrieval surface); HO-41 (the vault schema and project mapping) |
| Risks | Exposing sensitive notes; symlink escape; prompt injection from note content; stale reads from a sync client; reading a whole vault by mistake. |
| Acceptance criteria | A path outside the configured scope is refused even through `..` or a symlink; no write API exists; nothing is read unless the user configured it; hidden and `.obsidian` files are skipped; a file larger than the cap is refused with a message; index-first retrieval stays within the declared budget; a subagent without the project scope cannot see the index. |
| Required tests | Path-jail tests (traversal, symlink, absolute), config-scope tests, search/read tests over a fixture vault; `cargo test -p rally-core -p rally-tools`. |
| Benchmark method | Paired project tasks with and without the configured notes, scored for grounding and correctness (HO-40; the memory evaluation in [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §4.4). |
| Rollback | Remove the config block; no state outside the cache. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — the value is user-dependent and the security surface must be validated in use. |

### HO-23 · Opt-in one-way import from Obsidian

| Field | Detail |
|---|---|
| Problem | Retrieval may not be enough when the user wants selected notes available offline inside rally's memory, but any automatic copy from a vault is unacceptable. |
| Existing implementation | none. |
| Proposed change | An explicit command `rally memory import --from <configured path> --to <scope>` that copies selected notes into rally memory with provenance frontmatter (source path, content hash, imported at). No watcher, no ongoing sync; re-import dedupes by hash. Only paths already allowed by HO-22's jail; a preview with file count and names is shown and confirmed. Imported content is scanned like any memory entry. Provenance also records the source mtime and the observation time so freshness can be reported: a re-import whose hash is unchanged is a no-op, and an unchanged source is displayed as stale after its age. The import never writes to the vault. |
| External research | none |
| Affected crates / files | `rally` CLI (`commands/`), `rally-core` (memory module), `rally-tools` (`memory.rs`) |
| Expected benefit | Project knowledge is available even when the vault is not mounted. |
| Token and cost impact (hypothesis) | Same as HO-21's memory budget; no extra baseline. |
| Quality impact (hypothesis) | Positive if the import is curated; negative if stale. |
| Complexity | S/M |
| Dependencies | HO-21, HO-22, HO-41 |
| Risks | Copying secrets; divergence from the source. |
| Acceptance criteria | Only explicitly selected files are copied; the secrets scan runs; provenance records the hash; nothing is ever written back to the vault. |
| Required tests | Import tests over a fixture vault, hash-dedupe test, refusal outside the jail; `cargo test -p rally-core`. |
| Benchmark method | Paired tasks comparing retrieval-only vs imported memory (HO-40). |
| Rollback | Delete the imported entries; the vault was never touched. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — snapshot import, not sync. |

### HO-24 · Human-approved export to Obsidian

| Field | Detail |
|---|---|
| Problem | rally produces summaries and notes the user may want in Obsidian, but automatic writes into a vault are unacceptable. |
| Existing implementation | none. |
| Proposed change | `rally memory export --to <configured path>` (or a TUI action) renders a per-file diff, requires explicit approval for each file, writes atomically (temp + rename) only inside the configured project subdirectory, never overwrites without showing the diff, keeps a backup of the overwritten file in rally's data dir, and records the export in the DB. Frontmatter records origin (session id, timestamp, content hash). No watcher, no automatic export. The whole review workflow is CLI-first and headless: diff, approval and write all work in the terminal, and an Obsidian interface may display the same diff but cannot grant approval. Write-back beyond this one-way export is a separate architectural decision (D13, HO-46) and is not enabled by HO-24. |
| External research | none |
| Affected crates / files | `rally` CLI, `rally-tui` (dialog), `rally-core` (memory/export), `rally-storage` |
| Expected benefit | The user gets notes where they want them without giving rally standing write access. |
| Token and cost impact (hypothesis) | None on model tokens. |
| Quality impact (hypothesis) | Depends on the exported note's quality; the approval step is the guarantee. |
| Complexity | M |
| Dependencies | HO-21, HO-22; HO-46 for any write-back beyond the one-way export |
| Risks | Overwriting a user-edited note; writing outside the jail; leaking session content into a vault. |
| Acceptance criteria | A write happens only after a per-file approval of a shown diff; a changed target requires re-approval; a path outside the jail is refused; the DB records the export. |
| Required tests | Diff/approval tests, overwrite-refusal test, jail tests, backup test; `cargo test -p rally-core -p rally`. |
| Benchmark method | Not a benchmark: a scripted end-to-end test plus a usability check. |
| Rollback | Remove the command; the vault is only written on explicit approval. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — export is the write path, and it is human-gated. |

### HO-25 · Controlled bidirectional bridge

| Field | Detail |
|---|---|
| Problem | A continuous two-way sync between rally memory and an Obsidian folder would remove manual steps, but it multiplies the security, sync and conflict surface. |
| Existing implementation | none. |
| Proposed change | Only if the one-way options prove insufficient: a watcher plus a lock file, an operation log, conflict markers, a dry-run mode and no deletion propagation. Only a dedicated project subfolder, never a personal or creative vault, and only with explicit owner approval. It syncs memory notes only, never sessions, teams or runtime state. Any bridge requires an explicit change to rally's data-ownership policy, owner approval, and is revocable. A reviewed write-back without a bridge is HO-46 and is a separate decision. |
| External research | none |
| Affected crates / files | `rally-core` (bridge module), `rally-tools`, `rally-config` |
| Expected benefit | Removes manual import/export steps. |
| Token and cost impact (hypothesis) | None on tokens; adds file IO. |
| Quality impact (hypothesis) | Convenience at the cost of a large correctness risk. |
| Complexity | XL |
| Dependencies | HO-22, HO-23, HO-24 |
| Risks | Silent data loss from delete/rename propagation, sync-client partial states, conflicts between Obsidian edits and rally writes, and a persistent read/write handle into the user's vault. |
| Acceptance criteria | If ever built: a conflict is never auto-resolved by deletion; a dry run shows every planned operation; the owner approves the folder once and can revoke it; the bridge refuses to run without a lock. |
| Required tests | Two-way conflict simulations, partial-file tests, lock tests, dry-run tests. |
| Benchmark method | None until the decision to build exists. |
| Rollback | The bridge is off by default and the operation log allows reversing its writes. |
| Priority | P3 |
| Status | planned |
| Classification | **Defer** — the one-way options cover the need; revisit only with owner approval and a dedicated folder. |

### Phase 4 amendment (2026-12-11): Obsidian knowledge architecture and rally-in-Obsidian

These tasks are numbered after HO-40 so no existing id changes. They add to HO-21–HO-25; they do
not replace them. The approved D1 direction still holds: explicit opt-in, project-scoped,
read-only initially, rally owns operational data, no automatic access to personal or creative
vaults, and writes only through a separately authorized review workflow. The memory bridge must
work without any Obsidian GUI; the GUI never blocks core memory work.

### HO-41 · Work-vault knowledge schema, project mapping and validation (4A)

| Field | Detail |
|---|---|
| Problem | The Work vault is organised by hand (AGENTS.md, REPOS.md, project indexes, docs/wiki, decisions, work logs, templates, validation scripts). rally has no schema, no validator and no project mapping, so retrieval cannot be scoped or trusted, and a note's provenance and freshness are unknown. |
| Existing implementation | none in rally (no vault concept in config or code). The vault structure exists outside rally; its exact layout is UNKNOWN from this repository. |
| Proposed change | Phase 4 sub-phase 4A. Define, in this plan and the vault, a schema document that maps onto the existing structure instead of replacing it: structured note properties (project, type, status, source, created/updated, tags), a validator script run over a fixture vault in CI and over the real vault on demand, note templates, project indexes, and a mapping from a rally project to one vault subdirectory. Add a read-only knowledge dashboard spec (a projection, not a store). Keep provenance (source path, hash, observed at) and a freshness field on every derived entry. Reusable skills/templates for note creation live in the vault, not in rally's prompt. No private vault content, credentials or machine paths enter this repository; examples are synthetic fixtures. |
| External research | OpenAI Codex AGENTS.md as a table of contents ([notes/research-a.md](notes/research-a.md) §2.1); Letta MemFS directory indexes ([notes/research-a.md](notes/research-a.md) §5.1); myPKA's JSON concept schema and validators ([notes/research-c-obsidian.md](notes/research-c-obsidian.md) §2.3). |
| Affected crates / files | `rally-core` (`discovery.rs`, memory module), `rally-config` (schema only), `rally-storage` (index), docs under `plan/harness-optimization/`, the external Work vault (user-owned). |
| Expected benefit | Retrieval has a stable, validated shape; project scoping and freshness become checkable; the vault keeps working for humans and other tools. |
| Token and cost impact (hypothesis) | None directly; a smaller index and less redundant context is the hoped-for effect, measured by HO-43. |
| Quality impact (hypothesis) | Higher trust in retrieved notes and fewer stale or wrong-project hits. |
| Complexity | M |
| Dependencies | D1, D14; HO-21/HO-22 for the retrieval surface |
| Risks | Vault leakage (RSK-03), stale knowledge (RSK-31), schema drift, reorganising a user's vault by accident. |
| Acceptance criteria | The validator passes on a fixture vault and reports errors with file and line; no file in the real vault is moved, renamed or deleted; a project maps to exactly one configured subdirectory; no vault content or machine path is committed to the rally repository. |
| Required tests | Validator unit tests on a fixture vault (good and bad notes); a mapping test; a repository scan that the fixture contains no real path or secret; `cargo test -p rally-core -p rally-config`. |
| Benchmark method | Not a benchmark: schema validation on a fixture vault. Retrieval value is HO-43. |
| Rollback | Delete the schema, templates and validator; the vault was never modified by rally. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the idea is right, but it must map onto the existing vault and never replace it. |

### HO-42 · Knowledge consolidation, review and read-only dashboard (4A)

| Field | Detail |
|---|---|
| Problem | As projects accumulate notes, duplicates, superseded decisions and stale pages multiply. There is no review loop and no read-only view of what rally knows and how fresh it is. |
| Existing implementation | none. HO-41 defines the schema; HO-22 retrieves. |
| Proposed change | Phase 4 sub-phase 4A (tail). A consolidation pass proposes merges, splits, retirement or re-linking as a diff for human review; it never rewrites the vault automatically. A read-only dashboard (Factory-Board style projection over rally's index) shows per project: note counts, stale entries, duplicates, last import, and retrieval usage. The review is human-gated and headless (CLI/TUI), and an Obsidian view may only display it. |
| External research | Letta "dreaming" background consolidation ([notes/research-a.md](notes/research-a.md) §5.3); Codex doc-gardening ([notes/research-a.md](notes/research-a.md) §2.1). |
| Affected crates / files | `rally-core` (memory module), `rally-storage` (projection), `rally-tui`/`rally` (dashboard command). |
| Expected benefit | Knowledge stays coherent and trustworthy as it grows; the user can see what is stale before trusting it. |
| Token and cost impact (hypothesis) | A small periodic summary cost only when the review runs; no baseline cost. |
| Quality impact (hypothesis) | Fewer stale or contradictory notes retrieved; the human remains the editor. |
| Complexity | M |
| Dependencies | HO-41, HO-22 |
| Risks | Consolidation proposes a wrong merge; dashboard becomes a second source of truth (it must not). |
| Acceptance criteria | Every proposed change is a diff with a reason; nothing is applied without approval; the dashboard is derived and rebuildable; deleting it loses no knowledge. |
| Required tests | Projection tests; a consolidation dry-run on a fixture vault; a test that a rejected proposal changes nothing; `cargo test -p rally-core -p rally-storage`. |
| Benchmark method | Not a benchmark: a fixture review of proposed diffs plus freshness counts before/after. |
| Rollback | Disable the consolidation job; the dashboard is read-only. |
| Priority | P3 |
| Status | planned |
| Classification | **Adapt** — consolidation is useful only as a reviewed proposal, never an automatic rewrite. |

### HO-43 · Retrieval quality, token efficiency, security and isolation evaluation (4C)

| Field | Detail |
|---|---|
| Problem | HO-22/HO-23/HO-41 retrieval has no measured value and no security evidence. Cross-project leakage, unauthorized access and unnecessary context injection are untested, so shipping is a guess. |
| Existing implementation | The eval harness (`crates/rally-eval`) and the HO-40 protocol exist; no memory/notes evaluation exists. |
| Proposed change | Phase 4 sub-phase 4C. Use the existing harness and the HO-40 protocol; add no framework. Build a fixture vault with several projects, canary strings, a decoy project and a poisoned note. Run equivalent tasks with and without retrieved knowledge (the only variable), same model, limits and verifier. Record exactly the metrics below, with raw runs and manifests kept. |
| External research | HarnessTax paired design ([competitor-research.md](competitor-research.md) §9); bounded memory and injection scanning ([notes/research-a.md](notes/research-a.md) §4.1, §5.1). |
| Affected crates / files | `rally-eval` (fixtures/manifest), `rally-core` (retrieval), `rally-tools` (`notes.rs`), docs. |
| Expected benefit | A ship/drop decision for the memory and notes work on evidence instead of intuition. |
| Token and cost impact (hypothesis) | Measurement cost only; the result decides whether retrieval saves tokens per successful task. |
| Quality impact (hypothesis) | Prevents a plausible but useless or leaky feature from shipping. |
| Complexity | M |
| Dependencies | HO-22, HO-23, HO-41, HO-40 |
| Risks | Fixture leaks real vault content (never use it); a meaningless task set; small N (report intervals, not equivalence). |
| Acceptance criteria | The report contains success rate, tokens per successful task, cost per successful task, retrieval relevance, unnecessary context injection, knowledge freshness, cross-project leakage and unauthorized memory access; every run is kept; cross-project leakage and unauthorized access are zero in the fixture, or the feature fails. |
| Required tests | The fixture vault with canary strings; a leakage detector test; a poisoned-note test; `cargo test -p rally-eval -p rally-core`. |
| Benchmark method | Paired tasks with/without knowledge per HO-40; the memory evaluation in [benchmark-and-evaluation.md](benchmark-and-evaluation.md) §4.4. |
| Rollback | Delete the eval fixtures; no runtime change. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — the value and the security surface must be measured before defaulting. |

### HO-44 · Obsidian client integration feasibility study (4D)

| Field | Detail |
|---|---|
| Problem | Three integration options exist (reuse a compatible adapter without a fork; add a rally adapter to an existing extensible plugin; a lightweight rally-specific plugin). The research note now documents the candidates: Claudian's OpenCode adapter already speaks rally's `/api/...` v2 family over Basic auth and SSE, but several rally-side edges are unverified; Claudian does not accept new-provider PRs, so option 2 has no upstream route; ICOR's plugins are PolyForm Shield (no reuse) and myPKA is a vault contract, not a client. Choosing without the study risks a fork or a second runtime. |
| Existing implementation | rally exposes an HTTP API and SSE event stream (`rally-server`); sessions, permissions and teams already live in rally. No Obsidian client exists. The exact endpoint count is not re-counted here (the owner brief cites 171). |
| Proposed change | Phase 4 sub-phase 4D. Using [notes/research-c-obsidian.md](notes/research-c-obsidian.md): document each candidate's licence and extension points (ICOR PolyForm Shield — read-only inspiration, no code reuse; myPKA MIT 7.0.0+ — schema reference only; Claudian MIT but closed to new-provider PRs), then prototype the read-mostly route against a local `rally serve --stdio` with a fake provider. Close or explicitly disable the unverified edges: `--version` output, `serve --stdio` readiness ordering, per-field SSE payloads, `/api/experimental/job?descendants=true`, the `opencode.db` path expectation (rally's own DB only), config layering and the session-tools plugin bridge. Produce a written option decision (1/2/3, D11) with a recommendation and a no-fork default. No code is merged into rally by this task. |
| External research | [notes/research-c-obsidian.md](notes/research-c-obsidian.md) (accessed 2026-12-12; Claudian §3.5–3.5b, ICOR §1.6, myPKA §2.6); rally's HTTP API (`context.md`, `crates/rally-server/`). |
| Affected crates / files | Docs; a throwaway spike branch outside rally's runtime; `rally-server` only if an API gap is found. |
| Expected benefit | A defensible integration choice with licence and maintenance risks known before building. |
| Token and cost impact (hypothesis) | None on model tokens. |
| Quality impact (hypothesis) | Avoids building the wrong client. |
| Complexity | S/M |
| Dependencies | HO-22 (read-only bridge), D11; HO-45 depends on this |
| Risks | Third-party licence contamination (RSK-30); a plugin abandoned mid-project; API mismatch. |
| Acceptance criteria | A report names each candidate, its licence, its extension mechanism, and the option chosen with reasons; ICOR code is never reused; no upstream code is copied without a compatible licence; the spike runs against a live `rally serve --stdio` with a fake provider and never points the client at `opencode.db`; every unverified edge is either executed or explicitly disabled and listed; the spike is disposable. |
| Required tests | A spike against a mock or local rally server; a licence checklist; no production code. |
| Benchmark method | Not a benchmark: a capability matrix and a scripted read-only connection test. |
| Rollback | Delete the spike; nothing in rally changes. |
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — feasibility is unknown until the study is done. |

### HO-45 · Optional rally-powered Obsidian interface (4E)

| Field | Detail |
|---|---|
| Problem | Users live in Obsidian. An interface could open/resume sessions, choose a model, send prompts with authorized note references, stream responses, show tool activity, handle permission requests, view teams and message agents, show usage, and navigate knowledge. The research note shows the cheapest read-mostly path is API conformance with Claudian's existing OpenCode adapter (rally already speaks the same `/api/...` v2 family), not a new plugin; a rally-owned plugin is the fallback. But a client that grows its own runtime, session store or orchestration would violate rally's architecture, and a visible button is not an authorization. |
| Existing implementation | rally's HTTP API, SSE streams, session storage, permission model and team architecture exist. No Obsidian client exists. |
| Proposed change | Phase 4 sub-phase 4E, only if D12 authorizes it. A thin client over rally's HTTP API/SSE (either Claudian's OpenCode adapter configured against rally, or a minimal rally-owned plugin if that route fails) that: reuses rally sessions and storage; renders permission requests decided server-side; shows teams and task progress from rally's API; messages only agents the server authorizes; shows usage/cost from rally's records; passes note references only inside the configured project scope; and "propose knowledge update" only opens the HO-46 review. It never runs an agent loop, keeps no session database, never reads `opencode.db`, and never self-approves. |
| External research | [notes/research-c-obsidian.md](notes/research-c-obsidian.md) (accessed 2026-12-12; Claudian §3.5–3.5b); the client boundary in [target-architecture.md](target-architecture.md) L5 `H-PK8`. |
| Affected crates / files | An Obsidian plugin repository (outside rally core); `rally-server` for API compatibility; docs. |
| Expected benefit | rally is usable where the notes are, without a second agent product. |
| Token and cost impact (hypothesis) | None beyond the underlying rally requests. |
| Quality impact (hypothesis) | Convenience and continuity; no new model intelligence. |
| Complexity | L |
| Dependencies | HO-44, D12 |
| Risks | UI-as-authorization confusion (RSK-29); vault leakage (RSK-03); a second runtime creeping in. |
| Acceptance criteria | A scripted test proves the client cannot self-approve a permission or write outside the scope; killing the rally server ends the session; the plugin contains no session DB or agent loop and never reads `opencode.db`; the unverified edges from research-c §3.5b are executed or explicitly disabled; every listed capability either uses an existing API or is recorded as a gap. |
| Required tests | Protocol tests against a mock server; permission-bypass tests; a capability matrix; no live model needed. |
| Benchmark method | Not a benchmark: capability matrix plus a scripted end-to-end test against the HTTP API. |
| Rollback | Uninstall the plugin; rally is unaffected. |
| Priority | P3 |
| Status | planned |
| Classification | **Defer** — a separate approval and a feasibility study come first. |

### HO-46 · Reviewed memory write-back workflow (4F)

| Field | Detail |
|---|---|
| Problem | The user may want rally's summaries and decisions written back into the vault, but automatic writes are unacceptable and HO-24 only exports whole files. A write-back model needs its own review workflow and an architectural decision. |
| Existing implementation | HO-24 (human-approved one-way export) is the closest; HO-25 covers a bidirectional bridge and is deferred. |
| Proposed change | Phase 4 sub-phase 4F, only if D13 authorizes it. A review queue of proposed note updates (target path, diff, provenance, reason, freshness) that a human approves per file; atomic jailed writes with backups and an operation log; no deletion propagation; no watcher. The vault stays external and rally writes only with approval, so the data-ownership policy does not change (unlike HO-25). |
| External research | Hermes staged skill writes and approval gates ([notes/research-a.md](notes/research-a.md) §4.2); Letta MemFS versioning ([notes/research-a.md](notes/research-a.md) §5.1). |
| Affected crates / files | `rally-core`, `rally-tools`, `rally` CLI, `rally-tui`, `rally-storage`. |
| Expected benefit | A safe path for knowledge produced by rally to reach the vault without standing write access. |
| Token and cost impact (hypothesis) | None on model tokens; file IO only. |
| Quality impact (hypothesis) | Depends on the proposed note; the human review is the guarantee. |
| Complexity | L |
| Dependencies | HO-24, HO-43, D13 |
| Risks | Overwriting a user edit; stale proposal; writing outside the jail; approval fatigue. |
| Acceptance criteria | Nothing is written without a per-file approval of a shown diff; a changed target is re-approved; the operation log allows reversal; no delete propagates; a path outside the configured subdirectory is refused. |
| Required tests | Diff/approval, overwrite refusal, jail, backup and operation-log tests; `cargo test -p rally-core -p rally`. |
| Benchmark method | Not a benchmark: a scripted approval/refusal end-to-end test. |
| Rollback | Disable the queue; the vault is only touched on approval. |
| Priority | P3 |
| Status | planned |
| Classification | **Defer** — it is a separate architectural decision after 4C. |

---

## Workstream 7 — Skill learning

Skills are rally's procedural memory: a `SKILL.md` plus supporting files, discovered from config roots. The audit found the content unbounded and the lifecycle undefined; the research found a mature trust model worth adapting.

### HO-26 · Skill lifecycle budgets

| Field | Detail |
|---|---|
| Problem | Loaded skill content persists in history until compaction with no eviction (`lower.rs:345-361`); there is no re-attach after compaction; re-invoking the same skill duplicates its content; there is no per-skill or total budget; project-local skills are discovered from compatibility roots (`crates/rally-config/src/sources.rs:422-458`) without a trust step (audit-core §B2, §C8). |
| Existing implementation | `rally-tools/src/tools/skill.rs:67-89` returns the full `SKILL.md` plus up to 10 file names; the listing is in `instructions.rs:291-320`; discovery in `sources.rs:422-458`. |
| Proposed change | (1) On load, if the same skill version is already in context, insert a short "already loaded" note instead of a second copy; changed content appends in full. (2) After compaction, re-attach the most recent invocation of each skill, head 5 000 tokens each and 25 000 total, newest-first (part of HO-16's reload table). (3) Per-skill body cap with a marker and the file list for the rest. (4) Project-local skills require a first-use trust confirmation and are scanned, with quarantine on a dangerous verdict. (5) The listing budget follows HO-04. |
| External research | Claude Code skills <https://code.claude.com/docs/en/skills>; Hermes Agent skills trust and scanning <https://hermes-agent.nousresearch.com/docs/user-guide/features/skills> |
| Affected crates / files | `rally-tools` (`skill.rs`), `rally-core` (`instructions.rs`, `lower.rs`, `compaction.rs`), `rally-config` (`sources.rs`) |
| Expected benefit | Skill content stops being an unbounded, duplicable part of the context; project skills stop being a silent supply-chain path. |
| Token and cost impact (hypothesis) | Lower accumulated skill tokens in long sessions; bounded post-compaction re-attach. |
| Quality impact (hypothesis) | Positive: the recent skill survives compaction; negative if a truncated skill loses a critical instruction (head-keeping mitigates it). |
| Complexity | M |
| Dependencies | HO-04, HO-16 |
| Risks | A trust prompt that users click through; truncation of a large skill; breaking the existing skill workflow. |
| Acceptance criteria | Re-invoking an identical skill adds no second copy; post-compaction re-attach respects the budgets; a project skill without trust is not loaded; an oversized body is truncated with a marker. |
| Required tests | Extend `skill.rs:234-375`; compaction re-attach test; trust tests; `cargo test -p rally-tools -p rally-core`. |
| Benchmark method | Paired long-session tasks that invoke several skills across a compaction, measuring tokens and success (HO-40). |
| Rollback | Trust prompts and budgets behind config, defaulting to today's behaviour for user-owned skills. |
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — the lifecycle policy, applied to rally's own skill system.

### HO-27 · Agent-authored skills

| Field | Detail |
|---|---|
| Problem | Skills are user-authored; the agent cannot capture a workflow it just proved as a skill. Any agent-authored skill is a supply-chain risk: the model writes executable instructions into its own future context. |
| Existing implementation | Skill discovery and loading only (`sources.rs:422-458`, `skill.rs`); no write path. |
| Proposed change | A `skill_manage` tool (create/patch/delete/write_file/remove_file) that writes only to rally's own skill directory. `skills.write_approval` defaults to true: writes are staged under `~/.local/share/rally/pending/skills/` and approved via `/skills approve\|reject`. Every write is scanned and recorded in a lock file with hashes. The system prompt stays fixed during a session; a new skill is announced in the next user message and appears after the next compaction or restart. |
| External research | Hermes Agent skills <https://hermes-agent.nousresearch.com/docs/user-guide/features/skills> |
| Affected crates / files | `rally-tools` (new `skill_manage.rs`), `rally-core` (`instructions.rs`), `rally-tui` (approval UI), `rally-config` |
| Expected benefit | The agent can accumulate procedural knowledge without a human writing every skill. |
| Token and cost impact (hypothesis) | Small: the listing grows by one description; the body loads only on use. |
| Quality impact (hypothesis) | Positive if skills are good, dangerous if not; the approval gate is the control. |
| Complexity | M |
| Dependencies | HO-26 |
| Risks | Prompt-injection-driven skill creation, approval fatigue, skills that encode a wrong lesson. |
| Acceptance criteria | A skill write is staged, not applied; approval applies it atomically; rejection deletes it; every applied skill has a recorded hash; a mid-session write is not visible until the documented point. |
| Required tests | Staging/approval tests, scanner tests with a malicious fixture, visibility-timing test; `cargo test -p rally-tools -p rally-core`. |
| Benchmark method | Paired tasks that require repeating a workflow, with and without agent-authored skills, scored on repetition and success (HO-40). |
| Rollback | `skills.write_approval = true` (default) and `skills.agent_authored = false`. |
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the gate and scanner are non-negotiable; the learning loop is what is new.

---

## Workstream 8 — Adaptive orchestration and team efficiency

The team runtime is already enforced by the host. This workstream finishes the known gaps: an unmerged hardening set, a missing effort budget, a missing review gate, and heuristics that are advisory when they claim to be decisions.

### HO-28 · Land the team-hardening integration branch

| Field | Detail |
|---|---|
| Problem | Five team fixes are unmerged: `feat/team-skill`, `fix/team-admission`, `fix/team-review-proof`, `fix/ownership-race`, `fix/factory-receipts`; `integration/team-hardening` combines them. `main` therefore still denies shell to the Lead and reviewer in team runs, counts finished-but-unarchived children against the active cap, lacks the review-authority proof and the factory receipts (`notes/audit-orchestration.md` §2.2-§3, §5.1). |
| Existing implementation | The branches exist and are listed in `notes/audit-orchestration.md` §5.1; `docs/phases/102-finished-workers-stop-consuming-active-slots.md` exists only on `fix/team-admission`/`integration/team-hardening`. |
| Proposed change | Validate `integration/team-hardening`: full workspace suite, the team integration tests, a tmux TUI probe of the Factory Board, and a scripted-provider team run. Write the phase record, open one PR, merge, then remove the five merged worktrees per AGENTS.md. No new code is written here; this is verification and release. |
| External research | none |
| Affected crates / files | `rally-core` (`host.rs`, `team.rs`, `restart.rs`), `rally-tools` (`subagent.rs`, `subagent_control.rs`), `rally-backend` (`rally_factory.rs`), `rally-tui` (`factory.rs`, `factory_view.rs`) |
| Expected benefit | `main` gets the admission fix, the Lead's tool scope, review authority tests, the ownership-race test and factory receipts. |
| Token and cost impact (hypothesis) | The admission fix stops finished children consuming active slots, which may allow smaller trees for the same work. Qualitative. |
| Quality impact (hypothesis) | Positive: fixes known team defects. |
| Complexity | M (integration and verification) |
| Dependencies | none (HO-29 and HO-30 must follow it to avoid conflicts in `host.rs`)
| Risks | Branch drift or conflicts; the integration branch may contain the five commits but no newer main; a failed suite blocks the merge.
| Acceptance criteria | Full suite green, the five branches' tests present on the merged main, TUI probe recorded, worktrees removed only when provably empty. |
| Required tests | `cargo test --workspace` (with the documented `TMPDIR`), `crates/rally-core/tests/team_*`, `crates/rally-tools/tests/team_board.rs`, tmux probe. |
| Benchmark method | None; this is correctness and release. |
| Rollback | The PR can be reverted; branches remain until merged. |
| Priority | P1 |
| Status | planned |
| Classification | **Adopt** — land already-written, already-tested fixes.

### HO-29 · Team effort budget

| Field | Detail |
|---|---|
| Problem | There is no total effort, token, cost or wall-time bound per team. `team.rs:40-51` has only message and wakeup counters, and the roadmap item is unchecked (`plan/team-collaboration/roadmap.md:54-56`). A runaway team can spend without limit. |
| Existing implementation | Per-generation message/wakeup budgets (`team.rs:12-13,278-324`) and the per-session step limit (`runner.rs:1720`); no aggregate budget. |
| Proposed change | A generation-level budget (`team.budget: {max_tokens, max_cost, max_wall_seconds, max_active_members}`) enforced by the host at admission and at each step, with a `BudgetExceeded` terminal event that closes the team gracefully. Cost is attributed from usage records to the generation. The Factory Board shows used/limit per budget. Defaults are conservative and configurable. |
| External research | mini-SWE-agent cost/step limits in the query path <https://mini-swe-agent.com/latest/advanced/control_flow/>; Anthropic multi-agent token cost as motivation <https://www.anthropic.com/engineering/multi-agent-research-system> |
| Affected crates / files | `rally-core` (`team.rs`, `host.rs`, `runner.rs`), `rally-config` (`schema.rs`), `rally-backend` (`rally_factory.rs`), `rally-tui` (factory view) |
| Expected benefit | A team can no longer spend unboundedly; the human sees the burn.
| Token and cost impact (hypothesis) | Caps worst-case spend; no change to typical runs.
| Quality impact (hypothesis) | A budget that is too tight truncates useful work; default high enough to only stop runaways.
| Complexity | M |
| Dependencies | HO-28 |
| Risks | Budget accounting bugs (double counting forks), a team killed mid-task, config sprawl.
| Acceptance criteria | A scripted team that exceeds its token or cost budget stops with one terminal event; the counters match an independent sum of usage rows; the board displays them. |
| Required tests | Budget-accounting unit tests, integration test with a scripted provider that blows a small budget, a fork double-count test; `cargo test -p rally-core`. |
| Benchmark method | Not a performance benchmark: correctness of the counters plus a paired team task showing no change for normal budgets (HO-40).
| Rollback | `team.budget.enabled = false`.
| Priority | P1 |
| Status | planned |
| Classification | **Adapt** — borrow the cumulative-limits pattern; rally enforces it in the host, not in the UI.

### HO-30 · Review required before completion

| Field | Detail |
|---|---|
| Problem | A task can be completed without a review: `host.rs:1478-1504` gates `complete` only on ownership and nothing consults the review state. Review findings are routed to the owning worker only if the Lead manually sends them (`reviewer.rs:88-90`; audit-orchestration §2.2). |
| Existing implementation | The review tool and 3-cycle limit exist (`host.rs:1527-1642`; `rally-tools/src/host.rs:385-390`; `team.rs:532-575`), but completion does not require one. The authority proof is on unmerged `fix/team-review-proof`. |
| Proposed change | `complete` requires an approved review recorded on the row, or an explicit `review: "waived"` with a recorded reason. Findings are delivered to the task owner automatically (a host-generated team message), not left to the Lead. |
| External research | none |
| Affected crates / files | `rally-core` (`host.rs`), `rally-tools` (`team.rs`), `rally-backend` (board projection) |
| Expected benefit | Review becomes a real gate; the correction loop actually reaches the author.
| Token and cost impact (hypothesis) | More review turns (cost up) but fewer defective completions. Net measured.
| Quality impact (hypothesis) | Positive: no unreviewed completion.
| Complexity | M |
| Dependencies | HO-28 |
| Risks | Slower task completion; reviewer bottleneck (one reviewer per generation); waived reviews becoming the norm.
| Acceptance criteria | `complete` without a review or a waiver fails with a typed error; a waiver is visible on the board; findings arrive in the owner's inbox. |
| Required tests | Host tests for the gate and the waiver, an integration test with a scripted provider where a review is requested and the owner receives the finding; `cargo test -p rally-core -p rally-tools`. |
| Benchmark method | Paired scripted team runs comparing completion with and without the gate: defect rate per completed task and total cost (HO-40).
| Rollback | `team.require_review = false`.
| Priority | P1 |
| Status | planned |
| Classification | **Adopt** — finish the design the review tool already assumes.

### HO-31 · Triage hardening

| Field | Detail |
|---|---|
| Problem | Triage matches with `text.contains` (`triage.rs:150-153`), only guards the second-or-later child (`subagent.rs:808-814`), is skipped when the user message has attachments (`host.rs:2703-2706`), is bypassed silently by `forceTeam`, and its verdict is not persisted (audit-orchestration §1.3). |
| Existing implementation | `crates/rally-core/src/triage.rs:47-228`, the host guard (`host.rs:1802-1813,2714-2719`), config default true (`fold.rs:128-131`). |
| Proposed change | Word-boundary matching; persist the verdict and reason on the spawn event and in the child brief; require a reason when `forceTeam` overrides (recorded); warn (not refuse) on the first child when the verdict is Solo; include attachments as text when they are text files. |
| External research | none |
| Affected crates / files | `rally-core` (`triage.rs`, `host.rs`), `rally-tools` (`subagent.rs`) |
| Expected benefit | Fewer false positives, an auditable decision, no silent override.
| Token and cost impact (hypothesis) | Fewer unnecessary teams when the verdict improves; no direct token change.
| Quality impact (hypothesis) | Positive if the verdict is right more often; a wrong Team verdict costs more.
| Complexity | S |
| Dependencies | none |
| Risks | A stricter triage could refuse a legitimate team; the force override with a reason mitigates it.
| Acceptance criteria | "thread" no longer matches "read"; a forceTeam spawn records a reason; the verdict appears in the brief; the first child gets a warning when Solo.
| Required tests | Triage unit tests (extend the existing 14), host guard tests; `cargo test -p rally-core -p rally-tools`. |
| Benchmark method | Classify a fixture set of task descriptions against a hand-labelled expected verdict; then paired task runs for cost/success (HO-40).
| Rollback | `experimental.subagent_triage` already exists.
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — keep the heuristic, make its decision honest and recorded.

### HO-32 · Reviewer independence check

| Field | Detail |
|---|---|
| Problem | Nothing at runtime guarantees that a reviewer runs on a different provider or model than the task's author; only prompt text says so (`subagent.rs:20-21,43`; `staffing.txt:6`; `agent.rs:189`). |
| Existing implementation | Reviewer agent definition (`agent.rs:187-210`), review tool (`host.rs:1527-1642`), prompt guidance only. |
| Proposed change | At review time compare the reviewer's model ref with the task owner's; record both on the review row; configurable `team.review_independence = "enforce" \| "warn" \| "off"` with default warn (and enforce in the recommended team preset).
| External research | none |
| Affected crates / files | `rally-core` (`host.rs`, `reviewer.rs`), `rally-tools` (`team.rs`) |
| Expected benefit | The reviewer is an independent check rather than a rubber stamp by the same model.
| Token and cost impact (hypothesis) | May force a second model/credential, possibly more expensive; the quality gain is the point.
| Quality impact (hypothesis) | Positive if independent models catch more.
| Complexity | S |
| Dependencies | HO-28 |
| Risks | A small catalog may have no alternative model; enforcement must degrade to a warning.
| Acceptance criteria | A same-model review is warned or refused per config; both refs are recorded; no alternative model degrades with a message.
| Required tests | Host review tests with same and different model refs; `cargo test -p rally-core`.
| Benchmark method | Paired scripted review tasks with seeded defects: detection rate same-model vs cross-model (HO-40). This measures the mechanism, not a real model's ability.
| Rollback | Config `off`.
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — the policy is cheap, but whether cross-model review improves detection must be measured.

### HO-33 · Ladder enforcement

| Field | Detail |
|---|---|
| Problem | The staffing ladder is advisory (`ladder.rs:1-10`; `subagent.rs:871-884`). A child with no explicit model inherits the parent's, possibly the most expensive choice; the prompt tells the Lead to pick the cheapest rung but nothing checks it. `effort` is always `None` because there is no per-session effort accessor (`host.rs:1829`). |
| Existing implementation | `crates/rally-core/src/ladder.rs:70-115`, the prompt `assets/prompt/subagent/staffing.txt`, host construction `host.rs:1815-1832`. |
| Proposed change | When a child has no explicit model, default to the cheapest suitable rung instead of the parent. When an explicit model is given, warn or refuse if it is more expensive than the parent unless an allowlist or flag permits it. Add an effort accessor if the session stores one, or document the limitation.
| External research | Factory Droid model precedence <https://docs.factory.com/harness/subagents> |
| Affected crates / files | `rally-core` (`ladder.rs`, `host.rs`), `rally-tools` (`subagent.rs`) |
| Expected benefit | Cheap subagents by default, an explicit decision when a task needs a strong model.
| Token and cost impact (hypothesis) | Lower subagent spend. Magnitude depends on the parent model's price.
| Quality impact (hypothesis) | Risky: a weak model may fail a task that needed the parent. Must be measured per task type.
| Complexity | S/M |
| Dependencies | HO-34 |
| Risks | Silent quality loss; models missing from the ladder; a parent with no cheap rung.
| Acceptance criteria | A child with no model gets a ladder rung (or the parent with a recorded reason); an above-parent pick is warned/refused per config; the choice is recorded.
| Required tests | Ladder tests (extend the existing 19), a scripted spawn test asserting the default; `cargo test -p rally-core -p rally-tools`.
| Benchmark method | Paired tasks per role (lookup, bounded edit, focused implementation) with parent-default vs cheapest-rung, comparing cost and success (HO-40).
| Rollback | `experimental.subagent_default_rung = false`.
| Priority | P2 |
| Status | planned |
| Classification | **Experiment** — cost is likely to fall; success must prove unchanged.

---

## Workstream 9 — Model routing and profiles

rally already routes reactively and schedules credentials. What is missing is a documented model-resolution precedence for auxiliary work, a cost guard on the router's policy tier, and a decision about how far quota should influence model choice.

### HO-34 · Utility-model profiles and resolution precedence

| Field | Detail |
|---|---|
| Problem | Auxiliary work is resolved ad hoc: title generation has Copilot-specific utility handling (`title.rs:57-59`), compaction may use a `compaction` agent model, warming uses the session model. There is no unified "utility model" concept or documented precedence, so users cannot predict which model serves which request (audit-core §A5, §B5). |
| Existing implementation | `title.rs:46-70` (Copilot utility title model), compaction model selection in `compaction.rs`, warming in `warming.rs`. |
| Proposed change | A `models.utility` config block (`compaction`, `title`, `warming`, `vision`, `summary`) with documented precedence: explicit request model → utility profile → session model → catalog default. The model that actually served each auxiliary request is recorded in telemetry (HO-37). Validate fitness (compaction requires a context window ≥ the main model's; vision requires image input). |
| External research | Amp system models for non-agent work <https://ampcode.com/docs/models-and-subagents>; Factory Droid model precedence <https://docs.factory.com/harness/subagents> |
| Affected crates / files | `rally-core` (`title.rs`, `compaction.rs`, `warming.rs`, `runner.rs`), `rally-config` (`schema.rs`) |
| Expected benefit | Predictable, configurable auxiliary models; cheaper utility work without weakening the main loop.
| Token and cost impact (hypothesis) | Lower cost when a cheaper utility model is configured and cache-compatible. Unmeasured.
| Quality impact (hypothesis) | Depends on the utility model; defaults keep the session model.
| Complexity | M |
| Dependencies | none |
| Risks | A bad compaction model degrades every long session; a non-cache-compatible model raises cost instead of lowering it (HO-12 measures).
| Acceptance criteria | Each auxiliary request's model follows the documented precedence and is visible in telemetry; an unfit utility model is refused with a reason.
| Required tests | Precedence tests per request type, fitness validation tests; `cargo test -p rally-core`.
| Benchmark method | Paired sessions with different utility profiles, comparing auxiliary cost, cache-read share and summary quality (HO-40).
| Rollback | The block is optional; absent means today's behaviour.
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — the precedence idea, scoped to rally's existing request types.

### HO-35 · Router cost guard

| Field | Detail |
|---|---|
| Problem | The router's policy tier can move a turn to any available catalog model, including a more expensive one (`router.rs:856-887`); there is no price cap. The comment at `runner.rs:1052` still says the router is disabled by default. |
| Existing implementation | `Arena::rank` policy tier (`router.rs:707-725,856-887`), policies `same_model_first`/`free_first`/`cheapest` (`router.rs:166-187,872-887`). |
| Proposed change | `router.max_price_multiplier` (default 1.0: never switch to a model more expensive than the failed one) and `router.allow_expensive` for those who want the current behaviour. Record both model refs and prices on the switch decision. Fix the stale comment. |
| External research | none |
| Affected crates / files | `rally-core` (`router.rs`, `runner.rs`) |
| Expected benefit | Failover cannot silently increase spend; an expensive switch becomes an explicit choice.
| Token and cost impact (hypothesis) | Caps the worst-case cost of a failover. No change to success unless the only working model was more expensive.
| Quality impact (hypothesis) | A cheaper fallback may fail a task that the expensive one would pass; the user can opt in.
| Complexity | S |
| Dependencies | none |
| Risks | Fewer successful failovers; price data may be missing for some models (then the guard must decide a documented default, e.g. treat unknown as allowed only with `allow_expensive`).
| Acceptance criteria | With the default, the router never picks a model above the multiplier; with `allow_expensive`, it behaves as today; the decision records the prices.
| Required tests | Router unit tests with a price fixture (extend `router.rs:1011+`); `cargo test -p rally-core`.
| Benchmark method | Replay of failure scenarios: switch target and cost per turn with and without the guard (HO-40).
| Rollback | `allow_expensive = true`.
| Priority | P2 |
| Status | planned |
| Classification | **Adapt** — keep the policy tier, add an explicit cost ceiling.

### HO-36 · Quota-aware model choice

| Field | Detail |
|---|---|
| Problem | The router is quota-blind and the scheduler is model-blind: the scheduler moves keys of the same integration, never models (`scheduler.rs:629-721`; `router.rs:467-473`). Whether a model should change when every key of a model is exhausted is an open design question.
| Existing implementation | Reactive router + quota-aware sticky key chooser, already separate by design (`context.md:150-174`).
| Proposed change | An experiment: when the credential pool of the current model is exhausted, optionally choose another model from the same provider family rather than waiting on a key. Must preserve the sticky/cache behaviour and be clearly announced. If the experiment fails, document the split as final.
| External research | none |
| Affected crates / files | `rally-core` (`router.rs`, `scheduler.rs`, `runner.rs`) |
| Expected benefit | More turns complete when one model's quota is exhausted.
| Token and cost impact (hypothesis) | Could raise cost (a different model may be pricier); bounded by HO-35.
| Quality impact (hypothesis) | A model change mid-session can change output quality; announced.
| Complexity | M |
| Dependencies | HO-35 |
| Risks | Prompt-cache loss on model change, surprising model switches, double bookkeeping between router and scheduler.
| Acceptance criteria | The experiment is behind a flag; a model switch happens only after all keys of the current model are unusable; the switch is visible and recorded; disabling it restores the split exactly.
| Required tests | Scheduler/router interaction tests with an injected quota source; `cargo test -p rally-core`.
| Benchmark method | Scripted quota-exhaustion scenarios measuring completed turns and cost (HO-40).
| Rollback | Flag off by default.
| Priority | P3 |
| Status | planned |
| Classification | **Experiment** — the split is deliberate today; only evidence should change it.

---

## Workstream 10 — Evaluation and observability

None of the work above can be trusted without measurement. rally already records usage and traces, but it does not record the decisions behind a request, it loses auxiliary spend in the usage report, and it has no native evaluation harness.

### HO-37 · Per-request accounting telemetry

| Field | Detail |
|---|---|
| Problem | The `(measured, estimated)` prompt size, the chosen output limit, the context ceiling and the precompute trigger are local variables and are never recorded (`runner.rs:916-918`; `compaction.rs:1350,1476`). After a session, it is impossible to explain why a request was sized or compacted the way it was. |
| Existing implementation | `StepEnded`/`StepFailed` usage and trace spans (`step.rs:494-523`, `runner.rs:1036-1041`); nothing for the decisions. |
| Proposed change | Emit a `RequestAccounting` record per request: provider, model, credential label, estimated prompt, measured prompt (when known), output limit, context limit, ceiling, compaction due reason, precompute trigger, hook deltas applied. Persist on the existing session event table (no new column if it fits) and expose through `rally usage --json` and a debug log line. |
| External research | HarnessTax prefix vs accumulated-context accounting as the model for what to record (the paper's methodology, not its numbers) <https://arxiv.org/abs/2612.05657> |
| Affected crates / files | `rally-core` (`runner.rs`, `compaction.rs`, `publisher.rs`), `rally-storage` (event projection), `rally` CLI (`commands/usage.rs`) |
| Expected benefit | Every later optimization becomes explainable and measurable; bugs in sizing become diagnosable.
| Token and cost impact (hypothesis) | None on model tokens; small storage.
| Quality impact (hypothesis) | Indirect: enables better decisions.
| Complexity | M |
| Dependencies | none |
| Risks | Event volume and storage growth; avoid logging secrets or full prompts.
| Acceptance criteria | Each request has one record with the fields above; `--json` exposes them; no prompt text or credential value is stored.
| Required tests | Event round-trip tests, a scripted request asserting the fields, storage growth bounded by rotation; `cargo test -p rally-core -p rally-storage`.
| Benchmark method | Not a benchmark: schema correctness. It is the measurement substrate for every other task.
| Rollback | `telemetry.request_accounting = false`.
| Priority | P1 |
| Status | **implemented locally** (uncommitted), reviewed and tested; no live-provider test |
| Classification | **Adopt** — record the decisions rally already makes.

### HO-38 · Auxiliary usage attribution

| Field | Detail |
|---|---|
| Problem | `provider_usage::query_records` reads only `session_message` rows with `type = 'assistant'` (`provider_usage.rs:611-649`). Usage recorded only as `UsageRecorded` (compaction, warming/generate, title) is in session totals but has no provider/model row, so `rally usage` and the TUI `/usage` cannot attribute it (`uses.rs:31-47`; `rally_usage.rs:1-32`; `rally-tui/src/api/mod.rs:272`). The session footer and the usage dashboard can disagree by exactly the auxiliary spend (audit-core §D1). |
| Existing implementation | Usage events (`title.rs:126`, `generate.rs:151-156`, `compaction.rs:923-936`), projector folding (`rally-storage/src/projector.rs:275`), aggregation (`provider_usage.rs:246-377,611-649`). |
| Proposed change | Attribute `UsageRecorded` rows to provider/model/credential label at write time (the runner knows them) or join them in `query_records`; add a `source` dimension (primary, compaction, warming, title, precompute) and show the buckets. A reconciliation test asserts session totals equal the summed provider rows.
| External research | none |
| Affected crates / files | `rally-core` (`compaction.rs`, `generate.rs`, `title.rs`, `provider_usage.rs`), `rally-storage` (`projector.rs`), `rally-tui` (`ui/usage_view.rs`), `rally` CLI |
| Expected benefit | The two accounting surfaces agree; hidden spend becomes visible.
| Token and cost impact (hypothesis) | None on usage; better visibility may lead users to disable expensive warming/precompute.
| Quality impact (hypothesis) | None.
| Complexity | S/M |
| Dependencies | none |
| Risks | Double counting if a row is attributed twice; the Bedrock cache-token semantics are already UNKNOWN (audit-core §D2) and must not be "fixed" by guessing.
| Acceptance criteria | For a fixture session, the sum of provider rows equals the session total including auxiliary sources; each bucket is labelled; no double count.
| Required tests | Aggregation fixture tests, a reconciliation test, a zero-usage provider test; `cargo test -p rally-core -p rally-backend`.
| Benchmark method | Not a benchmark: accounting equality.
| Rollback | Display-only change; revert.
| Priority | P1 |
| Status | **implemented locally** (uncommitted), reviewed and tested |
| Classification | **Adapt** — reuse the aggregation rather than add a second report.

### HO-39 · Evaluation harness with pinned conditions and cost split

| Field | Detail |
|---|---|
| Problem | rally has no native evaluation harness. Terminal-Bench and SWE-bench are external benchmarks whose scores describe a model + harness + adapter combination; rally has no adapter, no pinned-condition report and no cost accounting split, so no optimization above can be validated end to end.
| Existing implementation | none (the workspace has tests but no benchmark runner). |
| Proposed change | A `rally eval` command (or a dev crate) that runs a pinned dataset through rally's non-interactive run path and writes a result JSON: model, rally commit, dataset name/version, adapter config, per-task success, tokens split into prefix (system, instructions, tool definitions, task) and accumulated (tool outputs, model responses), cost, duration. Adapters for Terminal-Bench (Harbor) and SWE-bench (predictions plus the official verifier) without vendoring their datasets. Results are always reported as a model+rally pair.
| External research | Terminal-Bench <https://github.com/harbor-framework/terminal-bench-1>; SWE-bench <https://github.com/SWE-bench/SWE-bench>; HarnessTax cost-accounting methodology <https://arxiv.org/abs/2612.05657> |
| Affected crates / files | `rally` CLI (new command), a new dev crate or `rally-core` eval module, `rally-storage` (result JSON only, not the session DB) |
| Expected benefit | Every HO task can be decided with evidence; rally can be compared to itself across commits, which is the only fair comparison.
| Token and cost impact (hypothesis) | Evaluation itself is expensive; it is an investment, not a saving.
| Quality impact (hypothesis) | Indirect, large.
| Complexity | XL |
| Dependencies | HO-37 |
| Risks | Benchmark contamination (public tasks), adapter drift, expensive runs, comparing rally to another harness as if the numbers were the same thing (forbidden by the protocol).
| Acceptance criteria | One pinned run produces a reproducible JSON with the fields above; the same commit and dataset produce the same task list; the report refuses to omit model/commit/dataset/adapter.
| Required tests | Adapter contract tests against a tiny stub dataset, a golden report schema test, a determinism test for the task list; `cargo test -p rally` plus a dry-run mode.
| Benchmark method | This task builds the benchmark method; a smoke run on a small subset validates it.
| Rollback | Separate command and dev crate; nothing in the runtime depends on it.
| Priority | P1 |
| Status | **implemented locally** (uncommitted) as `crates/rally-eval`, reviewed; mocked runs only, no live-model run |
| Classification | **Adapt** — use existing benchmarks through rally's harness, report as a pair.

### HO-40 · Paired A/B evaluation protocol

| Field | Detail |
|---|---|
| Problem | Every optimization above needs a decision rule. Without one, results are eyeballed and overfit, and token-saving claims become folklore. |
| Existing implementation | none (this document and [benchmark-and-evaluation.md](benchmark-and-evaluation.md) are the first attempt). |
| Proposed change | A protocol: paired tasks (same task, same model, two rally commits or flags), a pre-declared metric per HO task, bootstrap intervals for cost ratio and success delta, a TOST-style "similar" only within a pre-declared margin, a power note (HarnessTax states its own test detects a true 10 % success gap only about half the time on 30–63 tasks), raw runs stored with a manifest, and a rule that no number from another project is ever quoted as rally's.
| External research | HarnessTax study design <https://arxiv.org/abs/2612.05657> |
| Affected crates / files | docs only: [benchmark-and-evaluation.md](benchmark-and-evaluation.md), [roadmap.md](roadmap.md) |
| Expected benefit | Decisions become reproducible and honest; failed ideas are killed early.
| Token and cost impact (hypothesis) | None directly; reduces wasted implementation of ideas that do not pay.
| Quality impact (hypothesis) | Indirect, large.
| Complexity | M |
| Dependencies | HO-39 |
| Risks | Protocol overhead, small samples, task contamination.
| Acceptance criteria | Each HO task names its metric and is either decided by the protocol or explicitly left open; a template report exists.
| Required tests | Not code: a review that each planned experiment has a metric and a stopping rule.
| Benchmark method | The protocol itself.
| Rollback | It is documentation; revise with a new entry.
| Priority | P1 |
| Status | **implemented locally** (documentation): protocol in benchmark-and-evaluation.md §7.6-7.7, template in templates/paired-report.md |
| Classification | **Adopt** — the paired-study discipline is the right default for every later claim.

---

## Summary

### Workstreams and task counts

| # | Workstream | Tasks | Count |
|---|---|---|---|
| 1 | Context budget | HO-01–HO-04 | 4 |
| 2 | Tool-output efficiency | HO-05–HO-09 | 5 |
| 3 | Prompt caching | HO-10–HO-12 | 3 |
| 4 | Compaction, checkpoints and handoff | HO-13–HO-18 | 6 |
| 5 | Repository intelligence | HO-19–HO-20 | 2 |
| 6 | Persistent memory and Obsidian options | HO-21–HO-25, HO-41–HO-46 | 11 |
| 7 | Skill learning | HO-26–HO-27 | 2 |
| 8 | Adaptive orchestration and team efficiency | HO-28–HO-33 | 6 |
| 9 | Model routing and profiles | HO-34–HO-36 | 3 |
| 10 | Evaluation and observability | HO-37–HO-40 | 4 |

### HO IDs by priority

- **P0:** HO-05
- **P1:** HO-01, HO-02, HO-03, HO-04, HO-06, HO-07, HO-10, HO-13, HO-14, HO-16, HO-21, HO-26,
  HO-28, HO-29, HO-30, HO-37, HO-38, HO-39, HO-40
- **P2:** HO-08, HO-09, HO-11, HO-12, HO-15, HO-17, HO-18, HO-19, HO-22, HO-23, HO-24, HO-27,
  HO-31, HO-32, HO-33, HO-34, HO-35, HO-41, HO-43, HO-44
- **P3:** HO-20, HO-25, HO-36, HO-42, HO-45, HO-46

### Classification counts

- **Adopt (7):** HO-02, HO-05, HO-10, HO-28, HO-30, HO-37, HO-40
- **Adapt (25):** HO-01, HO-03, HO-04, HO-06, HO-07, HO-12, HO-13, HO-14, HO-15, HO-16, HO-17,
  HO-18, HO-21, HO-23, HO-24, HO-26, HO-27, HO-29, HO-31, HO-34, HO-35, HO-38, HO-39, HO-41, HO-42
- **Experiment (11):** HO-08, HO-09, HO-11, HO-19, HO-20, HO-22, HO-32, HO-33, HO-36, HO-43, HO-44
- **Defer (3):** HO-25, HO-45, HO-46
- **Reject (0 tasks):** no task is proposed only to be rejected. Ideas rejected outright are recorded
  in place: automatic access to personal or creative Obsidian vaults (Workstream 6 hard rules),
  automatic two-way sync without owner approval (inside HO-25), and a vector-database-first memory
  design (the research found the studied harnesses use bounded files plus search, research-a §7.6).

### Cross-document links

- The evidence and status of every capability: [current-state-audit.md](current-state-audit.md).
- The target design these tasks move toward: [target-architecture.md](target-architecture.md).
- How rally compares to other harnesses (research, not rally numbers): [competitor-research.md](competitor-research.md).
- How each task will be judged: [benchmark-and-evaluation.md](benchmark-and-evaluation.md).
- Sequencing: [roadmap.md](roadmap.md). Risks: [risk-register.md](risk-register.md). Open questions:
  [open-decisions.md](open-decisions.md).
