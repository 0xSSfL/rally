# Current-state audit

- Date: 2026-12-10
- Worktree: `wt/harness-optimization`, branch `feat/harness-optimization` at `cd02d1e` (same commit as `main`)
- Sources: `notes/audit-core.md` and `notes/audit-orchestration.md`, both read-only evidence reports with
  `file:line` citations, produced against this worktree on the same date.
- Companion documents: [README.md](README.md), [competitor-research.md](competitor-research.md),
  [target-architecture.md](target-architecture.md), [optimization-workstreams.md](optimization-workstreams.md),
  [benchmark-and-evaluation.md](benchmark-and-evaluation.md), [roadmap.md](roadmap.md),
  [risk-register.md](risk-register.md), [open-decisions.md](open-decisions.md).

This document is an inventory, not a design. It answers three questions per capability: **what exists**,
**where it lives**, and **how well it is proven**. It does not change code, and every improvement idea is
left to [optimization-workstreams.md](optimization-workstreams.md).

## Strengths

These are the things the audits found genuinely well built. The plan should protect them.

- **It is its own agent with its own storage.** rally reads and writes only its own XDG directories
  (`crates/rally-util/src/global.rs`, `APP = "rally"`), and `context.md:19-52` records the rule. The
  database, config and cache are rally's, and upstream file *formats* stay compatible without sharing
  upstream's storage (context.md:35-52).
- **Provider breadth is real.** models.dev is fetched directly (`crates/rally-ai/src/catalog/models_dev.rs:25`),
  free Zen models lead when signed out (`catalog/registry.rs:279-282`), and local runtimes plus
  user-declared OpenAI-compatible endpoints are first-class (`context.md:72-102`).
- **The reactive router is on by default and has a real health model.** `DEFAULT_ENABLED = true`
  (`crates/rally-core/src/router.rs:312`), failures are classified into a small reason set
  (`router.rs:85-118`), each target is tried at most once per turn (`router.rs:429-440`), and the health
  registry is written atomically under a file lock (`crates/rally-core/src/health.rs:175-177,258-260`).
- **The account scheduler is pre-emptive, not just reactive.** A 5-slot RAII pool per credential
  (`crates/rally-core/src/scheduler.rs:36-38,90-263`) plus a quota-aware sticky chooser that keeps the
  model and only moves the key, so prompt caching survives (`scheduler.rs:629-721`; `context.md:150-174`).
  An unknown quota is never treated as exhausted (`scheduler.rs:562-574`).
- **Team collaboration is enforced by the host, not by prompt text.** Admission, membership, message
  budgets, CAS task updates, dependency blocking, write-scope fences and review authority are all refusal
  paths in code (`notes/audit-orchestration.md` §2.2; `crates/rally-core/src/host.rs`,
  `crates/rally-core/src/team.rs`). Sender identity is trusted metadata while message text stays
  untrusted (`host.rs:597-616`; `team.rs:525-541`).
- **The Factory Board reads only rally's own state.** `crates/rally-backend/src/rally_factory.rs` walks
  `subagent-task:`, `subagent-claim:` and `team:` kv prefixes with bounded pages (200 rows/page, 2 000
  rows max; `rally_factory.rs:22-31`), projects an explicit field allowlist and replaces secret-shaped
  values (`rally_factory.rs:7-10,44-80`).
- **Prompt-cache discipline is deliberate.** Stable instruction source order (`runner.rs:624-634`), an
  image cut that only moves every ~10 MiB (`prompt.rs:212-215`), and compaction that re-sends the
  unchanged conversation before the summary prompt (`compaction.rs:3-10,1193-1194`).
- **Background compaction is genuinely off the critical path.** It starts within 60k tokens of the
  ceiling, only when the cache still has 30 s to live, summarizes only the prefix up to the anchor, and
  swaps in only if the tail is ≤ 40 % of the budget (`compaction.rs:77-90,1448-1567`).

## How to read this document

Classification legend used in every table below:

| Code | Meaning |
|---|---|
| **P** | Planned only — a design or roadmap item, no code |
| **IL** | Implemented locally — code exists in this worktree (and on `main` unless noted) |
| **IB** | Implemented on an unmerged branch |
| **UT** | Unit tested |
| **IT** | Integration tested with a **mock** (scripted HTTP provider, fake `ToolHost`, fixtures) |
| **LP** | Live-provider tested (a real provider endpoint) |
| **R** | Released = merged to `main`. There are no tags, so no versioned release exists |
| **U** | Unknown / not verified in these audits |

Test counts are the audits' counts of `#[test]`/`#[tokio::test]` markers, not a fresh run:
`notes/audit-orchestration.md` §5.4 states the workspace suite was not re-run, and
`docs/phases/98`'s claim of 4 037 passing tests is **UNKNOWN** here.

---

## 1. Runtime and agent loop

### 1.1 Turn loop and per-step reload

- One drain is one turn under its own root trace: `drain` → `drain_turn`
  (`crates/rally-core/src/runner.rs:1036-1041`), with a turn-config scope for the whole turn
  (`runner.rs:1044-1048`) (`notes/audit-core.md` §A1).
- The `router` block of `cli.json` is read **every turn** (`runner.rs:1053`; `router::Config::load`,
  `router.rs:348-365`). A bad `policy` warns once per process (`runner.rs:38-41,1056-1065`).
- Inbox items are promoted each iteration (`runner.rs:1088-1118`); `compaction` and `move` have in-loop
  handling (`runner.rs:1123-1162`); `step` resets to 1 unless the item is a steer (`runner.rs:1119-1122`).
- Before every step, `prepare_context` re-runs `select` + `instruction_state::prepare`
  (`runner.rs:1179`, `833-837`). `select` re-discovers instructions, agents, skills, MCP tools and the
  tool snapshot from scratch (`runner.rs:595-647`) with no per-turn memoisation.
- `select` also calls `mcp.flush()`, waiting up to 2 s for servers still connecting, **on every step**
  (`runner.rs:605-606`), and rebuilds the CodeMode catalog by constructing a whole interpreter just to
  render signatures (`runner.rs:634` → `codemode.rs:229-240`).

Status: **IL · UT · R**. The per-step reload is CPU/IO, not tokens (instruction sources are
content-hashed and only deltas are committed, `instructions.rs:109-138`), but it is the mechanism that
makes every step pay a full history read and lowering (§2.3).

### 1.2 One step attempt

`crates/rally-core/src/step.rs` (`notes/audit-core.md` §A2):

- Streams the provider response and forks each tool call as an execution that starts only when the
  stream has to wait or has ended (`step.rs:170-185,241-249,260-301`), then joins tools
  (`step.rs:322-381`). A user stop is cooperative for up to 5 s (`step.rs:147-168,326-380`).
- Git snapshots at step start (overlapped with the request, `step.rs:188-204`) and end, diffed when both
  exist (`step.rs:494-524`).
- Overflow detection: a `context-overflow` event before output is held and handed to the runner's
  compaction closure (`step.rs:121-123,252-258,402-410`).
- Retry decision: `Policy::decide_raw` plus the optional `session.retry` hook (`step.rs:423-451`); a
  retry before output reuses the assistant message, after output it streams into a fresh one
  (`step.rs:452-457,526-530`).
- Usage is recorded on `StepEnded`/`StepFailed`: reported cost if any, else catalog cost
  (`step.rs:494-523`; `usage.rs:55-77`).

A retry re-sends the whole request, so input tokens are billed again unless the provider serves them
from cache. The policy allows up to 10 general retries, 3 timeout retries and an hour of unreachable-host
retries (`retry.rs:13-15,41-43,76-102`), and at most 64 provider failures per step
(`runner.rs:1831-1834,1899-1902`).

### 1.3 Output limit, step limit, continuation

`notes/audit-core.md` §A3:

- `prompt::output_limit` (`prompt.rs:113-124`): the model's output limit, else 32 000, capped at
  256 000 (`prompt.rs:116`). With a known window it leaves 1 % headroom (`WINDOW_HEADROOM`,
  `prompt.rs:108-111`), subtracts the measured prompt and 1.15 × the estimated remainder, and never goes
  below 1 024 (`prompt.rs:121-123`).
- The estimate comes from `compaction::estimate_prompt` with the snapshot's pre-hook tool definitions
  (`runner.rs:916-917`; what it omits is §2.4).
- The built-in OpenAI hook removes `max_tokens` entirely for `openai` primary/compaction requests
  (`plugin_request.rs:221-237`), so no window-fitting limit is sent there.
- Step limit: `agent.steps.is_some_and(|s| step >= s)` (`runner.rs:1720`) appends `MAX_STEPS_PROMPT` as
  an assistant message and sets `tool_choice: none` (`runner.rs:903-905,913-915`; prompt text
  `retry.rs:11`), keeping tool definitions on the request for cache stability. Matches the upstream spec
  (`docs/spec/03-session-agent-loop.md:254`) — behaviour, not drift.
- Continuation: a `length` finish emits a synthetic continuation prompt (`runner.rs:36,1870-1891`), and
  the third consecutive truncated response fails with `output-limit` (`runner.rs:1870-1880,1936-1952`).
  The streak query reads the three newest `user`/`assistant` rows of the whole session
  (`runner.rs:1937-1949`), so a compaction row does not reset it. Whether that is intended is
  **UNKNOWN** (§H of `notes/audit-core.md`).

### 1.4 Retry, router and scheduler interaction

- The router is on by default (`router.rs:287-312,324-346`) (`notes/audit-core.md` §A4,
  `notes/audit-orchestration.md` §1.5). The account scheduler is a separate switch, off by default
  (`router.rs:298,341`), and it is deliberately independent of `router.enabled` (`router.rs:467-473`).
- A router switch resets the retry policy and re-checks the new target (`runner.rs:1841-1852,1911-1918`);
  retry waits publish `session.retry.scheduled` and sleep cancellably (`retry.rs:176-200`).
- When the router has nothing to offer, a failed step is handed to the scheduler, which moves to another
  key of the same integration (`context.md:170-174`).

### 1.5 Session service

`crates/rally-core/src/session.rs` (`notes/audit-core.md` §A5):

- `create` is idempotent on an existing id (`session.rs:94-101`) and repeats under a race
  (`session.rs:125-133`).
- `prompt`/`synthetic` reconcile by message id, so a prompt id is never admitted twice
  (`session.rs:137-181,196-246`).
- `switch_model` is a no-op for the same provider/model/variant (`session.rs:334-346`), avoiding a
  duplicate `ModelSelected` event.
- `fork` copies instruction state and every instruction entry (`session.rs:389-428`); `remove` deletes
  children recursively (`session.rs:431-447`); `archive` closes team membership under fences
  (`session.rs:266-297`).
- Nothing in this file caps prompt size; attachment preparation happens before `prompt`
  (`session.rs:194-195`).

### 1.6 Plugin request shaping

`notes/audit-core.md` §A6, `crates/rally-core/src/plugin_request.rs`:

- Built-in hooks run in a fixed order before user hooks: goal reminder, OpenAI output-limit omission,
  Claude Agent hooks, text verbosity, Copilot compaction reroute, warming (`plugin_request.rs:87-105`).
- The hook event serialises the whole system parts, message list and every tool description/schema to
  JSON per invocation (`plugin_request.rs:113-144`) — memory/CPU, not model tokens.
- After hooks, tools are matched back by identity then name; invented tools are dropped
  (`plugin_request.rs:157-180`). Stored message metadata is stripped before the provider sees it
  (`plugin_request.rs:187-188`).
- `session.http.request/response` wrap every HTTP exchange (`plugin_request.rs:306-407`), and WebSocket
  hooks wrap the session socket (`plugin_request.rs:409-483`).

---

## 2. Context management and token accounting

### 2.1 System prompt assembly

`notes/audit-core.md` §B1, `crates/rally-core/src/prompt.rs`:

- Base is the agent's own `system` if set, else the rendered default prompt (`prompt.rs:55-59`).
  Model-family hooks apply only when there is no agent system prompt (`prompt.rs:60-76`): `gpt` →
  `gpt.txt`/`gpt-astra.txt`, `claude` → `anthropic.txt` (append), `kimi`/`trinity`/`muse` → `meta.txt`.
- Then the model identity block (`prompt.rs:77-80`), the instruction baseline and fixed session-move
  guidance (`prompt.rs:81,106`).
- `${OPENCODE_TOOL_GUIDANCE}` is replaced once with shell/write/edit lines when advertised
  (`prompt.rs:21-34`).

Asset sizes measured by the audit (`wc -c assets/prompt/system/*.txt`, DERIVED):

| asset | bytes |
|---|---|
| `default.txt` | 756 |
| `anthropic.txt` | 300 |
| `gpt.txt` | 2 572 |
| `gpt-astra.txt` | 3 825 |
| `kimi.txt` | 8 701 |
| `meta.txt` | 7 853 |
| `trinity.txt` | 7 684 |

So the family prompt alone ranges from ~75 to ~2 200 tokens, and it is only used when the agent has no
system prompt of its own (`prompt.rs:56-76`).

### 2.2 Instruction discovery, epochs and updates

`notes/audit-core.md` §B2:

- `discover` walks from the session directory up to `$HOME` (or the project root), reading the global
  `AGENTS.md` (or `~/.claude/CLAUDE.md` when `instructions.claude`), every ancestor
  `AGENTS.md`/`CLAUDE.md`, then configured `instructions` entries (files, globs, `~/`, URLs)
  (`discovery.rs:73-148`). Duplicate paths keep their first position (`discovery.rs:156-163`).
- Instruction files are read whole with **no size cap** (`discovery.rs:54-67`). URL instructions are
  fetched at config load/reload with a 5 s timeout, 4 at a time, keeping the last good copy
  (`discovery.rs:287-320`; `runner.rs:502-503`).
- Nested `AGENTS.md` load on `read` of a path inside their location (`read.rs:798-824,922-927`) and are
  published as a synthetic message (`host.rs:101-145`). The dedupe scans **all stored messages**
  (`host.rs:103-125`), so after a compaction the paths may be deduped although the message is no longer
  in the window.
- Skills come from `<dir>/skill`, `<dir>/skills`, configured items and compatibility roots
  (`crates/rally-config/src/sources.rs:422-458`); the always-present listing includes every eligible
  skill's id, name and full description (`instructions.rs:291-320`; filtering `runner.rs:738-745`).
- Each source is canonical-JSON hashed; changed keys are committed as `InstructionsUpdated`
  (`instructions.rs:100-138`; `instruction_state.rs:88-136`), rendered into the baseline
  (`runner.rs:816-817,895-900`) or as `Message::System` rows (`lower.rs:362`; `instructions.rs:156-171`).
- Source order is codemode, MCP, reference, skill, discovery, date, environment, agent, entries
  (`runner.rs:627-634,772-791`) so an agent switch does not invalidate other hashes.
- Agent instruction updates are double-wrapped on the AI SDK path and on Anthropic's non-native path
  (`prompt.rs:6-10`; `aisdk.rs:291-303`; `anthropic_messages.rs:588-605`; `shared.rs:128-135`).

Cost note: every AGENTS.md file, every skill description, every MCP server instruction and the CodeMode
catalog is in the baseline of every request until a compaction supersedes it. Only the CodeMode catalog
has a budget (§3.3).

### 2.3 History read and lowering

`notes/audit-core.md` §B3, `history.rs` / `lower.rs`:

- History starts at the newest completed compaction the target model can replay
  (`history.rs:66-88,119-151`); native windows replay only on the model that made them
  (`history.rs:49-63`); malformed windows are skipped backward (`history.rs:126-131`).
- `metadata.keepID` messages are re-read and re-joined into `<recent-context>` every load
  (`history.rs:153-185`; `recent_text.rs:12-17`).
- A seeded child prepends the parent prefix up to `seq`, retired by the child's own compaction
  (`history.rs:187-234`).
- Rows that fail to decode are **dropped with a warning** (`history.rs:106-115`;
  `crates/rally-storage/src/session.rs:114-133`): corruption quietly shrinks context.
- Lowering re-converts every stored message per step (`lower.rs:328-403`); the only content dedupe is
  identical image payloads inside one user message (`lower.rs:106-125`).
- There is no pagination: the whole window since the last compaction is read and decoded per step
  (`history.rs:92-116`, called from `runner.rs:815`).

### 2.4 Token estimation and context measurement

`notes/audit-core.md` §B4, `crates/rally-core/src/compaction.rs`:

- `token_estimate = (UTF-16 units + 2) / 4` (`compaction.rs:250-257`) — no tokenizer, no script
  awareness. CJK is underestimated (roughly one token per char in real tokenizers).
- Media is flat 1 500 (image) / 2 000 (PDF) tokens regardless of bytes (`compaction.rs:263-272`), while
  `read` can ingest up to 20 MiB per file (`read.rs:17,317-322`).
- Tool cost counts name + description + input schema JSON (`compaction.rs:304-317`).
- `estimate_prompt_view` anchors on the newest assistant message **of the same provider** with non-zero
  prompt and no error (`compaction.rs:368-373`); measured = input + cache read + cache write + output +
  reasoning (`compaction.rs:419-429`), plus a text estimate after it. The stricter
  model/variant/agent check exists only in compaction's own `measured_prompt`
  (`compaction.rs:990-1007`).
- `runner.rs:916` feeds this into `output_limit`; `compaction.rs:1350` and `1476` recompute it in the
  same step (up to three full lowerings per step).

Known estimate gaps, all provable from the code: family prompt and identity block omitted
(`compaction.rs:746-752` vs `prompt.rs:77-81`); `estimate_tools` uses `DefinitionContext::default()`
(`runner.rs:878-885`), so it counts `patch` even when the request swaps it for `edit`/`write`, and counts
disabled web search and unresolved shell/subagent descriptions (the test at
`crates/rally-core/tests/compaction.rs:856-863` asserts exactly this divergence); hooks and the step-limit
message are added after the estimate (`runner.rs:903-917` vs `1722`).

### 2.5 Compaction

`notes/audit-core.md` §B5:

- **Triggers:** automatic before every primary request (`runner.rs:1709`) when `compaction_due` reaches
  the ceiling (`compaction.rs:1293-1315,1348-1353`); overflow once per step
  (`step.rs:402-410`; `runner.rs:1800-1814,1892-1895`); manual `/compact` via the inbox
  (`runner.rs:1094-1102,1131-1161`; `session.rs:248-254`). Defaults: `auto: true`, `keep: 15_000`,
  `background: true` (`compaction.rs:228-244`).
- **Sizing:** ceiling = window − max(15 % of window, 16k) (`RESERVE_SHARE`, `RESERVE_MIN`,
  `compaction.rs:54-59,344-357`); the summary request is the normal request (same system, tools,
  headers, so it can reuse the prompt cache) plus the summary prompt (`compaction.rs:1-10,938-984,
  1193-1194`); `summary_room` keeps 16k (`compaction.rs:359-364`); `fit_output` lowers the output limit
  with a 32k floor (`compaction.rs:63,698-716`).
- **Flattening:** `flatten_and_drop_oldest` shortens exchanges oldest-first through five levels
  (`compaction.rs:64-72,543-696`), sending no tool definitions, reasoning or media
  (`compaction.rs:691`). Its room formula subtracts system + lead only (`compaction.rs:657-661`), while
  the same `target` decides whether the tool-carrying `history` fits (`compaction.rs:1138`).
- **Rejection recovery:** retried as text with shrink steps 0.85/0.7/0.5/0.35
  (`compaction.rs:52-53,1100-1186`); overflow compaction aims at 85 % of the estimate
  (`compaction.rs:1364-1366`). Native compaction is refused with `provider.unsupported-operation`
  (`compaction.rs:16-19,1065-1070,1355`).
- **Background (`Engine::precompute`, `compaction.rs:1448-1567`):** billed as it arrives with
  `source: "compaction"` (`compaction.rs:923-936`) even when the held summary is never used
  (`compaction.rs:1497-1513`); gives up after 2 failures (`compaction.rs:89-90`).

### 2.6 Warming

`notes/audit-core.md` §B6, `crates/rally-core/src/warming.rs`:

- Opt-in keep-alive pings after a real request, every `interval` until `duration` (default 30 min)
  (`warming.rs:29,106-154`). `"auto"` is 90 % of `cache.ttl`, else 4 min (`warming.rs:31-36,138-144`).
- A ping is a full `session_generate` of the session context plus the warming prompt (`generate.rs:125-158`),
  recorded as `generate` usage and not written to history (`generate.rs:123-124,151-156`).
- Up to ~7 pings per 30-minute window at 4 minutes, each re-sending the whole context
  (`notes/audit-core.md` §B6).

### 2.7 Shared cache

`notes/audit-core.md` §B7: a process-wide cache for remote lists (Copilot models, Console config/skills)
with 10-minute freshness, one load shared by concurrent callers, 3 retries (1/2/4 s), the last good value
surviving a failure, and entries unread for 24 h dropped (`shared_cache.rs:16-26,85-162`). Consumers:
`copilot.rs:127`, `console_config.rs:486,617`.

### 2.8 Prompt-cache accounting

`notes/audit-core.md` §B8:

- Every session request carries `x-opencode-session-id`, session affinity headers and a derived
  `prompt_cache_key` (`runner.rs:924-949`); a subagent shares its parent's key (`runner.rs:927,947-948`).
- A cache policy object is sent only when the model/provider sets `cache.ttl` (`runner.rs:2613-2618`;
  `catalog/resolve.rs:150-154`).
- Cache read/write tokens are recorded from provider usage (`publisher.rs:210-222`) and priced
  (`usage.rs:55-68`); compaction's cycle size uses prompt tokens = input + cache read + cache write
  (`compaction.rs:77-80,860-863,1481-1485`).
- There is no cache-hit-rate metric beyond raw read/write tokens, and nothing logs estimated vs measured
  prompt for a request (`runner.rs:916-918` keeps it local).

---

## 3. Tool discovery and output

### 3.1 Registry, snapshot and advertising

`notes/audit-core.md` §C1:

- `ToolOptions` derives `Default`, so `codemode` is **false** by default (`tool.rs:18-38`) and the trait
  default `options()` is `ToolOptions::direct()` (`tool.rs:490-492`). The field comment still says
  "`true` (default)" (`tool.rs:24-25`). MCP tools, machine tools, Console tools and MCP resource tools
  are the explicit CodeMode ones (`runner.rs:717-726`; `machine.rs:59-61`; `mcp_resource.rs:39-41`;
  `opencode.rs:210-218`).
- `Snapshot::snapshot` filters by whole-tool permission denial, splits direct vs CodeMode, sorts direct
  tools by UTF-16 name and keeps CodeMode in registration order (`registry.rs:171-203`). Without
  `execute`, CodeMode tools become direct too (`registry.rs:182-188`).
- `definitions` filters `advertised(ctx)` and appends `execute` last (`registry.rs:245-265`).
- The registry is rebuilt per step (`runner.rs:670-728`): config-driven removals, extra test tools, MCP
  servers' tools.
- Advertising conditions that shrink the list: `patch` vs `edit`/`write` (`patch.rs:26-30,323-325`;
  `edit.rs:481-483`; `write.rs:60-62`), web search when disabled (`websearch.rs:153`), and lead-only
  subagent control tools (`subagent_control.rs:111-113,220`).

### 3.2 Tool schema sizes (DERIVED by the audit)

`notes/audit-core.md` §C2, measured from `crates/rally-tools/schemas/*.json` as compact JSON:

- Sum of all input schemas: **18 949 bytes** (~4.7k tokens at 4 chars/token).
- The direct-by-default tools (edit, image generate, glob, grep, patch, question, read, shell, skill,
  subagent, ten `subagent_control_*`, five `team_*`, todowrite, webfetch, websearch, write) sum to
  **~16.4 KB** (~4.1k tokens) if all were advertised at once.
- Largest: `subagent.json` input 3 501 bytes; `team_task_update.json` 1 532;
  `experimental_image_generate.json` 1 174; `shell.json` 903; `opencode_models.json` 909.
- Output schemas are **not** sent: `request_tool` drops `output_schema` (`runner.rs:2620-2625`), and
  `estimate_tool` counts only the input schema (`compaction.rs:304-317`). They still exist on
  `ToolDefinition` (`tool.rs:40-54`) and in the schema files.

### 3.3 CodeMode catalog

`notes/audit-core.md` §C3:

- The catalog is an instruction source keyed `core/codemode` (`codemode.rs:23,250-278`), removed when
  `execute` is disabled (`codemode.rs:252-256`).
- Summary budget: 2 000 "tokens" (chars/4) inline (`catalog.rs:61-64`), filled round-robin one listing
  per namespace per round (`catalog.rs:155-214`); pinned tools always listed (`catalog.rs:184-186,230-235`);
  listing descriptions are first-line only, cut to ~500 chars (`catalog.rs:61,126-132`).
- Deltas when shorter than a restatement, with a 1 000-token budget shared across groups
  (`catalog.rs:66,315-388,340-341`).
- `catalog_summary` is defined but unused outside the file (`codemode.rs:242-248`).

### 3.4 `execute`

`notes/audit-core.md` §C4: compact JSON output (`execute_tool.rs:72-79`), warnings/logs appended as text
(`execute_tool.rs:137-167`), progress throttled to 100 ms (`codemode.rs:285-345`), files re-emitted as
base64 data URIs (`codemode.rs:540-547`), and nested results bounded only by the outer `execute`
result's generic bound (`runner.rs:2234-2238`).

### 3.5 `read`

`notes/audit-core.md` §C5, `crates/rally-tools/src/tools/read.rs`:

- Limits: 2 000 lines and 50 KiB per page (`read.rs:15-16`), 2 000-char line clamp (`read.rs:21-22,119-126`),
  20 MiB media ingest (`read.rs:17,317-322`), 256 KiB first chunk (`read.rs:18`), 100 tail lines past the
  end (`read.rs:19-20,113-116,179-191`).
- The result always carries `metadata.truncated`, so the generic bound is skipped (`read.rs:826-835`;
  `tool_output.rs:36-38`).
- The 50 KiB cap applies to the raw page text; `"{n}: "` prefixes are added afterwards (`read.rs:501`),
  so the model-facing text exceeds 50 KiB (DERIVED: up to ~6 bytes × 2 000 lines).
- Directory listings are paged by entry count only (`read.rs:255-271`), with no byte cap.
- The schema allows `limit: 0` (`schemas/read.json`) while execute rejects it (`read.rs:893-895`);
  negative offsets are supported (`read.rs:96-116,1090-1137`) but undocumented.
- The description mentions the 2 000-line default but not the 50 KiB cap (`read.rs:25`).

### 3.6 `shell`

`notes/audit-core.md` §C6: 120 s default foreground timeout (`shell.rs:21,399-400`); on timeout the
command moves to the background rather than being killed (`shell.rs:510-518,559-563`); output is the last
`max_lines`/`max_bytes` with a `[showing lines a-b of N; full output saved to <file>]` marker
(`shell/result.rs:289-361`); `metadata.truncated` is always set (`shell.rs:111-127`) so the generic bound
is skipped; background notices include `BACKGROUND_INSTRUCTION` (`shell.rs:26,131-156,305-312`); output
files of running commands survive hourly cleanup (`runner.rs:195-208`).

### 3.7 `grep` and `glob`

`notes/audit-core.md` §C7: default limit 100 (`grep.rs:16,139`; `glob.rs:110`), fetched as limit + 1 to
detect truncation (`grep.rs:147,156`; `glob.rs:111,118`), 30 s timeout (`grep.rs:17,149`;
`glob.rs:112`). Grep lines are cut at 2 000 UTF-16 units and submatches at 100 (`ripgrep.rs:15,177-187`).
Both set `truncated` in metadata (`grep.rs:176-178`; `glob.rs:122-124`), opting out of the generic bound
with **no byte cap of their own**; a grep result can reach ~100 × 2 KB ≈ 200 KB of match text (DERIVED).

### 3.8 `skill`

`notes/audit-core.md` §C8: loading a skill returns its full `SKILL.md` plus up to 10 file names
(`skill.rs:67-89,86`) with no size cap; MCP skills are approved per version (`skill.rs:114-123`); the
content becomes a user message in history (`lower.rs:345-361`) with no eviction before compaction.

### 3.9 Generic output bound

`notes/audit-core.md` §C9, `crates/rally-tools/src/tool_output.rs`:

- Defaults 2 000 lines / 50 KiB (`tool_output.rs:11-12`), configurable via `tool_output.max_lines` /
  `max_bytes` (`tool.rs:128-178`; `rally-config/src/schema.rs:462-474`).
- Applied once per local tool call in `LocalTools::run` (`runner.rs:2199-2200,2234-2238`).
- Results that already declare `truncated` pass untouched (`tool_output.rs:36-38`) — so read/shell/grep/glob
  are not double-bounded, but a tool reporting `truncated: false` also opts out.
- Oversized text is written to `<data>/tool-output/tool_<12 hex>`, kept 7 days with hourly cleanup
  (`tool_output.rs:13-14,16-31,207-245`; `runner.rs:195-208`).
- The marker is appended after the cut, so final content can exceed `max_bytes` by the marker length
  (`tool_output.rs:57-115`).

---

## 4. Model selection, routing, triage and ladder

### 4.1 The catalog

`notes/audit-orchestration.md` §1.1:

- Built from models.dev, `https://models.opencode.ai` (`crates/rally-ai/src/catalog/models_dev.rs:25`),
  cached under `models-dev:v2:catalog` (`models_dev.rs:27`).
- Project configs overlay providers (`registry.rs:425`); availability comes from stored credentials
  (`registry.rs:213,461-464`).
- Free models lead when signed out (`registry.rs:279-282`); `is_free` means no cost entry has a positive
  input price (`registry.rs:284-286`); `free_models_disabled()` removes them (`registry.rs:304-310`).
- Default model: the configured default when enabled, else the newest available text model
  (`registry.rs:530-545`). `Catalog::select` (`resolve.rs:479-490`) falls back the same way, and
  `resolve` fails with a typed `ResolveError` when a model is absent (`resolve.rs:492-516`); variants are
  an overlay (`resolve.rs:193-215`).
- Every session request resolves through this catalog from the session model row
  (`runner.rs:1647-1652`).

### 4.2 Subagent model selection

`notes/audit-orchestration.md` §1.2, `crates/rally-tools/src/tools/subagent.rs:709-960`:

1. Explicit `model: "providerID/modelID[#variant]"` → `resolve_model` (`subagent.rs:623-676,822-825`):
   must be an available **chat** model (`629-648`), inside `experimental.subagent_models` when non-empty
   (`650-660`, refusal `MODEL_ROUTE_NOT_ALLOWED`), and the variant must exist (`661-674`).
2. Otherwise the child's agent model, then the parent's model
   (`subagent.rs:854-857`: `override_model.or_else(agent.model).or_else(parent.model)`).
3. A follow-up to an existing child can switch agent/model (`subagent.rs:826-836`).
4. For a new child the host's ladder is appended to the brief (`subagent.rs:871-884`); for a follow-up
   it is not.

Limitation: the model choice is the Lead's decision; there is no runtime check that it is on the ladder
or cheaper than the parent (`notes/audit-orchestration.md` §1.2).

### 4.3 Triage (solo vs team)

`notes/audit-orchestration.md` §1.3:

- `crates/rally-core/src/triage.rs:122-228` is a pure keyword/heuristic function over the task text
  (word lists `triage.rs:47-119`). No model call, no I/O. Architecture wording always returns `Team`
  (`triage.rs:168-177`); nothing matched or conflicting signals return `Solo` (`triage.rs:220-227`).
- Enforced as a spawn guard only for the **second-or-later** child of the task, only when
  `experimental.subagent_triage` is true (default **true**, `crates/rally-config/src/fold.rs:128-131`),
  and not when `forceTeam: true` (`subagent.rs:808-814`). The host reads the last plain user message of
  the root session and refuses a `Solo` verdict with `TEAM_NOT_JUSTIFIED: <reason>`
  (`host.rs:1802-1813,2714-2719`; `last_user_task` at `2701-2710`).
- Limits: `text.contains` matching (`triage.rs:150-153`); a first child is never refused; attachments
  make the message ineligible (`host.rs:2703-2706`); `forceTeam` bypasses the verdict.

### 4.4 Staffing ladder

`notes/audit-orchestration.md` §1.4, `crates/rally-core/src/ladder.rs:70-115`:

- At most 4 rungs (`MAX_RUNGS`, `ladder.rs:51`), cheapest first, same provider and family,
  enabled/not deprecated, chat with tool calling, context ≥ `min(200k, parent context)`
  (`ladder.rs:46-48,136-180`), strictly cheaper on input and never dearer on output than the parent
  (`163-167`). Labels: `Lookup` < 25 % of the parent's input price, `Bounded` < 60 %, else `Focused`
  (`ladder.rs:52-57,215-229`). A `#low` parent variant is added only at `high`/`max` effort
  (`ladder.rs:100-112,231-240`).
- The allowlist filters rungs (`ladder.rs:242-257`); an explicit `experimental.subagent_ladders`
  override wins (`ladder.rs:84-90`; `host.rs:1828-1830`).
- `CoreHost::subagent_ladder` builds it from the session model, catalog, allowlist and override; missing
  inputs yield no lines (`host.rs:1815-1832`). There is no per-session effort accessor, so `effort` is
  always `None` (`host.rs:1829`).
- The prompt tells the Lead to pick the cheapest rung and never above its own price
  (`assets/prompt/subagent/staffing.txt:1-7`). Advisory only.

### 4.5 Reactive provider router

`notes/audit-orchestration.md` §1.5, `crates/rally-core/src/router.rs`:

- **On by default** (`DEFAULT_ENABLED = true`, `router.rs:312`; module doc `router.rs:5-8`); the default
  `on` list is all five availability reasons (`router.rs:319-322`); the test
  `config_is_on_by_default_but_can_be_disabled` asserts it (`router.rs:1080-1096`). Verified directly in
  this worktree: `router.rs:312`.
- Candidates (`Arena::rank`, `router.rs:707-725`) are three tiers: the `chain` (`778-815`), account
  rotation when enabled (off by default, `830-854`), then the **policy tier** over every available
  catalog model (`856-870`). Policies: `same_model_first` (default), `free_first`, `cheapest`
  (`router.rs:166-187,872-887`). Cooling-down entries are reordered, never dropped (`router.rs:889-907`).
- `preflight` checks the persisted health registry and switches if the model is cooling down
  (`router.rs:551-593`; `runner.rs:1576-1610,1680-1693`). Cooldown is exponential
  `60s * 2^failures`, capped at 900 s, or the provider's `Retry-After` (`router.rs:314-317,910-961`).
- Config is `router` in `~/.config/rally/cli.json` merged with `RALLY_CLI_CONFIG_CONTENT`
  (`router.rs:348-365`).
- Limits: reactive only, no quota polling; the policy tier can move a turn to a *more expensive* model;
  switches are `tracing::debug!`, not transcript events (`router.rs:983-997`;
  `docs/phases/96-the-chat-stops-narrating-account-switches.md`).

### 4.6 Per-credential scheduler

`notes/audit-orchestration.md` §1.6, `crates/rally-core/src/scheduler.rs`:

- **Slot pool:** at most `DEFAULT_SLOTS = 5` in-flight requests per `(integration, label)`, waiters queue,
  permits RAII and cancel-safe (`scheduler.rs:36-38,90-263`). Optional per-key `concurrency`/`rpm` from
  `router.account_limits` (`scheduler.rs:99-105,119-135,163-180`).
- **Quota-aware sticky chooser:** keep the session's key while it has headroom and a slot, else choose the
  usable key with most remaining quota (`scheduler.rs:629-721`). Exhaustion is relative to the reported
  limit with a 2 % / 1M-token low-water mark (`scheduler.rs:51-55,301-313,562-574`); unknown is never
  exhausted.
- Quota from `GET {baseURL}/models` (`x-quota-*`, User-Agent `curl/8.5.0`), cached 60 s (15 s after a
  failure), probed in the background (`scheduler.rs:341-390,418-525`).
- Gate: `router.account_scheduler`, default **false** (`router.rs:341`), independent of `router.enabled`
  (`router.rs:467-473`). Wired per step only when armed (`runner.rs:1397-1412`), scheduled at turn start
  (`runner.rs:1325-1396`).
- Limits: only providers sending `x-quota-*` give readings; one pool per process
  (`scheduler.rs:182-190,739-754`). Per-session account bindings are persisted in kv
  (`models.rs:999-1004,1142`), but the generic credential default is still the store's active row.

### 4.7 Summary of model-selection limits

From `notes/audit-orchestration.md` §1.7: no task/model classifier drives model choice (triage only
decides solo/team; the ladder is advisory); no runtime guarantee a reviewer runs on a different model
than the author; the router can pick any available model only after a failure or health preflight; the
account scheduler is off by default and its quota source only works for `x-quota-*` providers; team
spawning has no model-quality or cost check.

---

## 5. Collaborative teams

**Verification statement.** Collaborative teams are **implemented on `main`** (merged in `be519ca`,
"feat(teams): add collaboration and factory board (#79)"), **unit tested**, and **integration tested
against a scripted HTTP provider and a fake `ToolHost`** — but **not live-provider tested**.
`git merge-base --is-ancestor be519ca main` succeeded in this worktree. `notes/audit-orchestration.md`
§2 and §2.4.

### 5.1 Where the code lives

`notes/audit-orchestration.md` §2.1:

- Durable state and lifecycle: `crates/rally-core/src/team.rs` (kv-backed generation rows).
- Host enforcement: `crates/rally-core/src/host.rs` (admission, budgets, tasks, claims, reviews).
- Tools: `crates/rally-tools/src/tools/subagent_control.rs` (`team_open`, `team_members`, `team_close`,
  `send_message`, `list_agents`, `interrupt_agent`, `wait_agent`, `claim`, `release`, `claims`) and
  `crates/rally-tools/src/tools/team.rs` (`team_task_create/list/get/update`, `team_review_update`).
- Spawn/admission: `crates/rally-tools/src/tools/subagent.rs` + `subagent_backend.rs`.
- Reviewer: builtin agent `crates/rally-core/src/agent.rs:187-210`, prompt
  `assets/prompt/subagent/reviewer.txt`, verdict parser `crates/rally-core/src/reviewer.rs`.
- Runtime integration test: `crates/rally-core/tests/team_collaboration_runtime.rs`.

### 5.2 What is enforced vs advisory

ENFORCED means runtime code refuses the operation; ADVISORY means only prompt text says it. Full table
in `notes/audit-orchestration.md` §2.2. The load-bearing entries:

| Guarantee | Verdict | Evidence |
|---|---|---|
| Root Lead only opens a generation; one open generation per root | ENFORCED | `host.rs:408-463,266-275` (`team.rs`), `subagent_control.rs:222-247` |
| Membership is the persisted generation, not ancestry | ENFORCED | `team.rs:1-5,192-202`; `host.rs:692-707` |
| Direct children of the root Lead, same project, not archived | ENFORCED | `host.rs:465-488` |
| One open generation per session | ENFORCED | `team.rs:348-353`; `host.rs:692-696` |
| ≤ 8 workers + Lead, ≤ 1 reviewer | ENFORCED in core | `team.rs:20-21,354-362`; `host.rs:887-901`; `rally-tools/src/host.rs:14-17` |
| 64 messages, 16 wakeups per generation | ENFORCED | `team.rs:12-13,278-324,363-365`; `host.rs:418-421,625-631`; no config key (`rally-config/src/schema.rs:1840-1891`) |
| Messages 1..=4000 chars | ENFORCED | `host.rs:588-590`; `subagent_control.rs:415-419`; `rally-tools/src/host.rs:17` |
| Peer messages only between live members; no self-message; no archived target | ENFORCED | `team.rs:286-310` |
| Reviewers isolated from team messages | ENFORCED | `team.rs:293-299`; `subagent_control.rs:424-426`; `host.rs:746-765` |
| Sender identity trusted metadata, text untrusted | ENFORCED for provenance | `host.rs:597-616`; `team.rs:525-541` |
| Busy recipient = steer, idle = queue + wake | ENFORCED | `host.rs:591-642`; `inbox.rs:198-215` |
| Post-commit wake survives a crash | ENFORCED | `restart.rs:396-409`; `team.rs:170-190`; tests `host.rs:2428-2448` |
| Task updates CAS on `revision` | ENFORCED | `host.rs:1301-1304,1397-1402`; `team.rs:357-373` |
| `dependsOn` blocks claim and `in_progress`; cycles rejected | ENFORCED | `host.rs:1320-1326,1449-1501`; `team.rs:403-418` |
| Only owner completes a task | ENFORCED | `host.rs:1483-1485`; `team.rs:449-457` |
| A claimed task reserves its `writeScopes` | ENFORCED | `host.rs:1327-1352`; conflicts `1333-1343` |
| `writeScopes` enforced on `write`/`edit`/`patch` | ENFORCED for direct file tools | `host.rs:709-737,1987-2070`; `file_access.rs:115-139`; `write.rs:52`, `edit.rs:473`, `patch.rs:314` |
| Shell / arbitrary MCP / unclassified plugin tools denied to team members | ENFORCED (also a limitation) | `host.rs:759-769`; `shell.rs:378-384`; `tool.rs:494-499`; `runner.rs:2297-2310`. On `main` this denies shell to the Lead and reviewer too (`fix/team-admission`, `docs/phases/102`) |
| Reviewer-only review, no self-review, completed tasks only, board CAS, terminal review, max 3 cycles | ENFORCED | `host.rs:1527-1642`; `rally-tools/src/host.rs:385-390`; `team.rs:532-575` |
| `ChangesRequested` returns the task to the queue and releases claims | ENFORCED | `host.rs:1620-1632` |
| A task cannot be completed without a review | **NOT IMPLEMENTED** | `host.rs:1478-1504` gates only on ownership; nothing consults `review` |
| Review findings routed to the owning worker | ADVISORY | `reviewer.rs:88-90`; the Lead must `send_message` |
| Reviewer runs on a different provider/model than the author | ADVISORY | `subagent.rs:20-21,43`; `staffing.txt:6`; `agent.rs:189`; no runtime check |
| Triage decides solo/team before a second child | ENFORCED (default on) | `subagent.rs:808-814`; `host.rs:1802-1813,2714-2719`; `fold.rs:128-131` |
| `experimental.subagent_models` is a hard bound | ENFORCED | `subagent.rs:650-660` |
| The ladder is a hint, not a rule | ADVISORY | `ladder.rs:1-10`; `subagent.rs:871-884`; `staffing.txt` |
| Team close is Lead-only and interrupts members | ENFORCED | `team.rs:456-475`; `host.rs:645-690` |
| Closing cancels queued team messages | ENFORCED | `host.rs:673-688` |
| Archiving the Lead closes the generation; a member retires | ENFORCED | `session.rs:266-297`; `team.rs:479-521` |
| User cancellation closes (Lead) or retires (worker) | ENFORCED | `runner.rs:2523-2549`; `team.rs:479-521` |
| Idle does not close a generation; no timeout | BY DESIGN | `plan/team-collaboration/README.md:77-102` |
| Failed settlement releases owned tasks | ENFORCED | `runner.rs:2596-2604`; `team.rs:413-454` |
| Total effort / token / cost per team bounded | **NOT IMPLEMENTED** | `plan/team-collaboration/roadmap.md:54-56`; `team.rs:40-51` has only message/wake counters |
| Duplicate concurrent runs of one session | ENFORCED | `coordinator.rs:94-96,203-234`; `inbox.rs:198-215` |

### 5.2b Resource numbers

`notes/audit-orchestration.md` §2.3:

- 8 workers, 1 Lead, at most 1 reviewer (`rally-tools/src/host.rs:16`; `team.rs:20-21,354-362`).
- 64 messages, 16 wakeups (`team.rs:12-13`); onboarding consumes one message each (`team.rs:363-366`).
- 4 000 chars per message (`rally-tools/src/host.rs:17`).
- 256 live tasks per root (`rally-tools/src/tools/team.rs:38-40`).
- Review: 32 findings, 2 000-char summary, 160-char finding title, 4 000-char details, 3 correction rounds
  (`rally-tools/src/host.rs:385-390,431-459`).
- `experimental.subagent_max_active` (default 8, `subagent.rs:796-807`) counts every non-archived
  descendant (`tree_size`, `subagent.rs:542-568`), so finished-but-unarchived children keep consuming
  slots and a full 8-worker team has no room for a reviewer under the default.
  `experimental.subagent_depth` (default 1, `subagent.rs:741-755`) counts the caller's ancestors.
- Spawn reservations serialize concurrent spawns and expire (`host.rs:838-918,2072-2094`).

### 5.3 Test coverage (mocked vs live)

`notes/audit-orchestration.md` §2.4:

- Unit tests: `host.rs` 13 `#[test]` (including restart-wake at `2428-2448`), `reviewer.rs` 12,
  `rally-tools/src/tools/subagent.rs` 38.
- Integration with real coordinator/registry but **mocked model HTTP**:
  `crates/rally-core/tests/team_collaboration_runtime.rs` (1 test) drives a peer A→B→A exchange, a task
  claim, a scoped write, completion and Lead observation against a scripted axum provider
  (`:31-53,276-281,344-360`), creating sessions/generation through core APIs (`:304-335`) rather than the
  `subagent` tool. It asserts provenance and that the writer did not know the fact before the reply
  (`:400-454`).
- Fake-host tool tests: `crates/rally-tools/tests/subagent_control.rs` (20), `subagent_task.rs` (13),
  `team_board.rs` (12).
- **No live-provider test exists for teams.** A grep for live-provider markers/ignored tests found only
  unrelated ignores (`crates/rally-plugin/tests/sidecar.rs:750` needs npm network; PTY and perf tests).
- Unmerged test work: `fix/team-review-proof` adds `team_review_authority.rs` (320 lines) and
  `team_review_runtime.rs` (456 lines); `fix/ownership-race` adds `ownership_race.rs` (283 lines).
  Neither is on `main`.

---

## 6. Factory Board

**Verification statement.** The Factory Board is **implemented and on `main`**, **unit tested with
fixtures**, and has a documented PTY probe that was **synthetic** (an isolated database, not a
live-provider team). It is **not live-provider tested**. `notes/audit-orchestration.md` §3.

- **On `main`**, merged with the team work in `be519ca` (#79) (`notes/audit-orchestration.md` §3;
  `git merge-base --is-ancestor be519ca main` succeeded here).
- **Backend projection:** `crates/rally-backend/src/rally_factory.rs` (491 lines), reading only
  `subagent-task:`, `subagent-claim:` and `team:` kv prefixes (`:22-25,67`), bounded pages
  (`PAGE = 200`, `MAX_ROWS = 2_000`, `:28-31`), explicit field allowlist and secret-shaped value
  replacement (`:7-10,44-80`). Route `/api/rally/factory/snapshot` is called from the TUI
  (`crates/rally-tui/src/api/mod.rs:281-289`).
- **TUI:** `Route::Factory` drawn by `factory_view::draw_with_remote`
  (`crates/rally-tui/src/app/view.rs:63-65`), opened with `<leader>shift+f`
  (`crates/rally-tui/src/app/input.rs:204-208`). `crates/rally-tui/src/app/factory.rs` (1 321 lines)
  holds the read-only floor, task/agent cards, team plan, board rows, reviews, claims, timeline and
  remote machines; `factory_view.rs` (694 lines) renders them.
- **Controls** `o` open session, `w` open worktree, `m` message, `x` interrupt exist only for local
  children (`factory.rs:225-290,586-596,721-760`); remote rows are explicitly read-only
  (`Disabled::Remote`, `factory.rs:271-290`).
- **Tests:** 42 in `crates/rally-tui/src/app/factory_tests.rs` and 8 in `rally_factory.rs`, all
  fixture/mock based. The PTY probe in `plan/team-collaboration/README.md:162-169` was synthetic.
- **Release status:** on `main` only. `git tag` is empty (verified: 0 tags). Whether the installed
  `~/.local/bin/rally` contains it is **UNKNOWN** and was outside the audit.
- **Unmerged follow-up:** `fix/factory-receipts` (`49fc2e7`, "project team message delivery receipts",
  7 files, 649 insertions) adds delivery receipts to the projection.
- **Stale doc:** `plan/factory-board/README.md:6-7` still says "Status: design validated ... No code
  written."

---

## 7. Observability and usage

`notes/audit-core.md` §D.

### 7.1 Usage and cost

- Provider usage becomes `TokenUsage` with `input = non_cached_input_tokens`, `output = visible output`
  (output − reasoning), plus `reasoning` and cache read/write (`publisher.rs:210-222`;
  `rally-ai/src/types.rs:963-1007`).
- Cost prefers the endpoint's reported cost (a reported 0 is authoritative), else prices by catalog tier
  per million: `input`, `output + reasoning`, cache read, cache write
  (`usage.rs:55-77`; tier chosen by input + cache read + write, `usage.rs:56-61`).
- Step usage rides on `StepEnded`/`StepFailed` (`step.rs:494-523`); title, generate and compaction use
  `UsageRecorded` (`title.rs:126`; `generate.rs:151-156`; `compaction.rs:923-936`); the projector folds
  them into session totals (`crates/rally-storage/src/projector.rs:275`).

### 7.2 Provider usage aggregation

- `aggregate` groups provider → model → credential label, counts distinct sessions, and keeps connected
  providers with zero usage (`provider_usage.rs:246-352`).
- Fork double counting is avoided by a SQL filter on `session.fork_session_id` and time
  (`provider_usage.rs:611,623-625`).
- Cache savings are computed only when every contributing model has a known price; otherwise `None` and
  the UI shows `—` (`provider_usage.rs:354-377,351`).
- Daily/hourly buckets include empty buckets and use a DST-aware local timezone
  (`provider_usage.rs:472-561`).
- Live quota exists only for OpenCode Console (`provider_usage.rs:151-198,563-607`).

### 7.3 Events and traces

- `StepEnded` carries finish, raw finish, native data, cost, tokens, snapshot and files
  (`step.rs:494-523`); `CompactionStarted/Ended/Failed` carry reason, model, cost and tokens
  (`runner.rs:1094-1102`; `compaction.rs:1243-1277,1382-1388`).
- The serving credential label is stamped on step start (`publisher.rs:257-259`; `runner.rs:1765-1768`).
- One trace root per drain (`runner.rs:1036-1041`), one span per compaction
  (`compaction.rs:1334-1338`), and the background summary runs in a span (`compaction.rs:1533-1535`).
  Tests: `crates/rally-core/tests/trace_roots.rs`.
- **Not recorded:** the `(measured, estimated)` prompt size, the chosen output limit, the ceiling or the
  precompute trigger of each request. They are local variables (`runner.rs:916-918`;
  `compaction.rs:1350,1476`).

### 7.4 The two accounting surfaces disagree

`provider_usage::query_records` reads only `session_message` rows with `type = 'assistant'`
(`provider_usage.rs:611-649`). Usage recorded only as `UsageRecorded` (compaction, generate/warming,
title) is in session totals but has no provider/model row, so `rally usage` and the TUI `/usage`
dashboard cannot attribute it (`crates/rally/src/commands/usage.rs:31-47`;
`crates/rally-backend/src/rally_usage.rs:1-32`; `crates/rally-tui/src/api/mod.rs:272`). The session footer
and the usage dashboard can therefore disagree by exactly the auxiliary spend.

### 7.5 Possible Bedrock double count

`notes/audit-core.md` §D2: Bedrock builds its inclusive input total as `inputTokens + cacheRead +
cacheWrite` but sets `non_cached_input_tokens = inputTokens` (`bedrock_converse.rs:625,636-647`). If
Bedrock's `inputTokens` already includes cache tokens, cost would double count the cached ones. The
provider's semantics are **UNKNOWN** here.

---

## 8. Repository state

`notes/audit-orchestration.md` §0 and §5.1. Commands were run in this worktree on 2026-12-10.

- This worktree is on `feat/harness-optimization` at `cd02d1e`, the same commit as `main`
  (`cd02d1e Merge pull request #84 from 0xSSfL/feat/cross-env-tabs`), with a clean tree apart from the
  untracked `plan/harness-optimization/` directory.
- **No tags:** `git tag` prints nothing, so there is no versioned release to point at anywhere in the
  repository.
- **19 worktree entries** exist (`git worktree list`: the main checkout, 17 under `wt/`, and
  `/var/tmp/rally-main`), several for content already merged: `factory-board`,
  `zen-bun-transport`, `zen-free-default`, `no-opencode-config`, `context-budget`, `scheduler-sticky`,
  `key-pool-scheduling`, `team-messaging`. `/var/tmp/rally-main` is a detached HEAD at an old main
  (`2acc1ab`). The main checkout is itself on `feat/rename-opencode-identifiers` (`4ded765`), not
  `main`. This conflicts with AGENTS.md's "a worktree that outlives its merged branch is a bug".
- **Branch tip vs content.** `git branch --no-merged main` lists 20+ branches, but `git cherry` shows
  most are patch-equivalent to `main` already. Truly unmerged content:
  - `feat/team-skill` (`6b337b8`) — built-in `team` skill.
  - `fix/team-admission` (`ef200d8`) — running-worker-only active cap, Lead keeps orchestration tools,
    role-scoped opaque writes.
  - `fix/team-review-proof` (`e593204`) — reviewer correction-loop authority + runtime tests.
  - `fix/ownership-race` (`4be36b9`) — concurrent claim / write-fence ownership test.
  - `fix/factory-receipts` (`49fc2e7`) — factory delivery receipts.
  - `integration/team-hardening` (`56e2047`) — the five above merged together.
  - Unrelated: `feat/callback-branding`, `feat/fleet-session-dir`, `feat/release-workflows`,
    `feat/100milionseek-route`, `backup/*`, `old/control-plane-20261126`.
- Branch tips not merged but content on `main`: `feat/team-messaging` (patch-equivalent to #79),
  `feat/factory-board`, `feat/zen-bun-transport`, `feat/zen-free-default`, `feat/no-opencode-config`,
  `feat/context-budget`, `fix/key-pool-scheduling`, `fix/scheduler-sticky`, `fix/plan-index-race`,
  `fix/selection-pane-bounds`, `feat/port-key-pool`, `feat/rail-click-jump`,
  `feat/rename-opencode-identifiers`, `main-tmp`.
- `docs/phases/102-finished-workers-stop-consuming-active-slots.md` exists only on
  `fix/team-admission` / `integration/team-hardening`, not on `main`.

---

## 9. Classification table

Every row is an audited feature. `LP` is "none found" for all of them: neither audit found a
live-provider test for these features. Test counts come from the audits' marker counts, not a fresh run
(`notes/audit-orchestration.md` §5.4).

| Feature | Classification | Notes / evidence |
|---|---|---|
| Turn loop, per-step context reload, session service | IL · UT · R (LP: none found) | `runner.rs`, `session.rs`; `notes/audit-core.md` §A1, §A5 |
| Step attempt, retry policy, overflow hand-off | IL · UT · R (LP: none found) | `step.rs`, `retry.rs`; `notes/audit-core.md` §A2 |
| Output limit / step limit / continuation | IL · UT · R (LP: none found) | `prompt.rs:113-124`, `runner.rs:1870-1952`; tests `crates/rally-core/tests/output_limit.rs` |
| Plugin request hooks | IL · UT · R (LP: none found) | `plugin_request.rs`; `notes/audit-core.md` §A6 |
| System prompt assembly | IL · UT · R (LP: none found) | `prompt.rs`, prompt assets; tests `prompt.rs:261-396` |
| Instruction discovery, epochs, updates | IL · UT · R (LP: none found) | `discovery.rs`, `instructions.rs`; test `tests/instructions.rs` |
| History read, lowering, seeded/forked prefix | IL · UT · R (LP: none found) | `history.rs`, `lower.rs`; `tests/history.rs` |
| Token estimation and measurement | IL · UT · R (LP: none found) | `compaction.rs:250-429`; `tests/compaction.rs` |
| Compaction (auto / overflow / manual) | IL · UT · R (LP: none found) | `compaction.rs`; `tests/compaction.rs`, `compaction_background.rs`, `compaction_window.rs` |
| Background compaction precompute | IL · UT · R (LP: none found) | `compaction.rs:1448-1567`; `tests/compaction_background.rs` |
| Prompt warming | IL · UT · R (LP: none found) | `warming.rs`; `tests/warming.rs`, `warming_engine.rs` |
| Shared remote-list cache | IL · UT · R (LP: none found) | `shared_cache.rs`; `notes/audit-core.md` §B7 |
| Prompt-cache accounting | IL · UT · R (LP: none found) | `runner.rs:924-949`, `publisher.rs:210-222`; `notes/audit-core.md` §B8 |
| Tool registry / snapshot / advertising | IL · UT · R (LP: none found) | `registry.rs`, `runner.rs:670-728`; `notes/audit-core.md` §C1 |
| CodeMode catalog + `execute` | IL · UT · R (LP: none found) | `codemode.rs`, `rally-codemode`; `tests/catalog.rs`, `codemode*.rs` |
| Built-in tools `read`/`shell`/`grep`/`glob`/`skill` | IL · UT · R (LP: none found) | inline tests `read.rs:932-1616`, `shell.rs:598-684`, `grep.rs:182-206`, `glob.rs:128-150`, `skill.rs:234-375` |
| Generic tool-output bound | IL · UT · R (LP: none found) | `tool_output.rs`; inline tests `:247-461` |
| Usage aggregation (`rally usage`, `/usage`) | IL · UT · R (LP: none found) | `provider_usage.rs`; `notes/audit-core.md` §D1-§D2 |
| Reactive provider failover router | IL · UT (34) · R · IT: none found · LP: no | `router.rs`; tests `router.rs:1011+`; `notes/audit-orchestration.md` §4 |
| Account scheduler (slots + quota chooser) | IL · UT (22) · IT (scripted quota source, `tests/account_scheduler.rs`, 1 test) · R (#80) · LP: no | `scheduler.rs`; `docs/phases/67,74,76,99` |
| Triage solo/team guard | IL · UT (14 + host tests) · R · IT: none found · LP: no | `triage.rs`; `host.rs:1802-1813`; `docs/phases/87` |
| Staffing ladder + model allowlist | IL · UT (19) · R · IT: none found · LP: no | `ladder.rs`; `subagent.rs:623-676`; `docs/phases/88` |
| Subagent model selection / cross-provider dispatch | IL · UT · R · IT: only via the scripted-provider team test · LP: no | `subagent.rs:623-676,854-884` |
| Team generation, messaging, board, claims, review (base) | IL (#79) · UT · IT (scripted provider `team_collaboration_runtime.rs`; fake-host tool tests) · R · LP: no | `team.rs`, `host.rs`, `team.rs`/`subagent_control.rs`; `docs/phases/98` |
| Reviewer agent + review tool + 3-cycle limit (base) | IL · UT (parser 12, host review logic) · R · IT: proof only on unmerged `fix/team-review-proof` · LP: no | `agent.rs:187-210`, `reviewer.rs`, `host.rs:1527-1642` |
| Factory Board (snapshot API + TUI) | IL (#79) · UT (42 TUI + 8 backend) · IT: fixtures only · PTY probe: synthetic · R · LP: no | `rally_factory.rs`, `factory.rs`, `factory_view.rs`; `docs/phases/77,78,80,83,84,85,98` |
| Task worktree isolation, `.rally/team.md`, legacy path claims | IL · IT (`subagent_task.rs`, 13) · R · LP: no | `subagent.rs:155-454`; `docs/phases/74,92` |
| Seeded child context (`context: "seed"`) | IL · R · Test coverage: **U** (not measured) | `subagent.rs:87-99,600-618,932-939`; `docs/phases/93` |
| Restart recovery of team wakes / task ownership | IL · UT (`host.rs:2428-2448`, `restart.rs`) · R · IT: none found · LP: no | `restart.rs:62-96,396-409` |
| Team skill (built-in `team` skill) | P → IB (`feat/team-skill`) · UT on branch · Not released | `git show feat/team-skill` (4 files, 348 insertions) |
| Team admission fix (running-only cap, Lead scope) | IB (`fix/team-admission`) · Tested on branch (`docs/phases/102`: 12 collaboration tests) · Not released | `ef200d8` |
| Review-loop authority/runtime proof | IB (`fix/team-review-proof`) · IT on branch (2 files, 776 lines) · Not released | `e593204` |
| Concurrent claim/write-fence proof | IB (`fix/ownership-race`) · IT on branch (283 lines) · Not released | `4be36b9` |
| Factory message-delivery receipts | IB (`fix/factory-receipts`) · Tested on branch · Not released | `49fc2e7` |
| Bounded total effort per team | **P** (unchecked roadmap) | `plan/team-collaboration/roadmap.md:54-56`; `team.rs:40-51` |
| Live-provider team validation | **P** | `plan/team-collaboration/roadmap.md:90-101`; no live test exists |
| Human validation of teams | **P** | `plan/team-collaboration/roadmap.md:138-177` |
| Release provenance (a tagged/installed rally) | **P / U** | `git tag` empty; installed binary contents **UNKNOWN** |

---

## 10. Documentation-vs-implementation discrepancies

Merged from `notes/audit-core.md` §E and `notes/audit-orchestration.md` §5.3. Items 1-14 are rally's own
docs/comments; items 15-20 are drift against `docs/spec/*.md`, which is a porting reference of an older
upstream (`notes/audit-core.md` §E note) and not necessarily a bug list.

| # | Document says | Code / state says | Evidence |
|---|---|---|---|
| 1 | `context.md:140` router is "opt-in through the `router` key" | On by default; `enabled:false` opts out | `router.rs:5-8,287-312,324-346,1080-1096`; `docs/USAGE.md:166` agrees with the code; `docs/phases/47-failover-is-on-by-default.md` |
| 2 | `context.md:145-147` a failover switch is announced in the transcript | Switches are `tracing::debug!`, deliberately not transcript events | `router.rs:983-997`; `docs/phases/96-the-chat-stops-narrating-account-switches.md` |
| 3 | `runner.rs:1052` comment: router "Disabled by default" | On by default | `router.rs:312` |
| 4 | `context.md:209-210` a Lead → teammate team "needs `experimental.subagent_depth: 2`" | Depth counts the caller's ancestors: a root Lead (depth 0) spawns direct children at the default 1; only a Lead that is itself a child needs 2 | `subagent.rs:741-755` |
| 5 | `context.md:246` "`writeScopes` is stored but not enforced" | Enforced for direct file tools through the team write fence | `host.rs:709-737,1987-2070`; `file_access.rs:115-139` |
| 6 | `context.md:245-246` board tools "Advertised only to a task root" | Board tools are advertised to every session (`team.rs:18` says so); only Phase C controls are lead-advertised | `team.rs:17-20`; `subagent_control.rs:270,384-388,601,692,746` |
| 7 | `context.md:170-174` credential selection is not per session | Scheduler bindings are persisted per session in kv; the active row is only the fallback | `models.rs:999-1004,1142`; `runner.rs:1269-1278,1606-1608` |
| 8 | `plan/factory-board/README.md:6-7` "No code written" | Factory board shipped | `rally_factory.rs`, `factory.rs`, `factory_view.rs`; `docs/phases/98` |
| 9 | `plan/team-collaboration/README.md:3-11` "not a shipped feature"; roadmap boxes unchecked | Merged to `main` in `be519ca` (#79) | `git merge-base --is-ancestor be519ca main` succeeded |
| 10 | `docs/phases/98:3-8` status "local implementation ... release remain pending" | Merged later; no entry corrects it | `git log -- docs/phases/98` shows only `be519ca` |
| 11 | `subagent_control.rs:250` "Up to 8 members" | A generation can hold Lead + 8 workers + 1 reviewer | `team.rs:20-21,354-362`; `rally-tools/src/host.rs:16` |
| 12 | `subagent.rs:722-726` refuses at 8 members with role `"member"` | `CoreHost` never assigns `"member"` (`lead`/`teammate`/`reviewer`), so this precheck never fires; core admission caps | `host.rs:489-494`; `team.rs:257-261` |
| 13 | `plan/team-collaboration/README.md:73-75` calls 64/16 "unapproved starting values" | Hard constants with no config key | `team.rs:12-13`; `rally-config/src/schema.rs:1840-1891` |
| 14 | `plan/subagent-idea/subagent-teams.md:3` "implemented — every phase landed" | Code is on `main`, but the acceptance gates and live validation are not met | `plan/team-collaboration/roadmap.md:138-177`; no live-provider tests |
| 15 | `plan/team-collaboration/README.md:154-171` validation build `v20261205.011619+5123e34` | No tags exist; the SHA is a branch base, not the feature commit | `git tag` empty; `git show -s 5123e34` is a scheduler fix |
| 16 | `docs/spec/03...md:1198` reserve = 10 %, 16k only when window ≥ 32k | 15 %, 16k | `compaction.rs:54-59,344-357` |
| 17 | `docs/spec/03...md:489-491` compaction output = min(model, 32k) | No compaction cap | `prompt.rs:113-124`; test `prompt.rs:270-280` |
| 18 | `docs/spec/03...md:1352` shrink steps 0.7/0.5/0.35 | 0.85/0.7/0.5/0.35 | `compaction.rs:52-53` |
| 19 | `docs/spec/03...md:1362-1364` flatten room subtracts system + tools + lead | Subtracts system + lead only | `compaction.rs:657-661` |
| 20 | `docs/spec/03...md:830` nested-instruction dedupe against "current history" | Against all stored messages | `host.rs:103-125`; `rally-storage/src/session.rs:114-133` |
| 21 | `rally-tools/src/tool.rs:24-25` `codemode: true` is the default | The derived default is `false`; the trait default is `direct()` | `tool.rs:18-38,490-492` |
| 22 | `schemas/read.json` `limit` minimum 0 | `limit: 0` is rejected | `read.rs:893-895` |
| 23 | `read` description: 2 000-line cap | Also a 50 KiB cap, unmentioned | `read.rs:16,25,196-208` |
| 24 | `assets/prompt/system/default.txt:5` (also gpt/astra): `<system-reminder>` blocks are harness instructions | The harness emits `<system-update>`; `<system-reminder>` only appears in tests | `prompt.rs:6-10`; `shared.rs:132-135`; `host.rs:2696,2826` |
| 25 | `AGENTS.md:39-41` rally's own text never carries another tool's brand | `default.txt:1` says "running in OpenCode" | `assets/prompt/system/default.txt:1` |
| 26 | `context.md:156-158` slots = 5, `:166-167` quota cache 60 s / 15 s | Matches | `scheduler.rs:38,41-45` |
| 27 | `context.md:67`, `AGENTS.md` "18 crates" | 18 crate directories | `ls crates` (DERIVED) |

---

## 11. Limitations that matter for the plan

Grouped by what a plan has to decide. Each item points at the section above that proves it.

**Context and token accounting** (`notes/audit-core.md` §F.1-§F.7)

1. The estimator is UTF-16/4 with no tokenizer and no script awareness, so CJK and other non-Latin text is
   underestimated (`compaction.rs:250-257`). This is the weakest link in every window decision.
2. Media is estimated flat (1 500 image / 2 000 PDF) regardless of bytes while `read` accepts 20 MiB
   (`compaction.rs:263-272`; `read.rs:17`).
3. The estimate omits the family prompt, identity block, step-limit message and post-hook changes
   (`compaction.rs:746-752`; `runner.rs:903-917`), and `estimate_tools` counts the wrong tool set
   (`runner.rs:878-885`).
4. Anchor validity checks the provider but not the model (`compaction.rs:368-373` vs `990-1007`).
5. Flatten room ignores tools while the history fit check counts them (`compaction.rs:657-661,1138`).
6. Up to three full prompt estimates run per step (`runner.rs:916`; `compaction.rs:1350,1476`).

**Instruction and history growth** (§F.8-§F.11)

7. AGENTS.md, skill descriptions, skill content and MCP instructions have no size budget
   (`discovery.rs:54-67`; `instructions.rs:291-320`; `skill.rs:67-89`).
8. Nested-instruction dedupe survives compaction and may never re-inject (`host.rs:103-125`).
9. A message that fails to decode is silently dropped (`history.rs:106-115`).
10. Full history is re-read and re-lowered every step, and `select` re-discovers everything and flushes
    MCP servers each step (`runner.rs:595-647,815,1179`).

**Tool output** (§F.12-§F.19)

11. `read`'s final text exceeds its 50 KiB cap by line prefixes (`read.rs:501`), directory listings have
    no byte cap (`read.rs:255-271`), and a huge single-line file is read to EOF before clamping
    (`read.rs:212-214,346-388`).
12. `grep`/`glob` opt out of the generic bound with no byte cap of their own (`grep.rs:176-178`;
    `glob.rs:122-124`; `tool_output.rs:36-38`); a grep result can reach ~200 KB (DERIVED).
13. The generic marker is appended after the cut, so content can exceed `max_bytes`
    (`tool_output.rs:57-115`); a tool reporting `truncated: false` is exempt (`tool_output.rs:36-38`).
14. Nested CodeMode output is bounded only by the outer `execute` result (`codemode.rs:446`;
    `runner.rs:2236`).
15. `read` media data URIs expand ~4/3 and are never evicted; only images have a budget
    (`prompt.rs:195-259`).

**Cost and caching** (§F.20-§F.24)

16. Background summaries are billed even if never used (`compaction.rs:923-936,1497-1513`).
17. Warming pings spend a full context request per interval (`warming.rs:362-395`; `generate.rs:125-158`).
18. Retries re-send the whole request (`step.rs:423-457`; `retry.rs:76-102`).
19. Subagents share the parent's prompt-cache key (`runner.rs:927,947-948`).
20. Auxiliary usage is missing from the per-provider usage report, so the two accounting surfaces can
    disagree (§7.4; `provider_usage.rs:611-649`).
21. There is no cache-hit-rate metric and no logged estimated-vs-measured prompt (§2.8).

**Model selection, routing and triage** (`notes/audit-orchestration.md` §1.7)

22. No classifier drives model choice; triage only decides solo/team and the ladder is advisory.
23. No runtime guarantee a reviewer runs on a different model than the author (§5.2).
24. The router can move a turn to any available model, including a more expensive one, and only after a
    failure or health preflight.
25. The account scheduler is off by default and only works where providers expose `x-quota-*`.
26. Triage is keyword matching with `contains`, only guards the second-or-later child, and `forceTeam`
    bypasses it.

**Teams and Factory Board** (`notes/audit-orchestration.md` §2, §3)

27. A task can be completed without a review (`host.rs:1478-1504`) and there is no bounded total
    effort/cost per team (`plan/team-collaboration/roadmap.md:54-56`).
28. On `main`, team membership denies shell and unclassified tools to the **Lead and reviewer too**;
    the fix is unmerged (`fix/team-admission`, `docs/phases/102`).
29. No live-provider test exists for teams or the Factory Board; the documented PTY probe was synthetic.
    Five hardening branches (team skill, admission, review proof, ownership race, factory receipts) are
    unmerged, and `integration/team-hardening` combines them.
30. `subagent_max_active` counts finished-but-unarchived children, so a full 8-worker team has no room
    for a reviewer under the default (`subagent.rs:542-568,796-807`).

**Release and verification**

31. There are no tags and no versioned release; "Released" here only means merged to `main`, and whether
    the installed `~/.local/bin/rally` contains any given feature is **UNKNOWN**
    (`notes/audit-orchestration.md` §3, §4).
32. The full workspace suite was not re-run for these audits; test counts are marker counts, and the
    4 037-passing-tests claim in `docs/phases/98` is **UNKNOWN** here
    (`notes/audit-orchestration.md` §5.4).
33. Eight worktrees whose branches are already merged still exist, conflicting with AGENTS.md's
    worktree-hygiene rule (§8).

**Open questions the audits could not settle** (`notes/audit-core.md` §H)

34. Provider tokenization of text/PDF/images; whether Bedrock's `inputTokens` includes cache tokens;
    whether the double `<system-update>` wrapping is intended; whether the output-limit streak across a
    compaction is reachable; TUI rendering of usage views beyond the data types; the upstream version
    each `docs/spec/*.md` file describes.
