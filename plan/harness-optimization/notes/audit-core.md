# Harness audit — agent runtime, context management, tool discovery/output, observability

Read-only audit of the rally worktree `wt/harness-optimization` (branch `feat/harness-optimization`),
2026-12-10. All paths below are relative to the worktree root
(`wt/harness-optimization`). Line numbers are from the files as read.

**Scope and method.** Every path the brief listed exists and was read in full; none was skipped:
`crates/rally-core/src/{runner,step,session,history,prompt,instructions,compaction,warming,shared_cache,plugin_request,usage,provider_usage,codemode}.rs`,
`crates/rally-codemode/src/{catalog,execute_tool}.rs`,
`crates/rally-tools/src/tools/{read,shell,grep,glob,skill}.rs`, `crates/rally-tools/src/tool_output.rs`.
Where a claim needed the surrounding mechanism I also read `discovery.rs`, `instruction_state.rs`,
`recent_text.rs`, `lower.rs`, `generate.rs`, `retry.rs`, `router.rs`, `scheduler.rs`, `models.rs`,
`host.rs`, `publisher.rs`, `rally-tools/src/{registry,tool,ripgrep}.rs`, `rally-tools/src/shell/result.rs`,
`rally-storage/src/session.rs`, `rally-ai` protocol files, the prompt assets and the docs.

**Derived vs stated.** Numbers marked DERIVED are my own measurement/sum over the cited code or schema
files (e.g. byte counts), not constants in the source. Anything I could not verify is marked UNKNOWN in
section H instead of guessed.

---

## A. Agent runtime

### A1. Turn loop and per-step reload (`runner.rs`)

What the implementation does:

- One drain is one turn under its own root trace: `drain` boxes and calls `drain_turn`
  (`crates/rally-core/src/runner.rs:1036-1041`). A turn-config scope is opened for the whole turn
  (`runner.rs:1044-1048`).
- The `router` block of `cli.json` is read **on every turn** (`runner.rs:1053`, via
  `router::Config::load`, `crates/rally-core/src/router.rs:348-365`). A bad `policy` is warned once per
  process, not per turn (`runner.rs:38-41`, `1056-1065`).
- The loop promotes inbox items (`runner.rs:1088-1118`); `compaction` and `move` items have their own
  in-loop handling (`runner.rs:1123-1162`). `step` is reset to 1 whenever the pending item is not a
  steer (`runner.rs:1119-1122`).
- Before every step it re-runs `prepare_context` (`runner.rs:1179`), which is `select` plus
  `instruction_state::prepare` (`runner.rs:833-837`). `select` re-discovers instructions, agents,
  skills, MCP tools and the tool snapshot from scratch (`runner.rs:595-647`). There is no per-turn
  memoisation of `select`/`load`: each step repeats the full discovery and the full history read.
- A title is generated once per untitled root session, as a spawned task (`runner.rs:1183-1192`,
  `1225-1239`).

Where tokens are spent or saved: the per-step reload is CPU/IO, not tokens (instruction sources are
content-hashed and only deltas are committed, `instructions.rs:109-138`), but it is the mechanism that
makes every step pay the full history read and lowering again (see B3).

Limits/gaps:

- `select` also runs `mcp.flush()` before listing tools, which waits up to 2 s for servers still
  connecting (`runner.rs:605-606`), on every step.
- `select` rebuilds the CodeMode catalog inventory every step (`runner.rs:634` →
  `codemode.rs:229-240`, which constructs a whole CodeMode interpreter just to render signatures).

### A2. One step attempt (`step.rs`)

What it does:

- Streams the provider response, publishes events, forks each tool call as an execution that starts
  only when the provider stream has to wait or has ended (`crates/rally-core/src/step.rs:170-185`,
  `241-249`, `260-301`), then joins the tools (`step.rs:322-381`).
- A user stop is cooperative for up to 5 s (`step.rs:147-168`, `326-380`).
- Git snapshots are captured at step start (overlapped with the request, `step.rs:188-204`) and at step
  end, with the changed files computed when both exist (`step.rs:494-524`).
- Overflow detection: a provider `context-overflow` event before output starts is held and handed to
  the runner's compaction closure (`step.rs:121-123`, `252-258`, `402-410`).
- Retry decision: `Policy::decide_raw` plus the optional `session.retry` hook (`step.rs:423-451`).
  A retry before output reuses the same assistant message; after output it streams into a fresh one
  (`step.rs:452-457`, `526-530`).
- Usage for the step is recorded on `StepEnded`/`StepFailed`: reported cost if any, else catalog cost
  (`step.rs:494-523`; `crates/rally-core/src/usage.rs:55-77`).

Where tokens are spent: a retry re-sends the whole request, so input tokens are billed again unless the
provider serves them from its prompt cache. The policy allows up to 10 general retries, 3 timeout
retries and an hour of unreachable-host retries (`crates/rally-core/src/retry.rs:13-15`, `41-43`,
`76-102`), and `run_step` allows at most 64 provider failures per step (`runner.rs:1831-1834`,
`1899-1902`).

Limits/gaps:

- Tools run concurrently, but a tool call that settles without I/O still waits for `step.streamed`
  (`step.rs:172-177`); this is documented behaviour, not a bug.

### A3. Output limit and step limit

- `prompt::output_limit` (`crates/rally-core/src/prompt.rs:113-124`): requested = the model's output
  limit, else 32,000, capped at 256,000 (`prompt.rs:116`). With a known context window it leaves 1 %
  headroom (`WINDOW_HEADROOM`, `prompt.rs:108-111`), subtracts the measured prompt and
  1.15 × the estimated remainder, and never goes below 1,024 (`prompt.rs:121-123`).
- The primary request uses the `(measured, estimated)` estimate from `compaction::estimate_prompt` with
  the snapshot's pre-hook tool definitions (`runner.rs:916-917`; see B4 for what it omits).
- The built-in OpenAI hook removes `max_tokens` entirely for provider `openai` primary/compaction
  requests (`crates/rally-core/src/plugin_request.rs:221-237`), so no window-fitting limit is sent there.
- Step limit: `step_limit = agent.steps.is_some_and(|s| step >= s)` (`runner.rs:1720`). When true the
  request appends `MAX_STEPS_PROMPT` as an assistant message and sets `tool_choice: none`
  (`runner.rs:903-905`, `913-915`; prompt text `crates/rally-core/src/retry.rs:11`), while the tool
  definitions stay on the request on purpose (cache prefix). With `steps: 1` the very first step is
  already limited; this matches the upstream spec (`docs/spec/03-session-agent-loop.md:254`), so it is
  behaviour, not drift.
- Output-limit continuation: a `length` finish emits a synthetic continuation prompt
  (`runner.rs:36`, `1870-1891`; `CONTINUE_AFTER_OUTPUT_LIMIT`), and the third consecutive truncated
  response fails with `output-limit` (`runner.rs:1870-1880`, `1936-1952`). The streak check queries the
  three newest `user`/`assistant` rows of the whole session (`runner.rs:1937-1949`), so it is not reset
  by a compaction row; a compaction between two length-finished responses leaves the old rows in the
  window it reads. (Edge case, provable from the query; whether it is intended is UNKNOWN.)

### A4. Retry, router and account scheduler (runtime side)

- Router is **on by default**: `DEFAULT_ENABLED = true` (`crates/rally-core/src/router.rs:307-312`),
  `Config::default` sets it (`router.rs:287-305`), and an absent block decodes to the default
  (`router.rs:324-346`). `context.md:140` still calls it "opt-in"; `docs/USAGE.md:166` says "on by
  default" and matches the code (see E).
- The account scheduler is a separate switch, off by default (`router.rs:298`, `341`), matching
  `context.md:150-154`. Slot count is 5 (`crates/rally-core/src/scheduler.rs:38`), matching
  `context.md:156-158`.
- A router switch resets the retry policy and re-checks the new target (`runner.rs:1841-1852`,
  `1911-1918`). Retry waits publish `session.retry.scheduled` and sleep cancellably
  (`retry.rs:176-200`).
- Credential selection is bound **per session** in rally's kv (`crates/rally-core/src/models.rs:997-1031`;
  set from `runner.rs:1385`, `1499`, `1559`, `1606-1608`). The integration's `active` row is only the
  fallback when a session has no binding (`runner.rs:1269-1278`). `context.md:172-174`'s "known gap:
  credential selection is the store's active row, not per session" is therefore narrower than the code.

### A5. Session service (`session.rs`)

- `create` is idempotent on an existing id (`crates/rally-core/src/session.rs:94-101`), and repeats
  under a race (`session.rs:125-133`).
- `prompt`/`synthetic` reconcile by message id, so the same prompt id is never admitted twice
  (`session.rs:137-181`, `196-220`, `222-246`).
- `switch_model` is a no-op when the same provider/model/variant is selected (`session.rs:334-346`),
  which avoids a duplicate `ModelSelected` event.
- `fork` copies the instruction state and every instruction entry into the new session
  (`session.rs:389-428`).
- `remove` deletes children recursively (`session.rs:431-447`); `archive` closes team membership under
  fences (`session.rs:266-297`).
- Nothing in this file caps prompt size; attachment preparation happens before `prompt`
  (`session.rs:194-195`).

### A6. Plugin request shaping (`plugin_request.rs`)

- Built-in hooks run in a fixed order before user hooks: goal reminder, OpenAI output-limit omission,
  Claude Agent hooks, text verbosity, Copilot compaction reroute, warming (`plugin_request.rs:87-105`).
- The hook event serialises the **whole** system parts and message list to JSON on every invocation
  (`plugin_request.rs:113-114`), and every tool's description and input schema (`plugin_request.rs:130-144`).
  This is memory/CPU, not model tokens.
- After the hook: the returned `system`/`messages` replace the request's (`plugin_request.rs:146-151`),
  generation options are split from provider options (`plugin_request.rs:152-156`), and tools are
  matched back by identity then name; tools a hook invented are dropped (`plugin_request.rs:157-180`).
- Stored message metadata is stripped before the provider sees it (`plugin_request.rs:187-188`).
- `session.http.request/response` wrap every HTTP exchange (`plugin_request.rs:306-407`); the
  WebSocket hooks wrap the session socket (`plugin_request.rs:409-483`).

---

## B. Context management

### B1. System prompt assembly (`prompt.rs` + `assets/prompt/system/`)

What it does:

- The base is the agent's own `system` when set, else the rendered default prompt
  (`crates/rally-core/src/prompt.rs:55-59`). Only when there is no agent system prompt are the
  model-family hooks applied (`prompt.rs:60-76`): `gpt` → `gpt.txt` or `gpt-astra.txt` (replace),
  `claude` → `anthropic.txt` (append), `kimi`, `trinity`, `muse` → `meta.txt` with `{{MODEL_NAME}}`
  (replace).
- Then a model identity block (name, provider id, model id) (`prompt.rs:77-80`), the instruction
  baseline, and the fixed session-move guidance (`prompt.rs:81`, text at `prompt.rs:106`).
- `${OPENCODE_TOOL_GUIDANCE}` is replaced once with lines for shell/write/edit when those tools are
  advertised (`prompt.rs:21-34`).
- `system_request` tags the baseline part with the per-source rendered text as metadata for hooks
  (`prompt.rs:87-102`); protocols do not send the metadata.

Token costs (DERIVED from the asset sizes, `wc -c assets/prompt/system/*.txt`):

| asset | bytes |
|---|---|
| `default.txt` | 756 |
| `anthropic.txt` | 300 |
| `gpt.txt` | 2,572 |
| `gpt-astra.txt` | 3,825 |
| `kimi.txt` | 8,701 |
| `meta.txt` | 7,853 |
| `trinity.txt` | 7,684 |

So the family prompt alone ranges from ~75 to ~2,200 tokens, and it is only used when the agent has no
system prompt of its own (`prompt.rs:56-76`).

Gaps:

- The estimate that sizes the output limit does **not** include the family prompt or the identity block:
  `base_system` uses only the base prompt and `loaded.initial` (`crates/rally-core/src/compaction.rs:746-752`),
  while the real request adds them (`prompt.rs:77-81`).
- `default.txt:1` brands the agent as "running in OpenCode"; `AGENTS.md:39-41` says rally's user-facing
  text must say upstream/rally, never another tool's brand.
- `default.txt:5` (also `gpt.txt:5`, `gpt-astra.txt:5`) tells the model that `<system-reminder>` blocks
  are harness instructions, but the harness emits `<system-update>` (`prompt.rs:6-10`);
  `<system-reminder>` is only ever mentioned in tests (`crates/rally-core/src/host.rs:2696`, `2826`).
  See E.

### B2. Instruction discovery, epochs and updates

Discovery:

- `discover` walks from the session directory up to `$HOME` when under home, else the project root
  (`crates/rally-core/src/discovery.rs:73-78`). It reads the global `AGENTS.md` (or `~/.claude/CLAUDE.md`
  when `instructions.claude`), every project `AGENTS.md`/`CLAUDE.md` in the ancestors
  (`discovery.rs:79-123`), then configured `instructions` entries (files, globs, `~/`, URLs)
  (`discovery.rs:124-148`). Duplicate paths keep their first position (`discovery.rs:156-163`).
- Instruction files are read whole, with no size cap (`discovery.rs:54-67`). One very large AGENTS.md
  is sent in full in the system baseline.
- URL instructions are fetched at config load and on reload, 5 s timeout, 4 at a time, last good copy
  kept (`discovery.rs:287-320`; `runner.rs:502-503`).
- Nested AGENTS.md are loaded on `read` of a path inside the location (`crates/rally-tools/src/tools/read.rs:798-824`,
  `922-927`) and published as a synthetic message (`crates/rally-core/src/host.rs:101-145`).
  The dedupe scans **all stored messages** of the session (`host.rs:103-125`), while
  `docs/spec/03-session-agent-loop.md:830` says "current history". After a compaction the synthetic
  message may no longer be in the model's window, yet its paths are still deduped and never re-injected.
- Skills are discovered from `<dir>/skill`, `<dir>/skills`, configured items and compatibility roots
  (`crates/rally-config/src/sources.rs:422-458`); the skill listing in the prompt includes every
  eligible skill's id, name and full description (`instructions.rs:291-320`; filtering at
  `runner.rs:738-745`).

Epochs and updates:

- Each source is canonical-JSON hashed; a delta of changed keys is committed as
  `InstructionsUpdated` with rendered text, and blobs are stored once (`instructions.rs:100-138`;
  `instruction_state.rs:88-136`).
- The baseline is rendered into the system prompt (`runner.rs:816-817`, `895-900`,
  `instruction_state.rs:139-151`); updates become `Message::System` rows in the transcript
  (`crates/rally-core/src/lower.rs:362`), rendered by `render_update` (`instructions.rs:156-171`).
- Agent instructions are the last source so a switch does not invalidate the others' hashes
  (`runner.rs:623-626`). Source order is codemode, MCP, reference, skill, discovery, date, environment,
  agent, entries (`runner.rs:627-634`, `772-791`).
- Instruction updates are wrapped by `prompt::system_update` (`prompt.rs:6-10`) for agent text
  (`instructions.rs:383-385`, `429-441`). On the AI SDK path the protocol wraps the system message
  text **again** (`crates/rally-ai/src/aisdk.rs:291-303`), so an agent instruction update becomes
  `<system-update>\n&lt;system-update&gt;…` (escaped inner tags, `crates/rally-ai/src/protocols/shared.rs:128-135`).
  Anthropic does the same when it cannot send a native system update
  (`crates/rally-ai/src/protocols/anthropic_messages.rs:588-605`); the Responses protocol sends the raw
  text as a developer message (`crates/rally-ai/src/protocols/open_responses.rs:309-319`).

Token costs: every AGENTS.md file, every skill description, every MCP server instruction and the
CodeMode catalog is part of the baseline of every request until a compaction supersedes it. The
CodeMode catalog is the only one with a budget (B/C below).

### B3. History read and lowering (`history.rs`, `lower.rs`)

- History starts at the newest completed compaction the target model can replay
  (`crates/rally-core/src/history.rs:66-88`, `119-151`). Native windows replay only on the model that
  made them (`history.rs:49-63`); a malformed window is skipped by walking to an earlier checkpoint
  (`history.rs:126-131`).
- Kept messages referenced by `metadata.keepID` are re-read and re-joined into `<recent-context>` on
  every load (`history.rs:153-185`; `crates/rally-core/src/recent_text.rs:12-17`).
- A seeded child (`metadata.seed`) prepends the parent's prefix up to `seq`, retired once the child has
  its own compaction (`history.rs:187-220`, `224-234`).
- Rows that fail to decode are **dropped with a warning** (`history.rs:106-115`;
  `crates/rally-storage/src/session.rs:114-133`): a corrupt message quietly shrinks the context.
- Lowering converts every stored message again per step (`crates/rally-core/src/lower.rs:328-403`).
  It replays a failed assistant cut at its last local call that ran (`lower.rs:194-210`), drops
  reasoning when the model changed (`lower.rs:237-265`), and turns a summary compaction into a
  `<conversation-checkpoint>` user message (`lower.rs:377-396`).
- The only content dedupe is identical image payloads inside one user message
  (`lower.rs:106-125`). Repeated tool calls or repeated reads are not deduped anywhere.

Gaps: `history::load` has no pagination; the whole window since the last compaction is read and decoded
per step (`history.rs:92-116`, called from `runner.rs:815`).

### B4. Token estimation and context measurement (`compaction.rs`)

- `token_estimate` is `(UTF-16 units + 2) / 4` (`crates/rally-core/src/compaction.rs:250-257`). It has
  no tokenizer and no per-script adjustment: CJK text (1 UTF-16 unit per char) is estimated at 4 chars
  per token, while real tokenizers produce roughly one token per CJK char. The formula is exact for
  ASCII-ish prose only.
- Media is a flat 1,500 (image) / 2,000 (PDF) tokens regardless of bytes (`compaction.rs:263-272`),
  while `read` can ingest up to 20 MiB of media per file (`crates/rally-tools/src/tools/read.rs:17`,
  `317-322`).
- Tool cost counts name + description + input schema JSON (`compaction.rs:304-317`).
- `estimate_prompt_view` anchors on the newest assistant message **of the same provider** with a
  non-zero prompt and no error (`compaction.rs:368-373`); measured = input + cache read + cache write +
  output + reasoning of that message (`compaction.rs:419-429`), plus a text estimate of everything after
  it. Same provider is the only check here, so an anchor produced by a different model of the same
  provider is trusted (the stricter model/variant/agent check exists only in compaction's own
  `measured_prompt`, `compaction.rs:990-1007`).
- `runner.rs:916` feeds this into `output_limit`. `compaction.rs:1350` and `1476` recompute it again in
  the same step for the due check and the precompute check (up to three full lowerings per step).

Gaps, all provable from the code:

- The estimate omits the model-family prompt and identity block (`compaction.rs:746-752` vs
  `prompt.rs:77-81`).
- `estimate_tools` builds definitions with `DefinitionContext::default()` (`runner.rs:878-885`), so it
  counts `patch` even when the request swaps it for `edit`/`write`, and counts the shell description
  without the resolved shell name, the subagent tool without the agent list and web search even when
  disabled. The test at `crates/rally-core/tests/compaction.rs:856-863` asserts exactly this divergence.
- The estimate is computed before `session.context` hooks run (`runner.rs:916-917` then `1722`), so
  hook-added messages/tools are not in the output-limit calculation.
- The step-limit assistant message (`runner.rs:903-905`) is added after the estimate.

### B5. Compaction: triggers, sizing, delivery

Triggers:

- Automatic, before every primary request (`runner.rs:1709`), only when
  `compaction_due` says the estimate reaches the ceiling (`compaction.rs:1293-1315`, `1348-1353`).
- Overflow, once per step, when the provider rejects the context (`crates/rally-core/src/step.rs:402-410`;
  `runner.rs:1800-1814`, `1892-1895`).
- Manual `/compact` through the inbox (`runner.rs:1094-1102`, `1131-1161`; `session.rs:248-254`).
- Settings default to `auto: true`, `keep: 15_000`, `background: true` (`compaction.rs:228-244`).

Sizing:

- Ceiling = window − max(15 % of window, 16k) (`RESERVE_SHARE`, `RESERVE_MIN`,
  `compaction.rs:54-59`, `344-357`); a configured `buffer` overrides it when smaller than the window.
- The summary request is the normal request (same system, tools and headers, so it can reuse the
  prompt cache; `compaction.rs:1-10`, `938-984`, `1193-1194`) plus the summary prompt, then a nudge
  retry if the reply does not fill the template (`compaction.rs:1065-1098`).
- `summary_room` keeps 16k for the summary (`compaction.rs:359-364`); `fit_output` lowers the output
  limit to the room left, with a 32k floor (`compaction.rs:63`, `698-716`).
- If the whole conversation does not fit, `flatten_and_drop_oldest` turns it into text and shortens
  exchanges oldest-first through five levels (`compaction.rs:64-72`, `543-696`). The flattened request
  has no tool definitions (`compaction.rs:691`) and no reasoning/media.
- Room for the flatten target is `target − estimate(system + lead) − estimate(note)`
  (`compaction.rs:657-661`): tools are passed as `&[]`, while the spec formula the code ports
  (`docs/spec/03-session-agent-loop.md:1362-1364`) subtracts tools too. The same `target` is also used
  to decide whether the un-flattened `history` (which **does** carry tools) fits
  (`compaction.rs:1138`), so the two uses disagree about counting tools.
- A rejected request is retried as text and with shrink steps 0.85/0.7/0.5/0.35 of the first rejected
  size (`compaction.rs:52-53`, `1100-1186`).
- Overflow compaction aims at 85 % of the current estimate (`compaction.rs:1364-1366`).
- Native compaction is refused with `provider.unsupported-operation` (`compaction.rs:16-19`,
  `1065-1070`, `1355`).

Background summaries (`Engine::precompute`, `compaction.rs:1448-1567`):

- Starts within `PRECOMPUTE_LEAD` (60k tokens) of the ceiling, capped at half the cycle's room
  (`compaction.rs:77-80`, `1479-1487`), only if the latest response's cache still has 30 s to live
  (`CACHE_MARGIN`, `compaction.rs:83-84`, `1518-1523`), the anchor is from the same model/variant
  (`compaction.rs:1514-1517`), and the context has a measured anchor after index 0
  (`compaction.rs:1489-1495`).
- It summarizes only the prefix up to the anchor (`compaction.rs:1531`), off the critical path
  (`compaction.rs:1535-1553`), keeps one held summary per session (`compaction.rs:1497-1513`), and
  gives up after 2 failures (`compaction.rs:89-90`).
- The held summary is swapped in at compaction time only if the tail since it is at most 40 % of the
  budget (`compaction.rs:85-88`, `854-858`, `1424-1446`).
- Its usage is billed as it arrives with `source: "compaction"` (`compaction.rs:923-936`) and added to
  the compaction message when used (`compaction.rs:1437-1440`).

Token cost: every background summary is a full extra request over the prefix (system + tools +
messages), even if the held summary is never used (it is billed either way, `compaction.rs:923-936`).
The cache helps only if the compaction model is the same as the session model; a `compaction` agent
with its own model gets a different cache.

### B6. Warming (`warming.rs`)

- Opt-in keep-alive pings after a real request, every `interval` until `duration` (default 30 min)
  (`crates/rally-core/src/warming.rs:29`, `106-154`). `"auto"` is 90 % of `cache.ttl`, else 4 min
  (`warming.rs:31-36`, `138-144`). A cache that outlives the window is not warmed (`warming.rs:146-148`).
- A ping is a full `session_generate`: the session's selected context plus the warming prompt as a
  user message, no output limit (`crates/rally-core/src/generate.rs:125-158`), recorded as `generate`
  usage and not written to history (`generate.rs:123-124`, `151-156`).
- Pings wait for a running request (`warming.rs:371-379`), stop when a ping reads less cache than it
  writes (`warming.rs:386-391`), and subagents are never warmed (`warming.rs:174-177`, `275-278`).
- Cost: up to ~7 pings per 30-minute window at the 4-minute interval, each re-sending the whole
  context (mostly cached if the cache is alive, a full cache write when it is not).

### B7. Shared cache (`shared_cache.rs`)

Process-wide cache for remote lists (Copilot models, Console config/skills), 10 min freshness,
concurrent callers join one load, transient failures retry 3 times (1/2/4 s), the last good value
survives a failure, entries unread for 24 h are dropped (`crates/rally-core/src/shared_cache.rs:16-26`,
`85-162`). Consumers: `crates/rally-core/src/copilot.rs:127`, `console_config.rs:486`, `617`.

### B8. Prompt-cache accounting

- Every session request (primary, compaction, title, generate) carries `x-opencode-session-id`,
  `x-session-affinity`/`X-Session-Id` = parent id, fork parent, else own id, plus a `prompt_cache_key`
  derived from it (`runner.rs:924-949`). A subagent therefore shares its parent's cache key
  (`runner.rs:927`, `947-948`).
- A cache policy object is sent only when the model or provider sets `cache.ttl`
  (`runner.rs:2613-2618`; `crates/rally-ai/src/catalog/resolve.rs:150-154`); otherwise the protocol
  default applies.
- Prefix stability is deliberate: instruction source order (`runner.rs:624-634`), the image cut that
  only moves every ~10 MiB (`prompt.rs:212-215`), and compaction sending the unchanged conversation
  before the summary prompt (`compaction.rs:3-10`, `1193-1194`).
- Cache read/write tokens are recorded from provider usage (`publisher.rs:210-222`) and counted in the
  cost (`usage.rs:55-68`). Compaction's precompute cycle size uses prompt tokens = input + cache read +
  cache write (`compaction.rs:77-80`, `860-863`, `1481-1485`).
- There is no cache-hit-rate metric beyond raw read/write tokens; nothing logs the estimated vs
  measured prompt of a request (`runner.rs:916-918` keeps it local).

---

## C. Tool discovery and output

### C1. Registry, snapshot and advertising

- `ToolOptions` derives `Default`, so `codemode` is **false** by default
  (`crates/rally-tools/src/tool.rs:18-38`), and the `Tool` trait's default `options()` returns
  `ToolOptions::direct()` (`tool.rs:490-492`). The field comment still says "`true` (default)"
  (`tool.rs:24-25`). Every built-in without an explicit `options()` override is therefore a direct
  (native) tool. MCP tools, machine tools, Console tools and MCP resource tools are the explicit
  CodeMode ones (`runner.rs:717-726`; `crates/rally-tools/src/tools/machine.rs:59-61`;
  `mcp_resource.rs:39-41`; `opencode.rs:210-218`).
- `Snapshot::snapshot` filters by whole-tool permission denial, splits direct vs CodeMode (when Code
  Mode is enabled), sorts direct tools by UTF-16 name and keeps CodeMode in registration order
  (`crates/rally-tools/src/registry.rs:171-203`). Without `execute`, CodeMode tools become direct too
  (`registry.rs:182-188`).
- `definitions` filters `advertised(ctx)` and appends `execute` last (`registry.rs:245-265`).
- The registry is rebuilt per step (`runner.rs:670-728`): config-driven removals (`todo`, image
  generation, plugin-disabled tools, automations, MCP events, Console watches), extra test tools, and
  the MCP servers' tools (`runner.rs:673-726`).
- Advertising conditions that shrink the list: `patch` vs `edit`/`write`
  (`crates/rally-tools/src/tools/patch.rs:26-30`, `323-325`;
  `edit.rs:481-483`; `write.rs:60-62`), web search when disabled
  (`crates/rally-tools/src/tools/websearch.rs:153`), and lead-only subagent control tools
  (`subagent_control.rs:111-113`, `220`).

### C2. Tool schema sizes (DERIVED)

Parsed each `crates/rally-tools/schemas/*.json` and measured `inputSchema` / `outputSchema` as
compact JSON:

- Sum of all input schemas: 18,949 bytes (~4.7k tokens at 4 chars/token).
- The schemas of tools that are direct by default (edit, image generate, glob, grep, patch, question,
  read, shell, skill, subagent, the ten `subagent_control_*`, the five `team_*`, todowrite, webfetch,
  websearch, write) sum to ~16.4 KB (~4.1k tokens) if every one were advertised at once.
- Largest: `subagent.json` input 3,501 bytes; `team_task_update.json` 1,532;
  `experimental_image_generate.json` 1,174; `shell.json` 903; `opencode_models.json` 909.
- Output schemas are **not** sent: `request_tool` drops `output_schema`
  (`runner.rs:2620-2625`), and `estimate_tool` counts only the input schema (`compaction.rs:304-317`).
  The full output schemas still exist on `ToolDefinition` (`crates/rally-tools/src/tool.rs:40-54`)
  and in the schema files (e.g. `read.json` output 985 bytes).
- Descriptions add more: the `execute` description alone is `crates/rally-codemode/src/execute_tool.rs:15-23`
  (8 lines), and every schema tool has its own description string.

### C3. CodeMode catalog (`codemode.rs`, `rally-codemode/src/catalog.rs`)

- Inventory: the snapshot's CodeMode tools and namespaces are turned into a tree
  (`crates/rally-core/src/codemode.rs:108-143`) by building a CodeMode runtime with a host that cannot
  run anything (`codemode.rs:145-155`, `219-240`).
- The catalog is an instruction source keyed `core/codemode` (`codemode.rs:23`, `250-278`); it is
  removed when `execute` is disabled (`codemode.rs:252-256`).
- Summary budget: 2,000 "tokens" (chars/4) inline (`catalog.rs:61-64`), filled round-robin one listing
  per namespace per round (`catalog.rs:155-214`); pinned tools are always listed
  (`catalog.rs:184-186`, `230-235`). Descriptions in listings are first-line only, cut to ~500 chars
  (`catalog.rs:61`, `126-132`).
- Updates are deltas when shorter than a restatement, with a 1,000-token budget shared across groups
  (`catalog.rs:66`, `315-388`, `340-341`).
- `catalog_summary` is defined but unused outside this file (`codemode.rs:242-248`; grep finds no
  other caller).

Token cost: up to ~2k tokens of catalog in the system baseline, plus up to ~1k per catalog change,
plus one `execute` tool definition (~700 bytes input schema + description).

### C4. `execute` tool (`rally-codemode/src/execute_tool.rs`)

- Output values are compact JSON to save tokens (`execute_tool.rs:72-79`), with warnings/logs appended
  as text (`execute_tool.rs:137-167`).
- Progress rows are throttled to one update per 100 ms with a trailing update
  (`crates/rally-core/src/codemode.rs:285-345`).
- Files returned by nested tools are re-emitted as base64 data URIs in the message content
  (`codemode.rs:540-547`), so media bytes travel inline.
- Nested tool results are not individually truncated; they are values inside the program. The outer
  `execute` result is truncated by the generic tool-output bound (`runner.rs:2234-2238`), which is the
  only byte bound on nested output.

### C5. `read` (`rally-tools/src/tools/read.rs`)

- Limits: 2,000 lines and 50 KiB per page (`read.rs:15-16`), 2,000-char line clamp
  (`read.rs:21-22`, `119-126`), 20 MiB media ingest (`read.rs:17`, `317-322`), 256 KiB first chunk
  (`read.rs:18`), 100 tail lines for an offset past the end (`read.rs:19-20`, `113-116`, `179-191`).
- Small files take the whole-file path only if ≤ 2,000 lines and ≤ 50 KiB (`read.rs:323-339`); otherwise
  it pages across 256 KiB chunks (`read.rs:346-388`).
- A file with one enormous line is read to EOF before the line is clamped: the page loop keeps
  reading until `text_page` can settle (`read.rs:212-214`, `346-388`). Memory/IO cost, not tokens.
- The read result always carries `metadata.truncated`, so the generic output bound is skipped
  (`read.rs:826-835`; `tool_output.rs:36-38`).
- The 50 KiB cap applies to the raw page text; line-number prefixes (`"{n}: "`) are added afterwards
  (`read.rs:501`), so the model-facing text exceeds 50 KiB (DERIVED: up to ~6 bytes × 2,000 lines).
- Directory listings are paged by entry count only (`read.rs:255-271`) with no byte cap, and they too
  skip the generic bound.
- The schema allows `limit: 0` (`crates/rally-tools/schemas/read.json`) while execute rejects it
  (`read.rs:893-895`); negative offsets are supported (`read.rs:96-116`, `1090-1137`) but not
  documented in the schema or description.
- The description mentions the 2,000-line default but not the 50 KiB cap (`read.rs:25`).
- Reading a path also injects nested AGENTS.md (B2).

### C6. `shell` (`rally-tools/src/tools/shell.rs`)

- Default foreground timeout 120 s (`shell.rs:21`, `399-400`); on timeout the command moves to the
  background instead of being killed (`shell.rs:510-518`, `559-563`).
- Output is captured as the last `max_lines`/`max_bytes` of the command's output file with a
  `[showing lines a-b of N; full output saved to <file>]` marker
  (`crates/rally-tools/src/shell/result.rs:289-361`); the full file is the daemon's output file.
- The result always sets `metadata.truncated` (`shell.rs:111-127`), so the generic bound is skipped
  (`tool_output.rs:36-38`); the two bounds are the same defaults (2,000 / 50 KiB).
- A backgrounded or timed-out command returns a notice plus `BACKGROUND_INSTRUCTION`
  (`shell.rs:26`, `131-156`, `305-312`) on every such result.
- Hourly cleanup keeps the output files of commands still running (`runner.rs:195-208`).
- Env: `TERM`, `OPENCODE_TERMINAL`, `AGENT`, `OPENCODE`, `AI_AGENT`, `OPENCODE_SESSION_ID`
  (`shell.rs:417-425`).

### C7. `grep` and `glob`

- Default limit 100 (grep `grep.rs:16`, `139`; glob `glob.rs:110`), fetched as limit + 1 to detect truncation
  (`grep.rs:147`, `156`; `glob.rs:111`, `118`), 30 s search timeout (`grep.rs:17`, `149`; `glob.rs:112`).
- Grep match lines are cut at 2,000 UTF-16 units and submatches at 100
  (`crates/rally-tools/src/ripgrep.rs:15`, `177-187`).
- Both put a `truncated` key in metadata (`grep.rs:176-178`; `glob.rs:122-124`), which makes the generic
  output bound skip them (`tool_output.rs:36-38`). There is no byte cap in either tool: a grep result
  can reach ~100 × 2 KB ≈ 200 KB of match text (DERIVED), and glob paths are unbounded per entry.

### C8. `skill` (`rally-tools/src/tools/skill.rs`)

- Loading a skill returns its full `SKILL.md` content plus up to 10 file names
  (`skill.rs:67-89`, `86`; output format `35-53`). There is no size cap on the content.
- MCP skills are approved per version (`skill.rs:114-123`) and their content is fetched from the
  server (`skill.rs:135-146`).
- The loaded content becomes a user message in history (`lower.rs:345-361`) and stays until
  compaction; there is no eviction mechanism.
- The always-present listing (id/name/description per skill) is in the system baseline
  (`instructions.rs:291-320`).

### C9. Generic output bound (`tool_output.rs`)

- Defaults 2,000 lines / 50 KiB (`tool_output.rs:11-12`), configurable via
  `tool_output.max_lines` / `max_bytes` (`crates/rally-tools/src/tool.rs:128-178`;
  `crates/rally-config/src/schema.rs:462-474`).
- Applied once per local tool call in `LocalTools::run` (`runner.rs:2199-2200`, `2234-2238`).
- Results that already declare `truncated` are returned untouched (`tool_output.rs:36-38`). This is why
  read/shell/grep/glob are not double-bounded, but it also means a tool that reports
  `truncated: false` opts out of the bound.
- Oversized text is written to `<data>/tool-output/tool_<12 hex>` and kept 7 days with hourly cleanup
  (`tool_output.rs:13-14`, `16-31`, `207-245`; scheduled at `runner.rs:195-208`).
- The preview is cut at the line/byte limit (`tool_output.rs:57-84`) and the marker is appended after
  the cut (`tool_output.rs:86-115`), so the final content can exceed `max_bytes` by the marker length.
- Nested CodeMode calls are bounded only through the outer `execute` result (C4).

---

## D. Observability

### D1. Usage and cost (`usage.rs`, `publisher.rs`)

- Provider usage becomes `TokenUsage` with `input = non_cached_input_tokens`,
  `output = visible output` (output − reasoning), `reasoning`, cache read/write
  (`crates/rally-core/src/publisher.rs:210-222`; `crates/rally-ai/src/types.rs:963-1007`).
- Cost prefers the endpoint's reported cost (a reported 0 is authoritative) and otherwise prices the
  tokens by catalog tier: `input`, `output + reasoning`, cache read, cache write, per million
  (`crates/rally-core/src/usage.rs:55-77`; tier chosen by input + cache read + write, `usage.rs:56-61`).
- Step usage rides on `StepEnded`/`StepFailed` (`step.rs:494-523`); title, generate and compaction use
  `UsageRecorded` (`crates/rally-core/src/title.rs:126`, `generate.rs:151-156`,
  `compaction.rs:923-936`), and the projector folds them into session totals
  (`crates/rally-storage/src/projector.rs:275`).

Gap: `provider_usage::query_records` reads only rows of `session_message` with `type = 'assistant'`
(`crates/rally-core/src/provider_usage.rs:611-649`). Usage recorded only as `UsageRecorded`
(compaction, generate/warming, title) is in the session totals but has no provider/model row, so
`rally usage` and the TUI `/usage` dashboard (both fed by the same record type:
`crates/rally/src/commands/usage.rs:31-47`; `crates/rally-backend/src/rally_usage.rs:1-32`;
`crates/rally-tui/src/api/mod.rs:272`) cannot attribute it. The two accounting surfaces (session footer
vs usage dashboard) can therefore disagree by exactly the auxiliary spend.

### D2. Provider usage aggregation (`provider_usage.rs`)

- `aggregate` groups records by provider → model → credential label, counts distinct sessions, and
  keeps providers with zero recorded usage if they are connected (`provider_usage.rs:246-352`).
- Fork double counting is avoided by a SQL filter on `session.fork_session_id` and time
  (`provider_usage.rs:611`, `623-625`).
- Cache savings are only computed when every contributing model has a known price; otherwise `None`
  so the UI shows `—` (`provider_usage.rs:354-377`; `rally.rs` sets `cache_savings: None` in
  `aggregate`, `provider_usage.rs:351`, filled by the TUI).
- Daily/hourly buckets include empty buckets and use a per-day DST-aware local timezone
  (`provider_usage.rs:472-561`).
- Live quota exists only for OpenCode Console (`provider_usage.rs:151-198`, `563-607`).

Potential accounting risk: Bedrock builds its inclusive input total as
`inputTokens + cacheRead + cacheWrite` but sets `non_cached_input_tokens = inputTokens`
(`crates/rally-ai/src/protocols/bedrock_converse.rs:625`, `636-647`). If Bedrock's `inputTokens`
already includes cache tokens, cost would double count the cached ones. Provider semantics are
UNKNOWN here.

### D3. Events and traces

- `StepEnded` carries finish, raw finish, native data, cost, tokens, snapshot and files
  (`step.rs:494-523`); `CompactionStarted/Ended/Failed` carry reason, model, cost and tokens
  (`runner.rs:1094-1102`; `compaction.rs:1243-1277`, `1382-1388`).
- The serving credential label is stamped on step start (`publisher.rs:257-259`; `runner.rs:1765-1768`).
- One trace root per drain (`runner.rs:1036-1041`), one span per compaction (`compaction.rs:1334-1338`),
  and the background summary runs in a span (`compaction.rs:1533-1535`). Tests:
  `crates/rally-core/tests/trace_roots.rs`.
- What is *not* recorded: the `(measured, estimated)` prompt size, the output limit chosen, the ceiling
  or the precompute trigger of each request. They are local variables (`runner.rs:916-918`;
  `compaction.rs:1350`, `1476`).

---

## E. Documentation vs code

| # | Documentation says | Code does | Evidence |
|---|---|---|---|
| 1 | `context.md:140`: the router is "opt-in through the `router` key" | On by default (`DEFAULT_ENABLED = true`) | `crates/rally-core/src/router.rs:287-312`, `324-346`; `docs/USAGE.md:166` agrees with the code |
| 2 | `context.md:172-174`: "known gap: credential selection is the store's `active` row, not per session" | A session binding exists in kv and wins over the active row; active is only the fallback | `crates/rally-core/src/models.rs:997-1031`; `runner.rs:1269-1278`, `1385` |
| 3 | `context.md:245-246`: team board tools "advertised only to a task root" | Advertised to every session (module comment says so) | `crates/rally-tools/src/tools/team.rs:17-20` (no `advertised` override in the file) |
| 4 | `assets/prompt/system/default.txt:5` (and gpt/astra): `<system-reminder>` blocks are harness instructions | The harness emits `<system-update>` | `crates/rally-core/src/prompt.rs:6-10`; `crates/rally-ai/src/protocols/shared.rs:132-135` |
| 5 | `AGENTS.md:39-41`: rally's own text says upstream/rally, never another tool's brand | `default.txt:1` says "running in OpenCode" | `assets/prompt/system/default.txt:1` |
| 6 | `docs/spec/03-session-agent-loop.md:799-801`: only AGENTS.md, no CLAUDE.md, config `instructions` never consumed | Both are implemented | `crates/rally-tools/src/tools/read.rs:784-796`; `crates/rally-core/src/discovery.rs:73-164`; `crates/rally-config/src/discovery.rs:70-76` |
| 7 | `docs/spec/03-session-agent-loop.md:1198`: reserve = 10%, 16k only when window ≥ 32k | 15%, 16k when window ≥ 32k | `crates/rally-core/src/compaction.rs:54-59`, `344-357` |
| 8 | `docs/spec/03-session-agent-loop.md:489-491`: compaction output = min(model, 32k) | No compaction cap | `crates/rally-core/src/prompt.rs:113-124`; test `prompt.rs:270-280` |
| 9 | `docs/spec/03-session-agent-loop.md:1352`: after rejection steps are 0.7/0.5/0.35 | 0.85/0.7/0.5/0.35 | `crates/rally-core/src/compaction.rs:52-53` |
| 10 | `docs/spec/03-session-agent-loop.md:1362-1364`: flatten room subtracts system + tools + lead | Subtracts system + lead only | `crates/rally-core/src/compaction.rs:657-661` |
| 11 | `docs/spec/03-session-agent-loop.md:830`: nested-instruction dedupe against "current history" | Against all stored messages | `crates/rally-core/src/host.rs:103-125`; `crates/rally-storage/src/session.rs:114-133` |
| 12 | `crates/rally-tools/src/tool.rs:24-25`: `codemode: true` is the default | The derived default is `false`, and the trait default is `direct()` | `crates/rally-tools/src/tool.rs:18-38`, `490-492` |
| 13 | `crates/rally-tools/schemas/read.json`: `limit` minimum 0 | `limit: 0` is rejected | `crates/rally-tools/src/tools/read.rs:893-895` |
| 14 | `read` description: 2,000-line cap | Also a 50 KiB cap, unmentioned | `crates/rally-tools/src/tools/read.rs:16`, `25`, `196-208` |
| 15 | `context.md:156-158` slots = 5, `context.md:166-167` quota cache 60 s / 15 s | Matches | `crates/rally-core/src/scheduler.rs:38`, `41-45` |
| 16 | `context.md:67` / `AGENTS.md:274-275` "18 crates" | 18 crate directories | `ls crates` (DERIVED) |

Note on docs/spec: it is a porting reference of an older upstream (it still says 10 % reserve and a
32k compaction cap), so items 6-11 are drift between that reference and the 2.3.x code, not
necessarily bugs. Items 1-5 and 12-14 are inconsistencies in rally's own docs/comments.

---

## F. Limits and gaps (consolidated, all provable)

Context and estimation:

1. No tokenizer: UTF-16 length / 4, no script awareness (`compaction.rs:250-257`) — CJK is underestimated.
2. Media estimated flat (1,500 image / 2,000 PDF) regardless of bytes (`compaction.rs:263-272`; `read.rs:17`).
3. Estimate omits family prompt, identity block, step-limit message and post-hook changes
   (`compaction.rs:746-752`; `runner.rs:903-917`).
4. `estimate_tools` uses pre-hook, default-context definitions (`runner.rs:878-885`).
5. Anchor validity only checks provider, not model (`compaction.rs:368-373` vs `990-1007`).
6. Flatten room ignores tools while the history fit check counts them (`compaction.rs:657-661`, `1138`).
7. Up to three full prompt estimates per step (`runner.rs:916`; `compaction.rs:1350`, `1476`).

Instruction and history growth:

8. AGENTS.md, skill descriptions, skill content and MCP instructions have no size budget
   (`discovery.rs:54-67`; `instructions.rs:291-320`; `skill.rs:67-89`).
9. Nested instruction dedupe survives compaction and may never re-inject (`host.rs:103-125`).
10. A message that fails to decode is silently dropped (`history.rs:106-115`).
11. Full history is re-read and re-lowered every step (`runner.rs:815`, `1179`; `history.rs:92-116`).

Tool output:

12. `read`'s final text exceeds its 50 KiB cap by line prefixes (`read.rs:501`).
13. Directory listings have no byte cap (`read.rs:255-271`).
14. `grep`/`glob` opt out of the generic bound via `metadata.truncated`, with no byte cap of their own
    (`grep.rs:176-178`; `glob.rs:122-124`; `tool_output.rs:36-38`); grep can reach ~200 KB (DERIVED).
15. The generic marker is appended after the cut, so content can exceed `max_bytes`
    (`tool_output.rs:57-115`).
16. A tool that reports `truncated: false` is exempt from the generic bound (`tool_output.rs:36-38`).
17. Nested CodeMode tool output is bounded only by the outer `execute` result (`codemode.rs:446`;
    `runner.rs:2236`).
18. A huge single-line file is fully read before clamping (`read.rs:212-214`, `346-388`).
19. `read` media data URIs expand ~4/3 and are never evicted (only images have a budget,
    `prompt.rs:195-259`).

Runtime and cost:

20. Background summaries are billed even if never used (`compaction.rs:923-936`, `1497-1513`).
21. Warming pings spend a full context request each interval (`warming.rs:362-395`;
    `generate.rs:125-158`).
22. Retries re-send the whole request (`step.rs:423-457`; `retry.rs:76-102`).
23. Subagents share the parent's prompt cache key (`runner.rs:927`, `947-948`).
24. Auxiliary usage is missing from the per-provider usage report (`provider_usage.rs:611-649`).

Robustness:

25. First-time instruction initialisation fails if any source is `Unavailable` (`instructions.rs:109-116`;
    `discovery.rs:116-119`), while later updates skip it.
26. Output-limit streak can span a compaction (`runner.rs:1936-1952`).
27. Agent instruction updates are double-wrapped on the AI SDK path and on Anthropic's non-native path
    (`aisdk.rs:291-303`; `anthropic_messages.rs:588-605`; `prompt.rs:8-10`).

---

## G. Tests reviewed (relevant to these areas)

- `crates/rally-core/tests/compaction.rs` — `token_estimate_rounds_like_js`, `ceiling`,
  `summary_room_leaves_reserve_for_the_summary`, `clip_keeps_head_and_tail_code_points`,
  `fit_output_lowers_limit_to_room_left`, `estimates`,
  `estimate_prompt_anchors_on_measured_response`, `prompt_verbatim`, `filled_template_detection`,
  plus the end-to-end test at `:820-899` that asserts `estimate_tools` counts `patch` while the request
  drops it (`:856-863`).
- `crates/rally-core/tests/compaction_background.rs` (`scenarios`, `measured_and_background_compaction`),
  `compaction_window.rs` (`compaction_requests_near_the_window`, including the tool-less flattened
  request and the 1,024-token floor at `:306-315`), `output_limit.rs` (`continues_after_output_limits`).
- `crates/rally-core/tests/instructions.rs` (`initial_then_update`), `history.rs`
  (`rebuilds_kept_text_from_keep_id_and_forks_rebuild_it_too`, native-window tests),
  `warming.rs` and `warming_engine.rs`, `session_generate.rs`, `codemode*.rs`, `account_scheduler.rs`,
  `account_slots.rs`, `failover.rs`, `turn_config.rs`, `trace_roots.rs`.
- Inline unit tests: `crates/rally-tools/src/tool_output.rs:247-461`,
  `crates/rally-tools/src/tools/read.rs:932-1616`, `shell.rs:598-684`, `grep.rs:182-206`,
  `glob.rs:128-150`, `skill.rs:234-375`; `crates/rally-codemode/tests/catalog.rs`;
  `crates/rally-core/src/prompt.rs:261-396`; `compaction.rs` unit tests (`cost`, `summarize`, `deliver`).

---

## H. UNKNOWN (not verifiable from the code read)

- How each provider tokenizes text, PDFs and images; whether the /4 estimate is high or low for a given
  language (the flat media estimate's accuracy).
- Whether Bedrock's `inputTokens` includes cache tokens (`bedrock_converse.rs:625`, `640-642`).
- Whether the double `<system-update>` wrapping is intended upstream behaviour or an accident.
- Whether the output-limit streak crossing a compaction is reachable in practice.
- Subagent backend/seed semantics (`subagent_backend`, `subagent.rs`) — outside this audit's file list.
- TUI rendering of usage views beyond the data types (`rally-tui/src/ui/usage_view.rs` was only
  skimmed for its data flow).
- The upstream version each `docs/spec/*.md` file describes; I treated it as a porting reference, not
  as current rally documentation.
