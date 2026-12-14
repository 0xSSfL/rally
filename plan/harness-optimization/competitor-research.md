# Competitor research: harness mechanisms

This document compares the harness mechanisms of fourteen coding and general-purpose
agents, plus six paper and benchmark records, organised by mechanism rather than by
product. It is written for the harness-optimization effort: every entry ends with a
verdict about whether rally should adopt, adapt, experiment with, defer or reject the
idea. It is not a survey of features or marketing; it keeps only the mechanisms a
coding harness actually has to implement.

**Sources and access date.** The document is built from the two research tracks in
this folder, [research-a.md](notes/research-a.md) and
[research-b.md](notes/research-b.md). They read primary sources: official
documentation sites, official repositories, and arXiv or OpenReview papers. Every
source was accessed on **2026-12-10**, and the date is repeated on each entry. No
secondary blog post is the basis of a claim.

**Attribution rule.** Every benchmark number below belongs to the project or paper
that reported it. None of them is rally's result. rally has not been evaluated on
these benchmarks in this document, and a number must never be repeated as if it
were.

**Evidence quality.** The three kinds of evidence are not equal. Vendor
documentation describes what a product does, not what it achieves. Engineering posts
are internal experiments at one company, usually without a benchmark. Papers are
peer-reviewable but still have limitations, quoted where they matter. Anything that
could not be verified is marked **UNKNOWN** rather than guessed.

**Verdict legend.**

| Verdict | Meaning |
|---|---|
| **Adopt** | The mechanism fits rally's constraints and should be implemented largely as described. |
| **Adapt** | The idea is right but must be reshaped for rally's architecture, data rules or existing features. |
| **Experiment** | Plausible, but value or cost is unproven; prototype behind a flag and measure before defaulting. |
| **Defer** | Valuable but blocked on a prerequisite (a memory product, an eval harness, a sandbox) or too costly now. |
| **Reject** | Conflicts with rally's requirements, or the evidence says the cost outweighs the gain. |

**Related plan documents.** [README.md](README.md) ·
[current-state-audit.md](current-state-audit.md) ·
[target-architecture.md](target-architecture.md) ·
[optimization-workstreams.md](optimization-workstreams.md) ·
[benchmark-and-evaluation.md](benchmark-and-evaluation.md) · [roadmap.md](roadmap.md) ·
[risk-register.md](risk-register.md) · [open-decisions.md](open-decisions.md)

---

## 1. Context assembly and compaction

Every harness here assembles context the same way in the large (system prompt,
instructions, tool definitions, history) and differs in the small: what is deferred,
what is reloaded after a summary, and where the summary lives. The entries run from
"a contract around compaction" to "the log is the source of context".

### Claude Code — compaction with an explicit reload contract

- **Mechanism.** Before the first prompt, Claude Code loads the system prompt,
  `CLAUDE.md` (or `AGENTS.md` in its place), auto memory, MCP tool *names* and skill
  *descriptions*. As it works, file reads, path-scoped rules matching a touched file
  and hook output accumulate. On `/compact` or the automatic pass, the conversation
  is replaced by a structured summary, and then a documented list is reloaded from
  disk rather than trusted to the summary: project-root `CLAUDE.md` and unscoped
  rules, auto memory, skill descriptions, a fresh git-status snapshot, the plan-mode
  plan, path-scoped rules and nested `CLAUDE.md` files on demand, up to five recently
  modified files, invoked skill bodies under per-skill and total token limits. Running
  background commands and subagents are re-announced, and `compact` hooks re-run.
- **Source.** <https://code.claude.com/docs/en/context-window> (accessed 2026-12-10).
- **Tradeoff.** The docs say detailed early instructions "may be lost" in the
  summary; path-scoped rules and nested `CLAUDE.md` files are summarized away because
  they live in message history. Repeated auto-compaction can thrash, and it stops
  after a few attempts instead of looping. Users can set the trigger, compact with a
  focus, or compact a range through `/rewind`.
- **Rally: Adapt.** rally already compacts, but it has no written contract for what
  is reloaded from disk, what is re-attached with a budget and what is deliberately
  dropped; AGENTS.md and skills are exactly the disk-backed context that deserves
  one.

### Hermes Agent — dual-layer compression anchored on provider usage

- **Mechanism.** Two independent layers: gateway session hygiene at a fixed 85% of
  context as a safety net, and an in-loop `ContextCompressor` at 50% by default
  (configurable per model). The compressor asks a *usage anchor* first: the provider's
  last prompt/completion counts plus a rough estimate of only the messages appended
  since, persisted on the session row so it survives restarts. It then runs four
  phases: prune old tool results without an LLM; choose boundaries aligned to
  tool-call/result groups; generate a structured summary (Goal, Constraints, Progress,
  Key Decisions, Relevant Files, Next Steps, Critical Context) with an auxiliary
  model; assemble head + summary + tail, sanitising orphaned tool pairs. Later
  compactions *update* the previous summary instead of starting over. `in_place`
  rewrites the live message list under the same session id and soft-archives the
  pre-compaction turns so they remain searchable.
- **Source.** <https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching>
  (accessed 2026-12-10).
- **Tradeoff.** The summary model must have a window at least as large as the main
  model's, or middle turns are dropped *without* a summary. Estimates remain in
  several paths. Summary calls can stall; a 60/300/900 s cooldown stops re-firing,
  and repeated stalls fall back to a deterministic summary. Compression is lossy: the
  model sees only the summary, even though the archive stays searchable.
- **Rally: Adopt.** Deterministic pruning before an LLM summary, tool-pair-aligned
  boundaries and an updateable summary fit rally's existing compaction engine, and the
  "summary model window" failure is a concrete bug rally should guard against.

### OpenClaw — checkpoint compaction with a fixed schema and a memory flush

- **Mechanism.** As context fills, older history is replaced by **one checkpoint**
  while recent messages stay verbatim; the full conversation stays saved and only the
  model-visible view changes. The checkpoint uses fixed headings in order: Goal,
  Pending asks, In progress, Next, Done, Decisions, Constraints, Exact identifiers,
  Unverified. The request states a 6,000-token budget and a reply more than 50% over
  is sent back for a rewrite. Later compactions update the checkpoint in place; user
  messages are kept word for word and cited by message number. `keepRecentTokens`
  defaults to 20,000. It triggers before a request at `min(85% of window, window −
  output reserve)`, on `/compact [focus]`, once after a provider "too large"
  rejection, and after an idle cache expiry for sessions of 150k tokens or more. A
  memory-flush turn can run before compaction, and a failed compaction writes nothing.
- **Source.** <https://docs.openclaw.ai/concepts/compaction> (accessed 2026-12-10).
- **Tradeoff.** Summaries lose detail. OpenClaw marks a checkpoint `qualityDegraded`
  when headings are incomplete, messages were omitted to fit, or history was already
  outside context, and shows a warning. Compaction costs a model call and can be
  wrong; keeping everything costs money on every request instead.
- **Rally: Adopt.** A fixed schema, an explicit budget with a rewrite rule, verbatim
  user messages and a degraded flag are all testable improvements over free-form
  summarization.

### DeepSeek Harness — the append-only log is the only source of model context

- **Mechanism.** The session log is explicitly "the source of the context the model
  sees"; `deriveMessages()` projects model history from it. Durable `SessionEvent`s
  (`turn/*`, `step/*`, `system/message`, `user/message`, `assistant/message`,
  `assistant/attempt`, `tool/*`) are appended and broadcast. Each
  `assistant/message` embeds the exact timed stream that produced it, while
  `assistant/attempt` retains failed or retried attempts *without* adding model
  history. Fork, resume, transcripts, telemetry and persistence all derive from
  these settlements. The project rule is "**model-visible means logged**": every
  model request must be reconstructable from the log, so new model-visible inputs
  require session events, and plugins that change message content register pure
  message projections.
- **Source.** <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md>
  (accessed 2026-12-10).
- **Tradeoff.** A log that reconstructs everything grows, and migrations are a
  permanent burden the project invests heavily in. Anything the model saw but that
  was not logged counts as a bug, which is strict discipline for plugin authors.
  Compaction must itself be expressed as log events.
- **Rally: Adopt.** rally's SQLite event store already has the shape. The invariant is
  a good schema test: if the TUI can show something the model saw but the log cannot
  replay it, resume and fork are already broken. Separating message history from
  attempt diagnostics is directly useful.

### DeepSeek Harness — compaction as an event with a lock and a shadowed range

- **Mechanism.** Compaction is an optional capability seam, not part of the agent-loop
  spine: a service definition, a provider and a human consumer (`/compact`). It adds
  three log-only events: `compaction/start` (acquires a log-recorded lock),
  `compaction/summary` (summary, optional raw provider output and usage, shadowed
  range and sequence numbers, shadowed token count, provider/model) and
  `compaction/end` (releases the lock, records an error). The summary rides on a
  separate `user/message` with `surfaceOp: replace(startSeq, endSeq)`, because only
  message-producing events reach the model. A crash leaves a detectable orphaned
  `start` rather than a false `end`. Before range selection, an optional tool-result
  pruner deterministically replaces over-budget text middles, keeping rich blocks and
  citing the shadowed node. Region boundaries preserve tool-call/result pairing, not
  whole turns.
- **Source.** <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md>
  (accessed 2026-12-10).
- **Tradeoff.** A single oversized retained unit or request envelope cannot be
  repaired by surface compaction. Summaries are lossy, mitigated by keeping the
  original events shadowed so replay can recover them. The lock/orphan machinery only
  pays off once crashes and concurrent compaction are real.
- **Rally: Adopt.** Expressing compaction as events with a lock and an explicit
  shadowed range, rather than a destructive rewrite, maps cleanly onto rally's SQLite
  transactions; pruning cheap tool results before paying for a summary is the
  cheapest part to borrow.

### OpenHands SDK — the condenser as a persisted event

- **Mechanism.** `CondenserBase` defines a `condense(view)` contract. `RollingCondenser`
  triggers when the event count exceeds `max_size` (default 120), keeps the first
  `keep_first` events (default 4) and the most recent events, and summarizes the
  middle with an `LLMSummarizingCondenser` (often a cheaper model). The output is not
  a mutated history but a **`Condensation` event** carrying `forgotten_event_ids`, the
  summary and a `summary_offset`. The agent appends it to the event log and ends the
  step; the next `View.from_events()` filters forgotten events and inserts the
  summary. A `CondensationRequest` event can request it manually after a
  context-window error, and a `PipelineCondenser` chains stages.
- **Source.** <https://docs.openhands.dev/sdk/arch/condenser> (accessed 2026-12-10).
- **Tradeoff.** Summary quality bounds what survives; an event-count threshold is
  only a proxy for tokens; each condensation is an extra model call and an extra
  step; preserving the head verbatim can be wasteful.
- **Rally: Adopt.** Making compaction a persisted event rather than an in-place edit
  preserves auditability and replay, which matches rally's event-sourced backend and
  its SQLite store.

### OpenHands SDK — the conversation view as a pure projection of events

- **Mechanism.** Everything in a conversation is a typed event (action, observation,
  user message, state update, condensation) appended to a log. The `View` is a
  derived, LLM-ready projection: `View.from_events()` applies condensation semantics
  (filter forgotten ids, insert summaries) and `events_to_messages()` converts to
  provider messages. LLM input is therefore always a pure function of the event log
  plus condensations.
- **Source.** <https://docs.openhands.dev/sdk/arch/overview> (accessed 2026-12-10).
- **Tradeoff.** The log grows without bound unless events are pruned or stored
  off-context; deriving a view on every step costs CPU and must stay deterministic;
  event-schema evolution needs migration care.
- **Rally: Adopt.** rally already stores sessions and events in SQLite. A strict
  "append events, derive the prompt" split is what makes replay, branching and
  compaction explainable after the fact.

### Pi — compaction as a summary entry in the session tree

- **Mechanism.** Compaction inserts a **summary entry** into the session tree.
  Subsequent model requests replace older messages with that summary, while the
  original entries remain in the tree untouched.
- **Source.** <https://pi.dev/docs/latest/how-pi-works> (accessed 2026-12-10).
- **Tradeoff.** Non-destructive compaction keeps history for audit but grows storage;
  the model sees only the summary, so lost detail must be recoverable another way.
- **Rally: Adopt.** It is the simplest correct implementation of "compaction changes
  the view, not the record", and rally can express it as a summary row that history
  loading references.

### Amp — utility models for the work around the agent

- **Mechanism.** Besides the main agent model, Amp routes supporting jobs to smaller
  or specialist models: analysing images, PDFs, audio and video; generating or
  editing images; naming threads; and **compacting the context of long
  conversations**. The user picks the main model and effort; the rest is routed.
- **Source.** <https://ampcode.com/docs/models-and-subagents> (accessed 2026-12-10).
- **Tradeoff.** More models to configure and authenticate, and quality depends on the
  router's choices; a bad compaction model degrades every long session.
- **Rally: Adapt.** rally is explicitly multi-provider and already has a separate
  compaction agent model option. Making the utility split explicit (compaction,
  titles, vision) keeps cost down without weakening the main loop.

### OpenClaw — predictable degradation for oversize requests

- **Mechanism.** The Codex runtime accepts at most 1,048,576 characters of text per
  turn. When a request is larger, the model sees the request's start and end (keeping
  instructions and untrusted-content markers) with a marker in the middle. If the run
  may read files on the same host, the complete request is saved as an inbound
  attachment `current-request.txt` and the model is told to search or read it before
  answering; otherwise the middle is simply cut. The transcript keeps the original
  request and the Gateway logs `current input oversize: chars=… budget=…
  action=attached|cut`.
- **Source.** <https://docs.openclaw.ai/concepts/agent-loop> (accessed 2026-12-10).
- **Tradeoff.** The docs admit smaller models can be unreliable at finding a fact that
  exists only in the attachment, and head/tail truncation silently removes middle
  content when the attachment path is unavailable.
- **Rally: Adapt.** rally targets many providers with different request-size limits,
  so "degrade predictably, keep the full text addressable, log the decision" is the
  right behaviour per provider, but the silent cut path should not be copied.

---

## 2. Deferred tool loading and tool search

Tool schemas are the largest static cost a harness controls. Two strategies appear:
keep the surface small (Pi, mini-SWE-agent), or keep it large but hide it behind a
retrieval bridge (Claude Code, Hermes). DeepSeek adds the third piece: whatever is
visible must be fixed for the step.

### Claude Code — deferred MCP tool schemas through tool search

- **Mechanism.** MCP tool *definitions* are deferred by default and loaded on demand
  through tool search, so until a tool is used only tool names and server
  instructions consume context. The context-window documentation's token table shows
  the intent: MCP tool names cost roughly 120 tokens at startup, versus the schemas
  that would otherwise be attached to every request.
- **Source.** <https://code.claude.com/docs/en/how-claude-code-works> (accessed
  2026-12-10).
- **Tradeoff.** Deferral trades static per-turn tokens for a lookup step: the model
  must decide it needs a tool it cannot fully see and spend a request discovering it.
  It also depends on the model writing a good query. The docs describe the savings,
  not a benchmark for the lookup cost.
- **Rally: Adapt.** rally has MCP support and the same problem: every connected
  server's schema sits in every request. A deferral layer with a small always-visible
  manifest is low risk, but the lookup cost should be measured before it defaults on.

### Hermes Agent — tiered, budgeted tool deferral

- **Mechanism.** When Tool Search is active, MCP and non-core plugin tools are removed
  from the model-visible array and replaced by three bridge tools: `tool_search(queries,
  limit?)`, `tool_describe(names)` and `tool_call(calls)`. Core built-ins stay eager
  unless explicitly deferred. Disclosure is tiered: tier 0 passes everything through;
  tier 1 is the bridge plus a name+description manifest that fits the budget,
  degrading per server to names-only; tier 2 is the bare bridge plus one line per
  server when even names exceed the budget. The budget is `min(threshold % of context,
  listing_max_tokens)` (defaults 5% and 4,000). Search is BM25 over tool name, server,
  description and parameter names with Snowball stemming; a result must contain the
  query's rarest token, and a relevance floor requires matching half of the answerable
  terms from four terms up. The catalog is stateless across turns, scoped to the
  session's toolsets, and `tool_call` unwraps the bridge so hooks, approvals and guards
  run against the real tool name.
- **Source.** <https://hermes-agent.nousresearch.com/docs/user-guide/features/tool-search>
  (accessed 2026-12-10).
- **Tradeoff.** The docs list the inherent costs: one or two extra round trips on
  first use; loaded schemas are cached as conversation history but never benefit from
  the system-prompt cache; the provider cannot validate deferred arguments natively;
  smaller models write worse search queries; editing toolsets invalidates the prompt
  cache. They also note the manifest exists because benchmarks showed models otherwise
  substituted visible core tools or declared a capability nonexistent.
- **Rally: Experiment.** This is the most detailed public design available and rally
  has MCP plus a growing catalog, but the documented failure modes (models ignoring
  hidden tools, extra round trips) mean it should be prototyped behind a flag and
  measured before defaulting.

### DeepSeek Harness — a scoped tool registry with a per-step snapshot

- **Mechanism.** `ctx.tools` is a scoped registry: tools register per agent scope,
  registries can include other registries, and a `ToolRestriction` applies an
  allow/deny filter over *inherited* tools while the restricting scope's own
  registrations stay exempt. Each scope selects a root registry; a native root exposes
  tools directly, while a PTC root exposes a single `run_code` entry and binds the
  other tools inside programs. Before each model step, the agent loop captures
  `getAll(agent)` as a `ToolStep`; the step declares exactly those tools, and calls to
  a tool added or replaced while the model is responding fail as `UNKNOWN_TOOL` until
  the next step. Execution runs through a shared pipeline with pre/post hooks, and a
  `ToolGuard` is a final monotonic policy that can only deny, never re-allow.
  Concurrency is opt-in per tool, and model-facing schemas are an explicit allowlist
  projection.
- **Source.** <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/tools.md>
  (accessed 2026-12-10).
- **Tradeoff.** Snapshotting at step granularity means a mid-response tool change is
  invisible until the next step, which is safe but can surprise. Composition failures
  (duplicate names, inclusion cycles) must be handled explicitly. Writing the typed
  schema DSL and output declarations is real per-tool work.
- **Rally: Adopt.** `rally-tools` needs exactly these properties: per-agent tool sets,
  subagent restriction, a guarded pipeline with pre/post hooks, and a stable
  declaration per request so the model cannot call a tool that appeared mid-stream.
  The deny-only guard is a good safety primitive for rally's permission rules.

### Pi — a deliberately minimal model-facing surface

- **Mechanism.** Pi stays close to the core loop: four tools (`read`, `write`, `edit`,
  `bash`), short instructions, and no built-in subagents or plan mode. Its packages
  separate concerns: `pi-ai` (unified multi-provider LLM API), `pi-agent-core` (agent
  runtime with tool calling and state), `pi-coding-agent` (CLI), `pi-tui`
  (differential-rendering terminal UI), `pi-durable` (durable conversation/task
  runtime) and telemetry.
- **Source.** <https://github.com/earendil-works/pi> (accessed 2026-12-10).
- **Tradeoff.** Minimalism pushes workflow features onto extensions. HarnessTax
  (arXiv:2612.05657) observed Pi losing some runs to hung commands and request-size
  caps because of missing default timeouts and looser image resizing; that is the
  paper's observation about its defaults, not a user report.
- **Rally: Adapt.** rally can keep its rich TUI and backend while keeping the
  model-facing surface small; the four-tool loop is evidence that harness complexity
  has to justify itself.

### mini-SWE-agent — one tool, one loop

- **Mechanism.** The core agent is about 100 lines of Python (plus roughly 100 for the
  environment, model and script). It is a ReAct-style loop with a **single shell
  tool**: the agent reasons briefly, then acts through exactly one tool call per turn.
  Models are reached through a thin adapter (litellm, OpenRouter, Portkey) and
  environments are pluggable (local, Docker/Podman, Singularity/Apptainer, Bubblewrap,
  SWE-ReX, Contree, Modal).
- **Source.** <https://mini-swe-agent.com/latest/> and
  <https://github.com/SWE-agent/mini-swe-agent> (accessed 2026-12-10).
- **Tradeoff.** Minimalism means no structured tool schemas, no subagents and no rich
  editing primitives; everything is text through bash, and reliability depends on the
  model emitting the expected format.
- **Rally: Adapt.** The same lesson as Pi at a smaller scale: keep the model-facing
  surface small and let rally's backend and TUI carry the complexity.

---

## 3. Subagent and team isolation

Subagents are context isolation first and parallelism second: the documented
motivation is context pollution and context rot, and the hard design questions are
what a child inherits (fresh vs fork), which model, tools and memory it gets, how
permissions are inherited, and how results come back. rally already has
fresh/fork/seed children and a Lead–teammate–reviewer team generation with a task
board, path claims and review cycles, so the entries below focus on the rules rally
has not settled.

### Claude Code — subagents as context isolation, fresh versus forked

- **Mechanism.** A subagent runs in its own context window with its own system
  prompt, tool access and permission rules, and sends its own requests (counted
  against the same usage limits). A non-fork subagent starts fresh: the agent's own
  system prompt plus environment details, the delegation task, the full `CLAUDE.md`
  hierarchy unless `omitClaudeMd`, a git-status snapshot, preloaded skills and a
  sibling roster when it has `SendMessage` and named agents exist. A "fork" starts
  with a copy of the parent conversation. Subagents have their own auto-compaction,
  and `autoCompactWindow` in frontmatter can lower the trigger (minimum 100,000
  tokens). "Agent teams" covers a coordinated set of sessions Claude spawns and
  supervises; background agents run many independent sessions in parallel.
- **Source.** <https://code.claude.com/docs/en/sub-agents> (accessed 2026-12-10).
- **Tradeoff.** Subagent descriptions are themselves context; the docs warn when the
  combined description tokens exceed 15,000 at startup. Non-fork subagents do not see
  the parent's output style or auto memory, and a subagent's window is sized by its
  own model. Forking avoids re-briefing but pays the parent's context cost in the
  child. Every subagent request costs tokens, so delegation is not free.
- **Rally: Adopt.** rally already has fresh/fork/seed, so the useful part is the
  taxonomy plus the budget: name exactly what a child inherits, and treat the
  description index as a context cost with a cap.

### OpenAI Codex — subagents configured by file, inheriting and reducing

- **Mechanism.** Codex spawns specialized agents in parallel and consolidates their
  results; each subagent thread is visible in the app. Built-ins are `default`,
  `worker` and `explorer`. Custom agents are standalone TOML files in
  `~/.codex/agents/` or `.codex/agents/`, each requiring `name`, `description` and
  `developer_instructions`. A file may set `model`, reasoning effort/summary/verbosity,
  and can *disable* capabilities (`features.shell_tool`, `apps`, `plugins`,
  `memories`, `request_permissions_tool`) and individual skills. Agents inherit the
  parent's permissions, provider and MCP servers; a custom agent file cannot override
  `sandbox_mode`, `approval_policy`, `model_provider` or `mcp_servers`. Global
  `[agents]` settings include `max_concurrent_threads_per_session`,
  `default_subagent_model`, `default_subagent_reasoning_effort` and
  `interrupt_message`. Model resolution is explicit spawn value → `[agents]` default
  → parent value → model default.
- **Source.** <https://developers.openai.com/codex/agent-configuration/subagents>
  (accessed 2026-12-10).
- **Tradeoff.** The docs state the rationale plainly: context pollution and rot
  degrade the main thread, and subagents cost more tokens because each does its own
  model and tool work. Parallel *write-heavy* work is discouraged because agents
  editing code at once create conflicts; read-heavy exploration, tests, triage and
  summarization are the recommended uses. Subagents inherit the parent sandbox, so
  delegation cannot create a stricter boundary than the parent chose.
- **Rally: Adapt.** rally's markdown agent definitions can borrow the "inherit, may
  only reduce capabilities, cannot override sandbox/MCP/provider" rule and an
  explicit model-resolution order.

### DeepSeek Harness — one activation API for local and external children

- **Mechanism.** A unified activation API (`startActivation`) handles both local
  children and external executions; capability flags validate requested options
  (`agentPreset`, `outputSchema`, `depthLimit`, agent options). A local child has a
  durable session and at most one live activation; the manager reserves identity and
  capacity, prepares the child through its backend, and owns input admission, cold
  resume and child-first disposal. Providers are registered under names (`spawn`,
  `fork`, ACP, external CLIs, the SDK) and each may contribute parent history as a
  seed or start fresh. Capacity is per subagent tree (`running`/`limit`). Messages
  flow within the tree: `sendMessage` steers a running target or starts an idle one,
  and only an absent target cold-resumes. Names are model-facing paths from a root
  called `lead`, while session ids remain the execution identity. A parent-owned
  `subagentCatalog` projection makes descendants discoverable in stable pre-order
  without reading child logs; Agent Teams adds task policy and a shared board on top.
- **Source.** <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/subagent.md>
  (accessed 2026-12-10).
- **Tradeoff.** External backends are single-execution (no follow-up messages);
  names are conveniences while ids are authority; a cold target resumes under the
  tree root without restoring its creation ancestors. The API surface is large
  because it unifies local and external children.
- **Rally: Adapt.** rally's team and subagent code already has a tree, capacity,
  durable child sessions and a board. The transferable rules are one activation path
  for local and external children, a catalog projection instead of log scanning, and
  "ids are identity, names are for the model".

### Letta / MemGPT — fork-by-default subagents with background execution

- **Mechanism.** The main agent launches subagents with the `Agent` tool. By default
  a new subagent *forks* the main conversation; `fork_context: false` starts it with
  only the prompt. It runs autonomously with its own system prompt, tools and model,
  and its final message returns to the main agent. It runs in the background: the
  tool returns a receipt with a task ID, a completion notification is injected later,
  `SendAgentMessage` steers it, and `TaskStop` stops it. On Letta Cloud a fresh
  non-forked subagent runs as an *ephemeral conversation* linked to the main agent
  (sharing its MCP servers and secrets) rather than as a separate agent. Custom
  subagents are Markdown with YAML frontmatter in `.letta/agents/` or
  `~/.letta/agents/`, with `name`, `description`, optional `tools`, `model`,
  `memoryBlocks` (a specific list, `all`, or `none`) and `skills`; the body is the
  system prompt. Built-ins are `recall`, `init` and `reflection`.
- **Source.** <https://docs.letta.com/configuration/subagents> (accessed 2026-12-10).
- **Tradeoff.** Forking duplicates the parent's context cost in every child; a fresh
  child saves tokens but needs a good brief. Model and tools are configured
  independently. Background receipts mean the parent must handle asynchronous
  completion, and project-level subagents override global ones.
- **Rally: Adapt.** rally has fresh/fork/seed and background-capable children
  already. "Ephemeral conversation on the same agent" is a useful middle option
  between a full child session and a fork, and memory-block scoping maps onto rally's
  context selection.

### Amp — resumable task subagents with their own compaction

- **Mechanism.** Amp delegates focused work through a **Task** tool. Each Task
  subagent runs in its own context window, on the same model and reasoning effort as
  the thread that started it, with skills for read-only roles (search the workspace,
  research another repository, review a change, plan work). A second subagent, Read
  Thread, summarizes other Amp threads. Subagents are isolated: they cannot talk to
  each other, the user cannot guide them directly, and they start from the main
  agent's instructions rather than the full conversation. Only the final summary
  returns. The main agent can give an existing Task subagent another task: it keeps
  its earlier context, and if it is still working the new task arrives as extra
  instructions. When a Task subagent's context fills, Amp compacts it like a thread.
- **Source.** <https://ampcode.com/docs/models-and-subagents> (accessed 2026-12-10).
- **Tradeoff.** The parent gets only the summary, so details are lost. The subagent
  inherits the parent model, so there is no per-subtask model specialization unless a
  plugin defines it. Isolation also duplicates exploration when briefs are not
  disjoint.
- **Rally: Adapt.** rally's subagent support should decide explicitly whether a
  follow-up resumes the same child with context (it does) and whether a child can be
  compacted to keep working. Those lifecycle rules, not the tool name, are the
  interesting part.

### Gemini CLI — subagents as tools with recursion protection

- **Mechanism.** A subagent is exposed to the main agent as a **tool of the same
  name**. Each has its own system prompt/persona, a restricted or specialized tool
  set (`*`, `mcp_*`, `mcp_server_*`), an independent context loop, and its own model
  (default `inherit`), temperature, `max_turns` (default 30) and `timeout_mins`
  (default 10). Custom agents are Markdown with YAML frontmatter in
  `.gemini/agents/*.md` or `~/.gemini/agents/*.md`; the body is the system prompt.
  Subagents cannot call other subagents, even with a `*` tool wildcard, to prevent
  infinite loops. Inline MCP servers can be scoped to one subagent via `mcpServers`
  in its frontmatter.
- **Source.** <https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md>
  (accessed 2026-12-10).
- **Tradeoff.** Every subagent is another full loop with its own tokens and latency;
  recursion protection forbids hierarchical decomposition beyond one level; tool
  inheritance when `tools` is omitted can grant more than intended.
- **Rally: Adopt.** rally already has a subagent depth setting. Gemini CLI's explicit
  defaults (30 turns, 10 minutes, one level) are a sane baseline, and per-agent MCP
  scoping is a good contract.

### Gemini CLI — a policy engine scoped per subagent

- **Mechanism.** A TOML policy engine (`policy.toml`) with `[[rules]]` blocks:
  `toolName`, `decision` (allow/deny), `commandPrefix`, and an optional `subagent`
  field so a rule applies only when a named subagent is executing. Subagents are
  treated as virtual tool names for matching; rules without `subagent` apply
  universally. Approval modes and per-agent policies layer on top.
- **Source.** <https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md>
  and <https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md>
  (accessed 2026-12-10).
- **Tradeoff.** TOML policy is powerful but another config language to maintain;
  matching by name or prefix can be circumvented by commands that resolve to the
  same action differently.
- **Rally: Adopt.** rally's permission rules need the dimension "which agent is
  executing": "the Lead may push" and "a review subagent may push" are different
  rules, and scoping policy to the executing agent is exactly what a team split
  needs.

### Factory Droid — custom droids as Markdown subagents with an enforced tool policy

- **Mechanism.** A custom droid is a Markdown file with YAML frontmatter in
  `<repo>/.factory/droids/` or `~/.factory/droids/`, exposed through the **Task** tool
  as a `subagent_type`. Fields: `name` (required, `^[a-z0-9-_]+$`), `description`,
  `model` (`inherit` by default, or a public model ID / `custom:` BYOK ID),
  `reasoningEffort`, `tools` (omit = all; a category such as `read-only`; or an array
  of tool IDs), and `mcpServers`. The body is the system prompt and cannot be empty.
  Every invocation runs in a **fresh context window**. Built-in droids are `worker`
  (all tools) and `explorer` (read-only). A subagent cannot spawn subagents, and
  `AskUser` is disabled for it.
- **Source.** <https://docs.factory.com/harness/subagents> (accessed 2026-12-10).
- **Tradeoff.** A fresh context means the parent must write a complete brief, a
  single return value loses detail, and per-droid model pins can silently fall back
  if the model is blocked.
- **Rally: Adapt.** rally's subagent tool already takes a brief and returns a
  result, and Factory's frontmatter schema is a concrete file-based contract, but
  rally also supports forked and seeded children and should not copy fresh-only.

### Factory Droid — autonomy levels inherited and clamped

- **Mechanism.** The main session and subagents run at an autonomy level (`Off`,
  `Low`, `Medium`, `High`). Subagents default to `inherit`, can be set to another
  level, and are always clamped to the organisation's **Maximum Autonomy Level**;
  `read-only` droids never run above `Low`. In Spec Mode subagents are restricted to
  read-only operations and low-risk shell commands. On `resume`, autonomy is
  re-resolved from current settings.
- **Source.** <https://docs.factory.com/harness/subagents> (accessed 2026-12-10).
- **Tradeoff.** A coarse four-level scale cannot express fine-grained rules, and the
  enterprise cap can make a user's chosen level silently different from what they
  see.
- **Rally: Adapt.** rally has per-tool permission rules; a coarse autonomy level on
  top gives a simple mental model, but it must never hide the fine-grained decision.

### Factory Droid — foreground/background tasks with resume and parallel dispatch

- **Mechanism.** A direct Task call starts a subagent in the **background** by
  default and returns a `task_id`; the report arrives automatically later.
  `TaskOutput` reads a background task (`block=false` to poll, `block=true` to wait)
  and `TaskStop` stops it. In a Mission worker session the same call runs in the
  foreground. `resume` takes the subagent's earlier session ID to send a follow-up
  with its prior context. Issuing several Task calls in one assistant message runs
  subagents concurrently.
- **Source.** <https://docs.factory.com/harness/subagents> (accessed 2026-12-10).
- **Tradeoff.** Background results can arrive after the parent has moved on, and
  `droid exec` can exit without them if a subagent stalls; closing the session stops
  the subagent.
- **Rally: Adapt.** rally has `list_agents`, `send_message`, `interrupt_agent` and
  `wait_agent`; the missing discipline is documented lifecycle rules for exit and
  close, and a stated foreground-versus-background default.

### Factory Droid — model selection precedence

- **Mechanism.** For each subagent, model resolution is: (1) the droid's pinned
  `model`; (2) complexity-to-model routing when the parent passes a `complexity` tier
  (`light`, `medium`, `heavy`) and the droid is `inherit`; (3) the parent session's
  active model and effort; (4) if a pin is unavailable (org policy or missing BYOK),
  a configured `modelFallbacks` entry, otherwise Task errors without starting.
- **Source.** <https://docs.factory.com/harness/subagents> (accessed 2026-12-10).
- **Tradeoff.** Four-level precedence is powerful but hard to predict; users can be
  surprised by which model actually ran.
- **Rally: Adopt.** rally lets the user switch models per session and dispatch
  subagents on other models. An explicit documented precedence (pin → tier → inherit
  → fallback) prevents silent surprises, and "error rather than substitute" matches
  rally's turn-config behaviour.

### Cline — multi-agent teams with persisted team state

- **Mechanism.** A coordinator agent breaks work into subtasks and delegates to
  specialist agents, each with its own tools and context. Team state persists across
  sessions, so work can resume later. Teams are started from the CLI with a team name
  and a prompt.
- **Source.** <https://github.com/cline/cline> (accessed 2026-12-10).
- **Tradeoff.** The README describes the feature but not its coordination protocol;
  more agents mean more tokens and a harder-to-audit trace.
- **Rally: Adapt.** rally's team generation state already persists in its own kv.
  The lesson is to treat "resume a team tomorrow" as a first-class case rather than
  one-turn delegation.

### Anthropic — multi-agent research as an orchestrator–worker system

- **Mechanism.** A lead agent analyses the query, writes a plan, and spawns subagents
  that run in parallel, each with its own context window, acting as "intelligent
  filters" that return condensed findings. A CitationAgent post-processes the report
  to attach citations. The lead saves its plan to Memory because context over 200,000
  tokens is truncated. Subagents use interleaved thinking after tool results.
- **Source.** <https://www.anthropic.com/engineering/multi-agent-research-system>
  (accessed 2026-12-10; published 2025-06-13).
- **Reported results (Anthropic's, not rally's).** Multi-agent (Opus 4 lead + Sonnet 4
  subagents) outperformed single-agent Opus 4 by **90.2%** on Anthropic's internal
  research eval. On BrowseComp, token usage alone explains **80%** of performance
  variance; token usage, tool calls and model choice together explain **95%**.
  Agents use about **4×** the tokens of chat interactions and multi-agent systems
  about **15×**. Parallelization (3–5 subagents, 3+ tools each) cut research time by
  up to **90%** on complex queries. A tool-testing agent that rewrote a flawed MCP
  tool description produced a **40%** decrease in task-completion time.
- **Tradeoff.** The same post says multi-agent burns tokens fast and only pays off
  when task value is high; it is a poor fit when agents must share context or tasks
  are highly dependent. Most coding tasks are less parallelizable than research, and
  agents are "not yet great at coordinating and delegating". Synchronous subagents
  create bottlenecks because the lead cannot steer them while they run, and
  non-deterministic runs make evaluation hard.
- **Rally: Adapt.** rally already orchestrates subagents. Copy the durable plan
  written outside the context window, an artifact filesystem so children pass
  references rather than full text, and subagent count as an explicit budget item.
  The 15× figure is Anthropic's measurement, not rally's.

---

## 4. Memory, continuity and consolidation

Memory splits by cost profile: always-in-context bounded facts, searchable history,
and procedural skills. The entries here are about the first two and about carrying
work across context windows; the next section covers skills.

### OpenAI Codex — local memories as a bounded, background recall layer

- **Mechanism.** Codex memories are off by default (`[features] memories = true`
  enables them). After eligible prior chats go idle, Codex generates memory files in
  the background under `$CODEX_HOME/memories/` or `memories_v2/`, redacting secrets
  and skipping active or short-lived sessions. It can skip generation when the
  remaining rate-limit percentage is below a threshold. `/memories` controls per-chat
  whether the chat may read memories or contribute to future ones. Settings include
  `memories.generate_memories`, `use_memories`, `disable_on_external_context` (keep
  chats that used MCP, web or tool search out of generation), and separate extraction
  and consolidation models. The docs explicitly say memories are a recall layer, not
  a place for rules that must always apply (those belong in `AGENTS.md`).
- **Source.** <https://developers.openai.com/codex/customization/memories>
  (accessed 2026-12-10).
- **Tradeoff.** Memories lag: they update in the background after a chat is idle, not
  at its end. They are generated state that users should not hand-edit as a control
  surface, and they can capture the wrong assumption. The store derives from prior
  chats, so privacy controls matter.
- **Rally: Defer.** Any memory feature must live entirely in rally's own directories
  and be opt-in. The product decision (what memory is for) comes first, but the
  constraints to keep are: off by default, per-chat read/write controls, exclusion of
  tool-assisted chats, secret redaction, and the rule that memory is never where
  mandatory rules live.

### Hermes Agent — small, bounded memory with a frozen prompt snapshot

- **Mechanism.** Two files form persistent memory: `MEMORY.md` (agent notes, 2,200
  chars ≈ 800 tokens) and `USER.md` (user profile, 1,375 chars ≈ 500 tokens), under
  `~/.hermes/memories/`. At session start they are rendered into the system prompt as
  a frozen block with a header showing store, usage percentage and counts, entries
  separated by `§`. The agent edits them with a `memory` tool (`add`, `patch` by
  substring, `remove`); there is deliberately no `read` action because the content is
  injected. A write over the limit fails with an error naming the overage and listing
  current entries, forcing the agent to consolidate in one batch. Memory is per agent
  profile, and external providers run alongside without replacing the built-in
  stores. Entries are scanned for prompt-injection/exfiltration patterns and
  invisible Unicode before acceptance.
- **Source.** <https://hermes-agent.nousresearch.com/docs/user-guide/features/memory>
  (accessed 2026-12-10).
- **Tradeoff.** The frozen snapshot is intentional to preserve prefix caching, but a
  memory written now is invisible to the running session and appears only in the next
  one. The budget is tiny by design, so it holds facts, not procedures (skills are
  the recommended home for those). Two processes sharing one home can compound
  entries, so the docs say one agent per home. `write_approval` gates only the memory
  tool, not direct file edits by other tools.
- **Rally: Adapt.** The split between always-in-context bounded memory, on-demand
  searchable history and procedural skills is the right taxonomy. The
  frozen-snapshot/cache tradeoff and the "error instead of silent eviction" policy
  are decisions rally should make explicitly.

### Letta / MemGPT — MemFS, a git-backed memory filesystem

- **Mechanism.** An agent's long-term memory is part of its state, held in a git
  repository that belongs to the agent. MemFS projects that repository onto whatever
  computer the agent runs on as a real checkout, so the agent reads and edits memory
  with ordinary file tools. Every edit is committed; cloud-backed agents push and
  other projections pull, giving version history and conflict resolution. Memory is
  addressed by path (the memory labelled `persona` is `persona.md`). Files at the
  memory root load into the system prompt every turn; directories with their own
  `MEMORY.md` index stay out of context until needed, with names acting as
  signposts. Skills live under `$MEMORY_DIR/skills` and are versioned with memory.
  Memory subagents (dreaming, memory doctor) use git worktrees to update memory
  concurrently without blocking the main agent. Search is ordinary file search by
  default; an optional MemFS Search mod adds keyword and (with QMD) semantic/hybrid
  search. Conversation-history search is separate.
- **Source.** <https://docs.letta.com/concepts/memfs> and
  <https://docs.letta.com/configuration/memory> (accessed 2026-12-10).
- **Tradeoff.** There is no semantic/vector index by default, so recall depends on
  the agent knowing where to look. Cloud memory storage is capped (5 MiB free, 50 MiB
  Pro per repository, counting the latest snapshot of each branch/tag, not history).
  Local-only agents must back up their own repository, and root files cost tokens
  every turn, which is why the directory-index scheme exists.
- **Rally: Experiment.** A versioned directory tree in rally's own data directory,
  root files in context and deeper material indexed by `MEMORY.md`, is a clean
  no-vector-database answer. It should be prototyped against rally's existing
  AGENTS.md and skill discovery before becoming a second knowledge surface.

### Letta / MemGPT — "dreaming": background memory consolidation

- **Mechanism.** Background subagents review recent conversations, consolidate
  useful lessons and update memory without interrupting active work. It is configured
  with `/sleeptime` (CLI) or Dream settings (app), and can run after a set number of
  completed steps or when the context window is compacted. An optional "agent reviews
  before applying" setting has the agent review and revise proposed updates in a
  second background conversation (more tokens, and explicitly *not* user approval).
  For larger cleanups the agent can reorganize memory; the workflow backs up the
  repository before restructuring.
- **Source.** <https://docs.letta.com/configuration/memory> (accessed 2026-12-10).
- **Tradeoff.** Consolidation costs tokens and can encode wrong lessons; the review
  is model-to-model, not human-in-the-loop. Triggering on compaction couples two
  unrelated features, and cloud memory caps bound what consolidation can keep.
- **Rally: Defer.** Consolidation as an ordinary background subagent fits rally's
  machinery better than a special daemon, but it depends on a memory substrate that
  does not exist yet. The caution about compaction-triggered coupling is worth keeping.

### Anthropic — durable handoff for long-running agents

- **Mechanism.** A two-role harness on top of the Claude Agent SDK. The **initializer
  agent** runs only in the first context window: it sets up the environment, writes
  an `init.sh` that starts the dev server, writes a `claude-progress.txt` log, makes
  an initial git commit, and writes a structured **feature-list JSON** file (200+
  end-to-end feature descriptions, each with `passes: false`). The **coding agent**
  runs in every later window: it reads `pwd`, the progress file, the feature list and
  `git log`; runs `init.sh` and a basic end-to-end test *before* implementing; works
  on **one feature at a time**, self-verifies, and ends by committing with a
  descriptive message and updating the progress file. The feature file is edited
  **only** by flipping `passes`, with strongly worded instructions; JSON was chosen
  over Markdown because the model was less likely to rewrite it. Browser automation
  lets the agent test as a user would. The two roles differ **only in their initial
  user prompt**: system prompt, tools and harness are identical.
- **Source.** <https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents>
  (accessed 2026-12-10; published 2025-11-26).
- **Tradeoff.** This is a qualitative engineering report, not a benchmark: no sample
  sizes or scores are reported. The demo is optimized for full-stack web apps, and it
  leaves open whether one general-purpose coding agent beats a multi-agent split
  (testing, QA, cleanup). Browser automation has limits (it cannot see native alert
  modals).
- **Rally: Adapt.** rally's sessions can span long work. The progress file + git log +
  feature list handoff is cheap, file-based continuity that maps onto rally's session
  storage and git tooling, and "done needs an external, structured definition" is a
  real lesson. The report's own conclusion is that compaction alone was not
  sufficient.

---

## 5. Skills and learning loops

Skills are procedural memory that is loaded on demand. The mechanisms worth
comparing are the loading budget, the trust model for content that can change
behaviour, and whether the agent can author its own skills.

### Claude Code — skills as progressive disclosure with frontmatter control

- **Mechanism.** A skill is a `SKILL.md` plus supporting files. Descriptions load at
  session start; the body loads only when used, either because the model chose it or
  the user typed `/skill-name`. Frontmatter `disable-model-invocation: true` keeps
  even the description out of context, and `skillOverrides` in settings can do the
  same for skills the user did not write. Claude Code follows the Agent Skills open
  standard and adds extensions such as invocation control, subagent execution and
  dynamic context injection. A rendered `SKILL.md` enters the conversation as one
  message and persists across turns; re-invoking an identical skill inserts a short
  "already loaded" note instead of a second copy, while changed content is appended in
  full. After compaction, the most recent invocation of each skill is re-attached,
  keeping the first 5,000 tokens of each under a combined 25,000-token budget filled
  newest-first.
- **Source.** <https://code.claude.com/docs/en/skills> (accessed 2026-12-10).
- **Tradeoff.** Persistence cuts both ways: standing guidance works well, but a large
  skill is truncated after compaction (the beginning is kept, so important content
  must be near the top) and older skills can be dropped when the total budget is
  exceeded. Descriptions still cost tokens every request unless suppressed.
- **Rally: Adopt.** rally already has a skill system; the documented budget policy
  (per-skill cap, total cap, newest-first refill after compaction, dedupe on
  re-invocation) is exactly the kind of detail a harness must decide once and write
  down.

### OpenAI Codex — skills and plugins as the packaging layer

- **Mechanism.** A *skill* packages a name, description, workflow instructions and
  supporting resources (templates, examples, schemas, connected tools). A *plugin*
  is an installable bundle that can contain skills, MCP servers and lifecycle hooks
  for the runtime. ChatGPT and Codex share one plugin directory; Codex invokes
  skills with `$` mentions (ChatGPT uses `@`). The model can choose a skill
  automatically when the request matches, or the user can select it.
- **Source.** <https://developers.openai.com/codex/skills-and-plugins> (accessed
  2026-12-10).
- **Tradeoff.** Skills are only as good as their descriptions and the model's
  judgment; the docs advise keeping a skill to one focused task. Plugins widen the
  supply chain because they can ship MCP servers and hooks, so trust is a real
  concern. The page does not specify a token budget or deferral scheme.
- **Rally: Adapt.** rally already has skills and plugins. The useful separation is
  skill = instructions + resources, plugin = distribution unit that may also wire MCP
  servers and hooks; that is a cleaner boundary than treating every extension as one
  kind of object.

### Hermes Agent — skills with agent authorship and a trust gate

- **Mechanism.** Skills live in `~/.hermes/skills/` plus external directories and
  project-local `.hermes/skills` or `.agents/skills`. Loading is three-level:
  `skills_list()` returns name/description/category (~3k tokens), `skill_view(name)`
  returns full content and metadata, and `skill_view(name, path)` returns one
  reference file. `SKILL.md` has YAML frontmatter with optional `platforms`,
  conditional activation (`fallback_for_toolsets`, `requires_toolsets`,
  `fallback_for_tools`, `requires_tools`) and config settings. The agent can create
  and edit its own skills via `skill_manage` (create/patch/delete/write_file/
  remove_file); with `skills.write_approval: true` every write is staged under
  `~/.hermes/pending/skills/` for `/skills approve|reject`. Project-local skills are
  not auto-loaded from untrusted clones: `hermes skills trust` is required, and each
  project skill is security-scanned with quarantine on a dangerous verdict. Hub
  installs are scanned and recorded in a lock file. The system prompt stays fixed
  during a conversation; a skill installed mid-session is announced in the next user
  message and picked up at the next compaction.
- **Source.** <https://hermes-agent.nousresearch.com/docs/user-guide/features/skills>
  (accessed 2026-12-10).
- **Tradeoff.** The always-present index costs ~3k tokens. External skill directories
  are not a write-protection boundary. Agent-authored skills are a supply-chain risk,
  hence the approval gate and scanner. A loaded skill body stays in context for the
  rest of the session (the docs lint past ~24k chars).
- **Rally: Adapt.** rally's skills are user-authored today; agent-authored skills
  would need exactly this approval gate, and the trust + scan + quarantine model is a
  good template for project-local discovery.

### Letta / MemGPT — skills scoped by project, computer and agent

- **Mechanism.** Letta Code implements the Agent Skills standard and loads skills
  from four scopes: project (`.agents/skills/`), computer (`~/.letta/skills/`), agent
  (`${MEMORY_DIR}/skills/`, inside MemFS) and bundled skills shipped with the
  harness. Agent-scoped skills are cloned to whatever computer the agent works on, so
  they persist with the agent's identity rather than the device; project-scoped
  skills belong to the repo and are not managed by Letta Code. `/skill-name` invokes
  one explicitly; the agent otherwise decides. `letta install <skill-source> --agent
  <id>` installs into an agent's MemFS, and skills are versioned along with memory.
- **Source.** <https://docs.letta.com/configuration/skills> (accessed 2026-12-10).
- **Tradeoff.** The docs warn that skills can contain malware or prompt injection
  and should only come from trusted sources. Agent-scoped skills consume memory
  storage, and precedence across four scopes must be understood to know which copy
  wins.
- **Rally: Adapt.** rally's skills live in config directories. Letta's separation of
  "belongs to the project", "belongs to the agent" and "belongs to the machine" is a
  useful taxonomy for rally's Connect fleet, where an agent identity can move
  between machines.

### Cline — rules as always-on context, skills as on-demand context

- **Mechanism.** Project rules live in `.clinerules` files and are picked up
  automatically by the CLI, VS Code extension and JetBrains plugin; **skills** let
  the model load specific rules only when needed. The same project conventions
  therefore apply across all surfaces.
- **Source.** <https://github.com/cline/cline> (accessed 2026-12-10).
- **Tradeoff.** Rules are static text that can go stale; skills depend on the model
  deciding to load them. There is no enforcement unless a hook or tool backs the rule.
- **Rally: Adopt.** rally's AGENTS.md/`opencode`-compatible discovery plays the same
  role; the always-on versus on-demand split is how to keep the baseline prompt small.

### Pi — extensions, skills and prompt templates as first-class customization

- **Mechanism.** Extensions are TypeScript modules loaded **into the Pi process**;
  their factory functions register tools, commands, shortcuts, providers, event
  handlers, renderers and terminal UI. Skills provide on-demand instructions and
  supporting files; prompt templates expand editor input before it becomes a user
  message; themes change colors; packages distribute all of these via npm or git.
- **Source.** <https://pi.dev/docs/latest/how-pi-works> and
  <https://github.com/earendil-works/pi> (accessed 2026-12-10).
- **Tradeoff.** Extensions run with full process privileges and are not sandboxed;
  the README warns that project trust controls which resources load but does not
  sandbox tool calls.
- **Rally: Adapt.** Keep the skills and prompt-template split; do not copy the
  in-process, full-privilege extension model, because rally's plugins are
  permissioned and should stay that way.

---

## 6. Repository maps and project knowledge

A coding agent needs two different things from a repository: a cheap index of where
things are, and durable project knowledge that does not rot. Aider is the clearest
example of the first; OpenAI's harness-engineering post is the clearest published
example of the second.

### Aider — a tree-sitter structural map sent with every request

- **Mechanism.** Aider builds a concise map of the whole git repository using
  tree-sitter to extract symbol definitions (classes, functions, methods, types) from
  source files, and includes the "critical lines" of each definition (signatures,
  decorators) rather than full bodies. The map is sent to the model alongside each
  change request, so the model sees the API surface of the repo and how it is
  organized. It also lets the model ask for specific files, which aider then offers to
  add to the chat context. Tree-sitter replaced an older ctags-based map, bringing
  full call signatures, pip-installable language wheels and a foundation for later
  work.
- **Source.** <https://aider.chat/docs/repomap.html> and
  <https://aider.chat/2023/10/22/repomap.html> (accessed 2026-12-10).
- **Tradeoff.** The map is syntax-based, not semantic: it knows definitions and
  references, not types or runtime behavior. It only covers languages with
  tree-sitter grammars. It is context, not retrieval: it costs tokens on every
  request, and the model still has to ask for the right files.
- **Rally: Experiment.** rally has `rally-git` and a Rust codebase; a `syn`-based
  symbol map is a cheap way to give the model "where things are" without reading
  files, but paying tokens on every request means it should be an optional context
  provider with a budget.

### Aider — graph ranking under a token budget

- **Mechanism.** Each source file is a node and edges connect files that have
  dependencies. A graph-ranking algorithm selects the most relevant portions of the
  map to fit the active token budget. `--map-tokens` sets that budget (default 1k),
  and aider adjusts it dynamically: it usually stays within the setting but expands
  significantly when no files have been added to the chat, because then the map is
  the only context about the codebase.
- **Source.** <https://aider.chat/docs/repomap.html> (accessed 2026-12-10).
- **Tradeoff.** Ranking by reference frequency favors central, heavily used symbols
  and may omit exactly the leaf code a task needs. A 1k default is small; expansion
  when the chat is empty helps discovery but can crowd out the actual prompt. The
  graph is file-level and has no notion of a change's semantics.
- **Rally: Experiment.** This is a concrete, dependency-light alternative to
  embedding-based code search: build a symbol graph, rank, cut to budget, and let
  the model request files. rally could ship it behind configuration and compare it
  with plain grep/glob on real tasks.

### Aider — the map as a navigation affordance, not a substitute for reading

- **Mechanism.** The two documented benefits are complementary: the model may already
  have enough context from signatures alone to use a module's API, and if it needs
  more it uses the map to decide which files to look at, which aider adds to the chat
  on request. In aider's workflow the user still decides which files are editable
  (`/add`), and the blog lists automatic identification of files-to-change as future
  work.
- **Source.** <https://aider.chat/2023/10/22/repomap.html> (accessed 2026-12-10).
- **Tradeoff.** The loop depends on the model asking well and the user approving
  additions; it is not autonomous. Read-only context files and editable files are
  distinct concepts the user must manage.
- **Rally: Adapt.** rally's TUI already has file-context concepts. Treating the map
  as a navigational index that produces follow-up reads (a tool the model can call to
  request a file) rather than a replacement for reads keeps the context budget honest.

### OpenAI Codex — AGENTS.md as a table of contents, docs/ as the record

- **Mechanism.** OpenAI's harness-engineering post describes building a product with
  no manually written code and finding that a giant `AGENTS.md` fails: it crowds out
  the task, makes everything "important", rots instantly and cannot be mechanically
  verified. The replacement is a short `AGENTS.md` (roughly 100 lines) acting as a
  map, with the real knowledge in a structured `docs/` tree: `design-docs/` with an
  index and core beliefs, `exec-plans/` (active, completed, tech-debt tracker),
  `generated/db-schema.md`, `product-specs/`, `references/` (for example vendored
  `llms.txt` files), plus top-level ARCHITECTURE.md, DESIGN.md, FRONTEND.md,
  PLANS.md, PRODUCT_SENSE.md, QUALITY_SCORE.md, RELIABILITY.md and SECURITY.md. Plans
  are first-class checked-in artifacts with progress and decision logs. Dedicated
  linters and CI jobs validate that the knowledge base is current, cross-linked and
  structured; a recurring "doc-gardening" agent opens fix-up PRs for stale docs.
- **Source.** <https://openai.com/index/harness-engineering/> (accessed 2026-12-10;
  published 2026-02-11).
- **Tradeoff.** This only works when the team invests in the verification tooling and
  keeps docs in the repository. Knowledge that lives in chat threads or people's
  heads is simply invisible to the agent; the post frames that as the design
  constraint, not a bug. It also assumes repository-local, versioned artifacts are
  the only durable source of truth.
- **Rally: Adopt.** rally reads `AGENTS.md` and has its own `docs/phases/` record.
  The "map, not manual" rule plus mechanical validation applies directly: keep
  `AGENTS.md` short and pointing at `context.md`, `docs/USAGE.md` and phase records
  rather than accumulating rules, and consider a doc-gardening check later.

### OpenAI — harness engineering as an operating model

- **Mechanism.** Beyond the docs tree, the post describes four practices.
  *Mechanical enforcement:* custom linters and structural tests enforce a layered
  architecture (Types → Config → Repo → Service → Runtime → UI, with cross-cutting
  concerns through Providers) and taste invariants (structured logging, naming,
  file-size limits), and lint error messages inject remediation instructions into
  agent context. *Legibility of the running app:* the app is bootable per git
  worktree, Chrome DevTools Protocol/MCP gives DOM snapshots, screenshots and
  navigation, and an ephemeral per-worktree observability stack (Vector → Victoria
  Logs/Metrics/Traces, queried with LogQL/PromQL/TraceQL) lets the agent read logs,
  metrics and traces. *Agent-to-agent review:* Codex reviews its own changes, requests
  specific agent reviews locally and in the cloud, and iterates until reviewers are
  satisfied. *Entropy management:* golden principles plus recurring background Codex
  tasks that scan for deviations, update quality grades and open targeted refactoring
  PRs, alongside the doc-gardening agent.
- **Source.** <https://openai.com/index/harness-engineering/> (accessed 2026-12-10;
  published 2026-02-11).
- **Reported results (OpenAI's internal experiment, not a benchmark).** A beta
  product in an empty git repository from late August 2025 over about five months,
  with a small team growing from three to seven engineers driving Codex on GPT-5-era
  models: **0 lines of manually written code**, on the order of **1,000,000 lines**
  across app, infra, tooling and docs, about **1,500 PRs merged**, an average of
  **3.5 PRs per engineer per day**, and an estimate of about **1/10th** the time of
  hand-writing. Single Codex runs work on one task for upwards of **six hours**.
- **Tradeoff.** The post says end-to-end autonomy "depends heavily on the specific
  structure and tooling of this repository and should not be assumed to generalize
  without similar investment". It is not a benchmark and reports no success-rate
  metric. Architectural coherence over years in a fully agent-generated system, and
  where human judgment adds the most leverage, are open questions. The approach
  assumes substantial investment in tooling, sandboxes and observability.
- **Rally: Adapt.** rally is itself a harness, and this is the clearest published account
  of what an agent-optimized repository looks like: a small always-on instruction
  file, indexed docs, mechanically enforced architecture, a runnable app plus
  observability for the agent, and agent-to-agent review. rally's own `AGENTS.md` and
  `docs/phases/` are a lighter version of the same idea. The 1M-line and 1,500-PR
  figures are OpenAI's internal experiment, not a general result.

---

## 7. Sandboxing, approvals and tool policy

Sandbox and approval are two layers, not one: "the user approved the command" is not
"the process cannot escape". The entries below show the range from OS-enforced
sandboxes to products with no permission system at all, and the policy engines in
between.

### OpenAI Codex — a two-layer sandbox: OS enforcement plus approval policy

- **Mechanism.** Codex combines a *sandbox mode* (what commands can technically do)
  with an *approval policy* (when it must ask). Defaults are network off and writes
  limited to the workspace; `Auto` means `workspace-write` + `on-request` for
  version-controlled folders and `read-only` otherwise. Enforcement is OS-level:
  macOS Seatbelt via `sandbox-exec` with a policy profile; Linux `bwrap` plus
  `seccomp`; Windows MXC with elevated/unelevated legacy fallbacks; WSL2 uses the
  Linux implementation (WSL1 is no longer supported). The workspace includes the
  current directory and `/tmp`. Even inside writable roots, `.git`, `.agents`,
  `.codex` and `.aws` are recursively read-only. Network, when enabled, can be
  constrained by a `network_proxy` with allowlist-first domain rules (`deny` always
  wins, `*.example.com` versus `**.example.com`, loopback/private blocked by
  default, best-effort DNS-rebinding checks). A separate `auto_review` reviewer agent
  can evaluate approval requests that are already required, with a risk policy that
  fails closed on errors.
- **Source.** <https://developers.openai.com/codex/agent-approvals-security>
  (accessed 2026-12-10).
- **Tradeoff.** The sandbox may not work inside containers that block namespaces,
  setuid `bwrap` or seccomp; the docs then recommend relying on the container
  boundary and running with `danger-full-access` inside it, which means the inner
  sandbox is gone. Approval fatigue pushes users toward `--yolo`; the auto-review
  middle ground costs extra model calls. Web search defaults to a cached index to
  reduce prompt-injection exposure, which also means less fresh results.
- **Rally: Adopt.** rally runs shell tools and has a persistent PTY. The layering
  (technical sandbox versus approval policy), protected paths inside writable roots
  and deny-wins network allowlists are concrete requirements worth encoding in
  rally's tool execution policy. rally should also detect when an OS sandbox is
  unavailable instead of silently degrading.

### Hermes Agent — terminal backends as the sandbox boundary

- **Mechanism.** The terminal tool (and everything that runs through it) can execute
  on six built-in backends: local, Docker, SSH, Modal, Daytona and Vercel Sandbox,
  plus plugin backends such as Singularity/Apptainer. The architecture documents
  this as the "Tool Backends" column next to the tool registry; `execute_code` is a
  separate sandboxed code-execution tool. Daytona and Modal provide serverless
  persistence (the environment hibernates when idle). Environment-variable
  passthrough to sandboxes is an explicit config surface
  (`terminal.env_passthrough`, plus skill-declared variables), and
  `credential_files.py` handles file-based credentials.
- **Source.** <https://hermes-agent.nousresearch.com/docs/developer-guide/architecture>
  and <https://github.com/NousResearch/hermes-agent> (accessed 2026-12-10).
- **Tradeoff.** Isolation quality depends entirely on the chosen backend; `local` is
  no sandbox at all. Passing credentials into sandboxes is a deliberate tradeoff. The
  docs describe the backends, not a uniform policy layer, so permissions differ per
  backend.
- **Rally: Experiment.** A backend seam for execution (local now, container/SSH
  later) matches rally's seam style and lets sandbox policy be a property of the
  backend rather than scattered through tool code. rally should keep the local
  default and make the boundary explicit.

### Pi — no built-in permission system

- **Mechanism.** Pi "does not include a built-in permission system for restricting
  filesystem, process, network, or credential access" and runs with the permissions of
  the launching user. Project trust is resolved before loading project settings and
  resources, but it is not a sandbox. For isolation the docs offer three patterns:
  the Gondolin extension (keep `pi` and auth on the host, route built-in tools and `!`
  commands into a local Linux micro-VM), plain Docker, or OpenShell (a
  policy-controlled sandbox).
- **Source.** <https://github.com/earendil-works/pi> and
  <https://pi.dev/docs/latest/how-pi-works> (accessed 2026-12-10).
- **Tradeoff.** Isolation is the user's responsibility, delegated to a container or
  VM; tool calls inside the process are unrestricted.
- **Rally: Reject.** rally runs shell tools on the user's machine and needs an
  approval layer. Pi's honest "trust is not a sandbox" framing is useful, but its
  default is wrong for rally.

### Amp — approval-free tools, policy delegated to plugins

- **Mechanism.** Amp does not ask for approval before running tools by default.
  Control is delegated to a custom plugin (for example a permissions plugin), which
  workspace admins can distribute as a global workspace plugin. Built-in tools are
  discoverable via `amp tools list`.
- **Source.** <https://ampcode.com/docs/tools> (accessed 2026-12-10).
- **Tradeoff.** The default is high trust; the docs warn about untrusted repositories
  and MCP servers and recommend an isolated environment for untrusted work. Policy is
  opt-in, so nothing protects a user who does not install one.
- **Rally: Reject.** rally's product includes team members and MCP servers from
  arbitrary projects; a safe default matters more than a fast one. "Policy as a
  plugin" can still exist above a safe baseline, but it cannot replace it.

### Cline — the Plan/Act split with human-in-the-loop approval

- **Mechanism.** A toggle between **Plan** mode (explore, ask clarifying questions,
  lay out a strategy) and **Act** mode (execute the plan). Every file edit and
  terminal command requires approval by default; auto-approve can be toggled for
  autonomous runs.
- **Source.** <https://github.com/cline/cline> (accessed 2026-12-10).
- **Tradeoff.** Approval per action is safe but slow and attention-hungry;
  auto-approve removes the check. Plan mode can produce a plan the user edits, but it
  is still the same agent.
- **Rally: Adapt.** rally's TUI has interactive modes and permissions; an explicit
  plan/act phase split is a simple way to separate "understand" from "mutate"
  without introducing a second agent.

### OpenHands SDK — security as a pre-execution gate

- **Mechanism.** A dedicated `Security` component performs action risk assessment and
  validation before execution, as part of the SDK rather than of each tool.
- **Source.** <https://docs.openhands.dev/sdk/arch/overview> (accessed 2026-12-10).
- **Tradeoff.** Risk classification can be wrong in both directions (a false allow
  is dangerous, a false block is annoying); the documentation states that the
  component exists, not its policy details.
- **Rally: Adopt.** rally executes shell tools; centralizing "assess then allow" in
  the harness instead of duplicating checks inside every tool is the same separation
  rally's approvals need.

### OpenClaw — an in-process hook pipeline around model and tool calls

- **Mechanism.** Two hook systems: internal `HOOK.md` scripts for command/lifecycle
  events, and typed plugin hooks inside the loop: `before_model_resolve`,
  `before_prompt_build` (inject `prependContext`, `systemPrompt`, extra system
  context, or limit tool calls), `before_agent_reply` (claim the turn or silence it),
  `agent_end`, `before_compaction`/`after_compaction`, `before_tool_call`/
  `after_tool_call`, `tool_result_persist` (synchronously transform a tool result
  before it is written to the transcript), `message_received`/`message_sending`/
  `message_sent`, `session_start`/`session_end`, `gateway_start`/`gateway_stop`.
  Block/cancel returns are terminal and cannot be cleared by a later lower-priority
  handler.
- **Source.** <https://docs.openclaw.ai/concepts/agent-loop> (accessed 2026-12-10).
- **Tradeoff.** Hooks are an in-process extension surface with real authority; a
  buggy hook can block tools or corrupt persisted results. Compaction hooks can
  observe but not rewrite or veto compaction.
- **Rally: Adapt.** rally already has plugin request hooks. The reusable contract is
  the split between observe hooks and decide hooks, with explicit terminal semantics.

### Factory Droid — tool policy validated at load time

- **Mechanism.** `DroidValidator` checks every droid definition when it loads.
  `TodoWrite` and `Skill` are always included (and not counted); `ExitSpecMode` and
  `GenerateDroid` cannot be enabled; the literal `tools: all` is rejected (omit the
  field instead). Unknown models and unknown or forbidden tools produce errors;
  missing descriptions or duplicate tools produce warnings. A project droid wins
  over a personal droid with the same name.
- **Source.** <https://docs.factory.com/harness/subagents> (accessed 2026-12-10).
- **Tradeoff.** Strict validation prevents a broken subagent from running with
  unintended powers but rejects otherwise reasonable configs; the always-on tools are
  not optional.
- **Rally: Adopt.** Permission configuration is code: rally should validate agent
  definitions before use and fail closed rather than discovering an invalid tool name
  at call time.

### mini-SWE-agent — environment and model as swappable adapters

- **Mechanism.** `Environment.execute(action)` is the only thing the agent knows about
  the world; implementations range from `LocalEnvironment` to Docker, Singularity,
  Bubblewrap, SWE-ReX and Modal. `Model.query(messages)` is the only thing it knows
  about the model; adapters cover LiteLLM, OpenRouter, Requesty, Portkey and
  response/tool-call variants. The same agent code runs on a laptop or in a benchmark
  sandbox.
- **Source.** <https://mini-swe-agent.com/latest/advanced/control_flow/> (accessed
  2026-12-10).
- **Tradeoff.** The lowest-common-denominator interface (text in, text out) loses
  provider-native features (structured tool calling, multimodal content) unless an
  adapter specifically adds them.
- **Rally: Adopt.** rally supports many providers and multiple execution locations
  (local, server, remote via Connect); keeping the agent core ignorant of both is
  what makes that matrix tractable.

### OpenHands SDK — one agent, swappable workspaces

- **Mechanism.** The SDK is four Python packages: `openhands.sdk` (agent,
  conversation, LLM, tool system, events, workspace base classes, skills, condenser,
  security), `openhands.tools` (pre-built tools), `openhands.workspace`
  (Docker/remote implementations) and `openhands.agent_server` (FastAPI +
  WebSocket). The same agent code runs locally (`LocalWorkspace`), in Docker
  (`DockerWorkspace`) or against a remote server (`RemoteAPIWorkspace`) by swapping
  only the workspace object. Components are stateless and immutable, typed with
  Pydantic.
- **Source.** <https://docs.openhands.dev/sdk/arch/overview> and
  <https://github.com/OpenHands/software-agent-sdk> (accessed 2026-12-10).
- **Tradeoff.** More packages and an explicit client/server contract mean more
  setup; the SDK is the source of truth while applications live in separate repos, so
  version compatibility across SDK, server and clients must be managed.
- **Rally: Adapt.** rally's TUI, local server and Connect relay already imply
  multiple deployment shapes; a workspace abstraction that lets the same agent run
  local, sandboxed or remote is exactly the boundary rally needs, and its crate split
  already approximates it.

---

## 8. Runtime, session and extension architecture

These are the mechanisms that decide how the loop, the session log and the extension
seams are shaped. They matter to rally because it already has an event-sourced
backend, a TUI plus server, and a plugin surface, and the cost of changing those
later is high.

### DeepSeek Harness — everything is a plugin: profiles, bundles and patch layers

- **Mechanism.** `dsh` is built on Cordis, a framework where plugins contribute
  services, typed events and reversible effects to a shared context. The model
  adapter, tool registry, session log and agent loop are all plugins, so each is
  replaceable from configuration and registrations unwind when a plugin unloads. A
  running app is a plugin tree composed at boot from ordered layers: a *profile*
  (named composition stored in the Harness home) lists *bundles* (distribution
  format for config rows and their code); layers then apply the profile's bundles,
  the profile's own `cordis.patch.yml`, the home patch and `--patch` overlays. A
  patch targets a row by id and replaces its whole config or inserts new rows.
  Shipped profiles are `web`, `headless`, `sdk`, `sdk-minimal` and `acp`, and
  `--dump-config` prints the tree so any row can be patched.
- **Source.** <https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md>
  (accessed 2026-12-10).
- **Tradeoff.** No privileged core means no single place to patch behavior; the
  project warns it is a developer preview with compatibility-breaking changes.
  Whole-row replacement makes patches blunt (changing one field restates the row),
  and every component must be designed as a seam from day one.
- **Rally: Defer.** rally's trait-based crates already point this direction, but a
  profile/bundle/patch runtime is a large architectural commitment with real
  complexity cost. Revisit after the harness work if plugin composition becomes a
  real user need.

### OpenClaw — one Gateway control plane with a typed WebSocket protocol

- **Mechanism.** Exactly one long-lived **Gateway** process per host owns every
  messaging surface and is the only place a channel session is opened. Control-plane
  clients and device **nodes** connect over WebSocket to one port (default
  `127.0.0.1:18789`). Frames are JSON: the first frame must be `connect`; then
  `{type:"req", id, method, params}` → `{type:"res", id, ok, payload|error}` and
  `{type:"event", event, payload, seq?, stateVersion?}`. TypeBox schemas define the
  protocol, JSON Schema is generated from them, and Swift models from the JSON
  Schema.
- **Source.** <https://docs.openclaw.ai/concepts/architecture> (accessed 2026-12-10).
- **Tradeoff.** One Gateway per host is a deliberate single point of coordination;
  events are not replayed, so clients must refresh on gaps; any non-JSON or
  non-connect first frame is a hard close; remote access needs Tailscale/VPN or an
  SSH tunnel.
- **Rally: Adapt.** rally also runs a long-lived local server beside a TUI and a
  relay. A typed, versioned request/event protocol with explicit discovery metadata
  is the shape its backend API needs to stay stable across clients; rally's existing
  HTTP/SSE API is the thing to version, not replace.

### OpenClaw — serialized turns with writer-claim fencing

- **Mechanism.** The session controller serializes turns **by physical session
  identity before global capacity admission**. Channel inputs choose a queue mode
  (`steer`, `followup`, `collect`, `interrupt`) over the same ordered input stream.
  Before streaming, an admitted run records a durable `activeWriterRunId`; every
  transcript append or rewrite must supply `expectedWriterRunId`, and the commit
  transaction verifies it still matches. A superseded run therefore cannot commit
  stale transcript data. A SQLite writer queue orders per-agent mutations, and a
  state-directory lock prevents two Gateways from owning the same state.
- **Source.** <https://docs.openclaw.ai/concepts/agent-loop> (accessed 2026-12-10).
- **Tradeoff.** Strong consistency costs complexity: run ids, expected-owner
  parameters on every write, and a lock that blocks a second process. Queue
  semantics also have to be re-derived for every input source.
- **Rally: Adopt.** rally persists sessions in SQLite while a TUI and a background
  service may both touch them. A writer-claim fence is a concrete, cheap answer to
  "a cancelled run must not overwrite the transcript".

### OpenHands SDK — the Action / Observation / Executor tool contract

- **Mechanism.** Tools are built from a typed action, a typed observation and an
  executor, with validation, error handling and security built in; MCP servers plug
  into the same tool system. Tools run alongside the agent in whatever environment
  the workspace configured (local, container or remote), not "through" the workspace
  API.
- **Source.** <https://docs.openhands.dev/sdk/arch/overview> (accessed 2026-12-10).
- **Tradeoff.** The typed schema is boilerplate per tool and must stay in sync with
  the executor; the docs point at source code as the source of truth for the tool
  list.
- **Rally: Adapt.** rally's tools (shell, read, edit, grep, MCP) benefit from one
  uniform action/observation contract so permissions, logging and replay work
  identically for built-in and MCP tools.

### Pi — the session as a tree, not a list

- **Mechanism.** Persistent sessions are JSONL files. Each entry has an ID and a
  parent reference, forming a tree; the active branch is the path ending at the
  current entry and supplies the history for the next model request. Continuing from
  an earlier entry creates another branch in the same file; forking and cloning copy
  selected history into a new session file.
- **Source.** <https://pi.dev/docs/latest/how-pi-works> (accessed 2026-12-10).
- **Tradeoff.** A tree needs a UI and mental model for switching branches, and the
  file keeps every branch (no automatic pruning). Reconstructing context from a
  branch costs work on every request.
- **Rally: Experiment.** rally stores sessions in SQLite; modelling messages as a
  parent-linked tree rather than a flat log makes branching, rewind and "continue
  from here" natural, and it composes with compaction entries. It is a storage-model
  change, so prototype it against rally's existing fork and seed features first.

### Cline — one harness split into a stateless loop and a runtime

- **Mechanism.** `@cline/sdk` re-exports `@cline/core` (Node runtime: sessions,
  built-in tools, persistence, hub support, automation), `@cline/agents`
  (browser-compatible stateless agent execution loop), `@cline/llms` (provider
  gateway and model catalogs) and `@cline/shared` (types, schemas, tool helpers,
  hooks, storage helpers). The same harness powers the CLI, desktop app, VS Code and
  JetBrains. An `Agent` is constructed with provider/model/key and a `maxIterations`
  bound, emits typed events and runs a prompt with `agent.run(...)`.
- **Source.** <https://docs.cline.bot/cline-sdk/overview> (accessed 2026-12-10).
- **Tradeoff.** The stateless loop needs the surrounding runtime for persistence and
  tools, so "stateless" is true of only one package; plugin hooks and the model
  gateway are separate contracts that must stay compatible.
- **Rally: Adapt.** rally wants the same split: a pure loop over messages and tools,
  a runtime that owns sessions and storage, and a provider gateway. Its crate layout
  already approximates this, and Cline's package boundaries are a working example to
  check against.

### Gemini CLI — a CLI/core split with the tool registry in the core

- **Mechanism.** `packages/cli` handles input, history, rendering, themes and
  configuration; `packages/core` is the backend: the API client, prompt construction
  and management, tool registration and execution, conversation/session state and
  server-side configuration. Tools are individual modules under
  `packages/core/src/tools/`. A turn: CLI sends input to core → core builds a prompt
  (history + tool definitions) → the API responds, possibly with a tool call → core
  executes it (asking the user first if it can modify the filesystem or run shell
  commands; read-only operations may proceed) → the result goes back to the API →
  the final response returns to the CLI for display.
- **Source.** <https://google-gemini.github.io/gemini-cli/docs/architecture.html>
  (accessed 2026-12-10).
- **Tradeoff.** The split adds an interface between frontend and backend but enables
  other frontends; the confirmation policy is per tool and can be coarse.
- **Rally: Adopt.** rally's TUI and server already separate presentation from
  execution; "core owns the loop and the tool registry" is the boundary to keep when
  it adds frontends.

### mini-SWE-agent — exceptions as the control flow

- **Mechanism.** `DefaultAgent.run` loops `step()`, and `step()` is
  `execute_actions(query())`. Exceptional conditions are exceptions inheriting from
  `InterruptAgentFlow`, each carrying messages appended to the trajectory:
  `Submitted` (task finished, detected when command output starts with the magic
  string `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`), `LimitsExceeded` (cost or step
  limit), `FormatError` (unparseable model output), `TimeoutError` (action took too
  long) and `UserInterruption`. The run loop catches them, appends the messages, and
  stops only when the last message has `role == "exit"`.
- **Source.** <https://mini-swe-agent.com/latest/advanced/control_flow/> (accessed
  2026-12-10).
- **Tradeoff.** Exception-driven flow is compact and extensible by subclassing but
  hides control flow from a casual reader; the finish condition is a magic string in
  shell output, which is model- and format-dependent.
- **Rally: Adapt.** A clean separation between "the loop" and "why the loop stopped",
  with every stop reason recorded in the trajectory, is worth copying. rally's run
  state should be a small set of explicit terminal reasons, not ad-hoc flags.

### mini-SWE-agent — cost and step limits enforced in the query path

- **Mechanism.** `Agent.query()` performs the model call **and checks cost/step
  limits** before returning, raising `LimitsExceeded` when a budget is hit; the
  exception message is added to the trajectory and the run ends.
- **Source.** <https://mini-swe-agent.com/latest/advanced/control_flow/> (accessed
  2026-12-10).
- **Tradeoff.** A hard limit can truncate a run that was about to finish; limits are
  per-run and the agent has no chance to negotiate a larger budget.
- **Rally: Adopt.** Every autonomous loop needs a budget: rally should enforce
  token/step/time limits in the loop itself, not only in the UI, and record the limit
  event in the session. The orchestration audit notes that a team currently has no
  total effort or cost bound, so this is a real gap.

### Amp — Orbs: a machine per thread

- **Mechanism.** An **orb** is a machine Amp creates per thread with the code, tools
  and plugins already set up. A prompt can be sent, the laptop closed, and the agent
  keeps working; threads are followed up from the CLI, web or mobile apps.
- **Source.** <https://ampcode.com/docs> (accessed 2026-12-10).
- **Tradeoff.** Remote execution costs money and adds lifecycle concerns (machine
  state, secrets, syncing with the local checkout); it is not the same as a local
  sandbox.
- **Rally: Defer.** rally's Connect relay already reaches other machines, so
  "session runs on a remote machine, client watches" is the same product shape. But
  the machine lifecycle and secrets model is a large product decision, so defer it
  behind the core harness work.

---

## 9. Evaluation

The evaluation entries are the evidence base for the rest of the plan. Two of them
are benchmarks rally could run, one is a study of harness cost, and one is a
project's self-reported score. The rule for all of them: a score is a property of a
model + harness + adapter + dataset version, never of a harness alone.

### HarnessTax — how much does the harness matter for coding agents?

- **What it is.** A controlled, paired study of *harnesses* rather than models
  (arXiv:2612.05657, UC Berkeley/Arena, submitted 2026-12-03). The harness is defined
  as "the layer around the model that provides its tools and manages the context it
  sees". For each model the harness is swapped while the model is held fixed, and
  cost and success rate are compared task by task. Cost is reconstructed per model
  call from recorded token usage and one official price list, and input cost is split
  into a *prefix* (system prompt, instructions, tool definitions, task) versus
  *accumulated context* (tool outputs and earlier model responses). One-at-a-time
  ablations cover subagents, tool set, tool-output handling and tool-description
  length in Codex, and compaction threshold in Claude Code.
- **Setup (the paper's).** Harnesses: Claude Code, Codex CLI and open-source Pi,
  with Cursor CLI on a subset of model/benchmark pairs. Eight models: Claude Fable 5,
  Opus 5.5, Opus 4.8, Sonnet 4.6, Haiku 4.5, GPT-5.6 Sol, GPT-5.6 Luna and Kimi K3.
  Benchmarks: SWE-bench Lite (30 tasks × 3 runs), Terminal-Bench 2.0 (30 × 3),
  Terminal-Bench 4.0 (63 × 1, CPU tasks) and Terminal-Bench Science 0.1 (70 × 1, six
  models). 7,092 runs, per-call records across 7,066 runs, 11,887 runs released.
  Effort "high" on SWE-bench Lite and TB2, "max" on TB4 and TB-Science. Official task
  containers on Harbor Hub or the team's own CPU hosts; the benchmark's official
  verifier; sandbox compute excluded from cost. Statistics: paired sign-flip test at
  5%, 95% paired bootstrap, Holm correction, and TOST to call two success rates
  *similar* only when a >10% gap is ruled out.
- **Source.** <https://arxiv.org/abs/2612.05657>, HTML at
  <https://arxiv.org/html/2612.05657v1> (accessed 2026-12-10).
- **Reported results (the paper's, not rally's).** Across SWE-bench Lite, TB2 and
  TB4, cost gaps are statistically detectable in **51 of 72** harness comparisons
  (**37** after Holm), versus **2 of 72** for success rate (**0** after Holm). In the
  36 comparisons with similar success rates, the harness tax (cost ratio) has a
  **median of 1.33×** and reaches **5.1×**. Claude Fable 5 on TB4: Claude Code costs
  **2.1×** Pi with **1.3×** the turns and no statistically detectable success gap.
  GPT-5.6 Luna on SWE-bench Lite: Claude Code is **5.1×** Pi, with subagents
  accounting for most of it. **Pi reaches the cost–success Pareto frontier on all
  four benchmarks** with only four tools, short instructions and no built-in
  subagents; it stays there in >99% of 10,000 bootstrap draws with Luna and ≥72%
  with another model. The provider's own harness never shows a statistically
  detectable success lead in 21 comparisons, and costs more than Pi in **17 of 21**
  (15 detectable, 10 after Holm). Controlled ablations: enabling subagents in Codex
  raises cost **3.0×** on TB2 with no success improvement; a smaller tool set lowers
  cost in **10 of 12** comparisons (4 detectable); capping tool outputs lowers cost;
  shorter tool descriptions produce no detectable cost change; compacting Claude
  Code earlier makes TB4 runs longer, moderate compaction raises cost, and
  aggressive compaction lowers success (each detectable). Variance decomposition:
  success-rate SD is **1.8 percentage points** across harnesses versus **15.9 points**
  across models in a fixed harness; cost SD is **1.5×** across harnesses versus
  **3.0×** across models.
- **Limitations (the paper's).** All four benchmarks are public, so models may have
  seen the tasks in training, which "could hide differences between harnesses". It
  does not measure user experience, safety or real user sessions, "where interactive
  features may justify their cost". It is expensive, so it covers three
  general-purpose harnesses plus Cursor on a subset. Statistical power is limited: it
  detects a true 10% success gap only about half the time on 30–63 tasks, and failure
  to detect is not equivalence, which is why TOST is used. Safety refusals cap
  measured success on TB4 and TB-Science. Cost excludes sandbox compute and uses one
  price list, and images/input processing can change outcomes on long tasks.
- **Rally: Adopt.** This is the most directly applicable evidence for rally's
  roadmap. rally is a harness around many providers, so the finding that harness
  choice moves cost far more than success argues for measuring rally's own per-task
  cost, keeping the model-facing tool surface small and the re-sent context lean.
  The prefix-versus-accumulated-context split is a concrete accounting model for
  [benchmark-and-evaluation.md](benchmark-and-evaluation.md), and the subagent result
  is a caution against making delegation default-on. None of these numbers are
  rally's.

### Terminal-Bench

- **What it is.** A benchmark with two parts: a **dataset of tasks** and an
  **execution harness** that connects a language model to a terminal sandbox. Each
  task has an English instruction, a test script that verifies success and a
  reference ("oracle") solution. The harness runs the agent's commands in a
  sandboxed terminal (Docker) and grades with the task's test script. Agents plug in
  through **adapters**; the leaderboard uses the `terminal-bench-core` dataset at a
  pinned version. The README cites Merrill et al., "Terminal-Bench: Benchmarking
  Agents on Hard, Realistic Tasks in Command Line Interfaces", ICLR 2026.
- **Setup.** Roughly 100 tasks in the beta; install with `uv tool install
  terminal-bench` (requires `uv` and Docker); a run looks like `tb run --agent
  terminus --model anthropic/claude-3-7-latest --dataset-name terminal-bench-core
  --dataset-version 0.1.1 --n-concurrent 8`. A newer framework, **Harbor**, is
  announced for running Terminal-Bench 2.0.
- **Source.** <https://github.com/harbor-framework/terminal-bench-1> (redirect from
  the laude-institute URL), <https://www.tbench.ai/docs> (accessed 2026-12-10).
- **Reported result.** There is no single headline score; it is a benchmark and
  leaderboard. The score is a success rate over tasks, and it is only comparable when
  the agent adapter, model, dataset name and dataset version are all pinned.
- **Limitations.** The suite is in beta at ~100 tasks and is explicitly being
  expanded. It requires Docker and `uv`. Scores are sensitive to the adapter, so a
  Terminal-Bench number describes a model–agent pair, not a model alone. Tasks are
  public, so contamination is possible. The repository was mid-migration to Harbor,
  so dataset/version references may move.
- **Rally: Adopt.** This is the benchmark shape that matches rally's product: a real
  terminal, real tools, end-to-end tasks. If rally is evaluated, it must be reported
  as a model–rally-harness pair with the dataset version pinned, and never compared
  to another harness's number without the same model and adapter conditions.

### SWE-bench

- **What it is.** Given a **codebase** and an **issue**, the model must produce a
  **patch** that resolves the issue. Instances are mined from real GitHub issues
  paired with the pull request that closed them. The evaluation harness runs each
  prediction in a Docker container built for that instance and grades the resulting
  repository state with the project's tests. arXiv:2310.06770, ICLR 2024 oral.
- **Setup.** **2,294** task instances from **12** popular Python repositories.
  Datasets include the full set, **SWE-bench Lite**, **SWE-bench Verified** (500
  problems confirmed solvable by human engineers, produced with OpenAI Preparedness),
  Multimodal and Multilingual. Evaluation is resource-heavy: x86_64, ≥120 GB free
  storage, 16 GB RAM, 8 CPU cores and fewer than `min(0.75 × cpu_count, 24)` workers.
  The current CLI is `swebench eval <dataset> -p <predictions> --run-id <id>`; the
  older `python -m swebench.harness.run_evaluation` form still works.
- **Source.** <https://arxiv.org/abs/2310.06770> and
  <https://github.com/SWE-bench/SWE-bench> (accessed 2026-12-10).
- **Reported result (the original paper's).** The best model at publication,
  Claude 2, resolved only **1.96%** of the issues, and the authors' fine-tuned
  SWE-Llama models also solved only the simplest issues.
- **Limitations.** v1 is Python-only; Docker evaluation is expensive and slow;
  results are cached by `run_id` + `instance_id`, so re-running with the same run id
  reuses old results even for a different patch; `arm64` support is experimental;
  public instances risk contamination; and the score depends on the agent scaffold
  that produces the patch, not just the model.
- **Rally: Adopt.** SWE-bench is the canonical issue→patch eval most coding harnesses
  quote, so rally needs to be able to run it through its own harness and report
  model+rally as a pair. Its container-per-instance design is also a template for
  rally's own eval sandboxing.

### mini-SWE-agent — the minimal baseline

- **What it is.** The project reports **>74% on SWE-bench Verified** with the minimal
  agent on its documentation site. Its authors are the SWE-bench/SWE-agent team, and
  it is used to generate predictions in the SWE-bench harness (`swebench infer ... -m
  gpt-5` is documented as using mini-SWE-agent).
- **Source.** <https://mini-swe-agent.com/latest/> and
  <https://github.com/SWE-bench/SWE-bench> (accessed 2026-12-10).
- **Tradeoff.** The score is the project's own claim; it was not independently
  reproduced for this document. A SWE-bench score is a model + agent + harness result
  that depends on the model, retries and scaffold, so it is not a property of the
  harness alone.
- **Rally: Adopt.** Include the minimal baseline in any rally benchmark effort: if a
  100-line loop is competitive, any extra rally machinery must show a measurable
  gain. This is not rally's result and must never be quoted as one.

---

## 10. What rally should not copy

Each item is a mechanism that looks attractive in one project but conflicts with
rally's requirements or with the evidence. The section reference points to the entry
that sources it.

1. **Approval-free tool defaults** (Amp, Pi). rally runs on the user's machine with
   repositories and MCP servers it did not write. A safe default has to come first;
   a permissive policy can be an opt-in on top (§7).
2. **In-process extensions with full process privileges** (Pi). rally's plugins are
   permissioned; loading arbitrary TypeScript into the agent process with no sandbox
   would undo that (§5, §7).
3. **A giant always-on `AGENTS.md`** (the failure OpenAI documents). It crowds out the
   task, makes everything important and rots. Keep it a table of contents (§6).
4. **Must-survive rules hidden in nested or path-scoped instruction files** (Claude
   Code). They are summarized away on compaction. If a rule must survive, it goes in
   the root file or in a reload contract (§1).
5. **Free-form compaction with no schema, budget or degraded flag** (the opposite of
   OpenClaw and Hermes). A summary nobody can test or audit is worse than a smaller,
   structured one (§1).
6. **Silent truncation of oversize requests** (OpenClaw's cut path). rally targets
   providers with different limits; keep the full request addressable and log the
   decision instead of dropping the middle (§1).
7. **Whole-row patch replacement as the primary extension model** (DeepSeek's
   Cordis layers). It is powerful but blunt: changing one field restates the whole
   row, and review becomes hard. Defer it until plugin composition is a real need
   (§8).
8. **Memory as the place for mandatory rules** (Codex's own documentation warns
   against it). Memory is a recall layer; rules belong in `AGENTS.md` and config
   (§4).
9. **Multi-agent by default.** Anthropic reports about 15× the tokens of chat for
   multi-agent systems, and HarnessTax measured 3.0× cost for Codex subagents on TB2
   with no success improvement. Delegation stays explicit, budgeted and measured (§3,
   §9).
10. **Compaction-triggered memory consolidation** (Letta's Dreaming). It couples two
    unrelated features and spends tokens at the worst moment; consolidation should
    have its own trigger and budget (§4).
11. **A repository map as a substitute for reading files** (Aider). The map is a
    navigation index; treating it as retrieval hides the code the task actually
    needs (§6).
12. **A multi-level model precedence with no visible explanation** (Factory). If
    rally adopts pin → tier → inherit → fallback, it must surface which rule won,
    or users will be surprised by which model ran (§3).
13. **An unbounded subagent-description index at startup** (Claude Code warns at
    15,000 combined description tokens). Descriptions are context; they need a
    budget (§3).
14. **Autonomy levels as a replacement for fine-grained permission rules** (Factory).
    A coarse level is a UX layer, never the enforcement (§3, §7).
15. **Cross-harness benchmark comparisons.** A Terminal-Bench or SWE-bench score
    belongs to a model + harness + adapter + dataset version. Quoting it as if it
    were the harness's alone is the most common evaluation error (§9).

---

## 11. Cross-cutting conclusions

These are synthesis across the entries above, not claims from any single page.

1. **Context is a three-tier budget.** Every serious harness separates a cheap
   always-visible index (tool names, skill descriptions, a memory header, a repo
   map), a full on-demand load (schema, skill body, file), and a derived summary
   (compaction). The recurring bug is that tier three silently loses tier one; the
   fix is a written reload contract (Claude Code) or a log from which the view is
   derived (DeepSeek, OpenHands).
2. **Compaction should be an event over an immutable record, not an edit.** Pi's
   summary entry, OpenHands' Condensation event and DeepSeek's shadowed range are
   three strengths of the same idea. Prune deterministically before paying for a
   summary, align boundaries to tool pairs, and expose a degraded flag.
3. **Keep the model-facing surface small; defer the rest only with evidence.**
   Pi and mini-SWE-agent are competitive with four tools and one tool. Deferred MCP
   schemas (Claude Code, Hermes) are promising but add round trips and can make the
   model think a capability does not exist. Whatever is visible must be fixed for
   the step (DeepSeek).
4. **Subagents are isolation first, parallelism second.** Inheritance should reduce
   capability, never add it (Codex); ids are identity and names are for the model
   (DeepSeek); a follow-up should resume the same child and a child should be
   compactable (Amp). The cost is multiplicative and must be budgeted.
5. **Memory splits by cost profile, and none of it belongs in mandatory rules.**
   Bounded always-in-context facts, searchable history and procedural skills each
   need their own budget and write gate. No competitor here needs a vector database
   by default. For rally, all of it lives in rally's own directories and is opt-in.
6. **Sandbox and approval are two layers.** Codex is the clearest: OS enforcement
   plus an approval policy, protected paths inside writable roots, deny-wins network
   rules. Products with no permission system (Pi) are the counter-example. rally
   should not conflate "the user approved the command" with "the process cannot
   escape".
7. **The log is the architecture.** A harness that can replay exactly what the model
   saw is easier to debug, fork, compact and audit. rally's event-sourced SQLite
   backend is an advantage; the work is enforcing "model-visible means logged" and
   deriving the prompt as a pure projection.
8. **Evaluation must report the pair and the cost.** A rally number must state the
   model, the rally commit, the dataset version and the adapter, and include cost
   with the prefix/accumulated-context split. Success rate alone hides the effect
   HarnessTax actually found.

---

## 12. UNKNOWN and limits

- Vendor documentation is self-reported: it describes mechanisms, not measured
  outcomes. No claim in this document that a mechanism *works* is independently
  verified.
- The HarnessTax HTML was truncated after roughly 445 of 2,823 lines; the main text
  and limitations were read, but appendix-level detail was not.
- The `pi-mono` repository URL now redirects to `earendil-works/pi`; they are the
  same project, and the old URL lands on the new one.
- mini-SWE-agent's >74% on SWE-bench Verified is project-reported and was not
  independently reproduced. Cline's JetBrains plugin is not open source; only its
  shared agent core is documented.
- Which provider tokenizers are accurate for rally's `/4` estimate, whether
  Bedrock's `inputTokens` includes cache tokens, and similar rally-internal
  measurement questions are UNKNOWN and are listed in the current-state audit, not
  resolved here.
- Whether an OS sandbox (Seatbelt, `bwrap`+seccomp, or a container boundary) is
  available in each environment rally runs in is UNKNOWN; Codex's own docs note that
  containers can block it.
- The cost of deferred tool loading on rally's actual models is unmeasured. It is
  marked **Experiment** for that reason.

---

## 13. Obsidian ecosystem: ICOR, myPKA, Claudian

Three projects that put an agent inside a notes vault. Facts are from
[notes/research-c-obsidian.md](notes/research-c-obsidian.md) (accessed 2026-12-12),
which cites the primary URLs repeated per entry. None of these projects is a memory
backend: each makes the vault the agent's working directory or context.

### ICOR Obsidian — the vault as a commercial product

- **Mechanism.** ICOR Obsidian is the Obsidian product line of myICOR / Paperless
  Movement S.L.: a ready-made vault (ICOR stage folders, plugins, the INKLINE theme)
  built around the Input → Control → Output → Refine methodology. The product page
  names fourteen plugins (the free tier ships six core ones) plus expansions, and
  prices the complete vault at $79/month, with a one-off "Inner Circle" tier. The
  version at fetch was "ICOR Obsidian 3.0 · Beta". The schema is expressed in plugin
  behaviour (templates and typed links), not in a published machine-checkable schema
  file; the concrete frontmatter schema and the vault/theme terms are UNKNOWN.
- **Source.** <https://myicor.com/obsidian> (fetched 2026-12-12; recorded in
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §1.1–1.5, §1.7).
- **Tradeoff.** A polished, opinionated system with a hosted backend (ICOR Connect
  brings the myICOR membership into the vault), but closed as a design: the schema
  cannot be read or validated independently, and the metadata split per plugin is
  not published.
- **Rally: Reject** as a dependency or integration target. rally's knowledge schema
  must be its own, validator-driven and repository-readable (HO-41); a commercial
  vault product is not a component and its licence forbids reuse (next entry).

### ICOR Obsidian — an AI panel on the user's own account

- **Mechanism.** ICOR Agents is a chat panel inside the vault that "runs on your own
  Claude or ChatGPT account, knows the open note, files every conversation as a note
  and asks before it changes anything". The community index describes it as bots
  working from the vault's own rules, skills and schema, on Claude Code, Codex or the
  user's own API key. ICOR Terminal opens a shell in the vault, so any harness can be
  run there. The transport (whether it spawns CLIs or calls an HTTP API) is UNKNOWN
  from public sources, and no token budget or retrieval mechanism is stated.
- **Source.** <https://myicor.com/obsidian> and the Obsidian community plugin index,
  as recorded in [notes/research-c-obsidian.md](notes/research-c-obsidian.md)
  §1.3–1.5.
- **Tradeoff.** Uses the user's existing subscription or key and gates writes behind
  a one-shot "asks before changing anything" approval, but it is Claude-centric, has
  no published retrieval or budget design, and its conflict handling is that single
  approval, not a merge policy.
- **Rally: Adapt.** The idea worth taking is the thin in-vault panel plus an explicit
  write-approval boundary (HO-45, `H-PK8`), not the product. rally would talk to its
  own API and permissions, never a vault-as-memory model.

### ICOR Obsidian — PolyForm Shield licensing

- **Mechanism.** The plugins' public repositories are licensed under **PolyForm
  Shield 1.0.0**, not an OSI licence (GitHub reports `NOASSERTION`). Its non-compete
  clause permits any purpose except providing a product that competes with the
  licensor's software or a product the licensor provides using it; the stated line
  of business is personal knowledge, productivity and life management software for
  Obsidian.
- **Source.** <https://raw.githubusercontent.com/myicor/icor-for-life-chat/main/LICENSE>
  (fetched 2026-12-12; see [notes/research-c-obsidian.md](notes/research-c-obsidian.md)
  §1.6).
- **Tradeoff.** Reading for inspiration is fine; copying code, vendoring or forking
  is not, and a rally-powered interface that markets itself as a practical substitute
  could fall inside the non-compete. The vault content and theme have separate,
  UNKNOWN terms.
- **Rally: Reject** for any code reuse. Treat ICOR plugin source as inaccessible:
  no vendoring, no fork, no copy. This is a licence boundary, not a quality judgment.

### myPKA — a JSON concept schema with deterministic validators

- **Mechanism.** myPKA is a folder of Markdown contracts plus stdlib-only Python
  scripts, not a plugin or server. `.mypka/icor-concepts-1.json` (`id:
  icor-concepts/1`) is one schema holding 8 rooms, 19 content concepts, 16 team
  concepts, 29 types (each field with `required`, `kind`, enum values, relation
  targets, `only_when`), link rules and a versioning policy (additive within a
  major; renames or new required fields bump the id). `check-icor-concepts.py`
  proves the JSON and the prose guidelines cover each other, checks internal
  integrity, and runs `--self-test` as a negative control (planted defects must
  fail); `validate-team.py` checks the team tree. The stated rule is "code for
  anything a machine could tell you got wrong; instructions only for what a machine
  could not".
- **Source.** <https://github.com/myICOR/myPKA> (fetched 2026-12-12; see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §2.3).
- **Tradeoff.** Unusually rigorous for its age, but it is a young single-org
  experiment with rapid schema churn (v5→v6→v7) and no support schedule. Its schema
  is specific to the ICOR methodology, so the *pattern* transfers better than the
  content. MIT applies from 7.0.0 across the prose and code; earlier prose carried
  share-alike/non-commercial terms, so only 7.0.0+ is a clean reference.
- **Rally: Adapt.** Use the pattern for HO-41: one machine-readable schema, prose
  guidelines that must agree with it, a validator with a negative control, and
  templates for new notes. re-implement it in rally's own style; do not copy the
  content or the brand.

### myPKA — resolver-based retrieval instead of RAG

- **Mechanism.** There is no embedding, vector store or RAG. `resolve.py` is "the
  only code that turns a concept into a place and the only code that finds the myPKA
  root": it reads `sources.yaml`, the manifests and the schema, stats the homes, and
  never writes, moves, opens a network connection or starts a subprocess. Retrieval
  is an index plus this resolver plus `SOPs/INDEX.md` and skill pointers to SOPs.
  No token or context budget is stated (UNKNOWN whether myPKA measures one).
- **Source.** <https://github.com/myICOR/myPKA> (see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §2.4).
- **Tradeoff.** Deterministic and cheap, but not semantic: it finds what the schema
  names, not what the user means. It also relies on the host's own AGENTS.md
  truncation rather than a budget of its own.
- **Rally: Adapt.** The resolver is a good model for rally's project→vault-subdirectory
  mapping and for scoping (HO-41/HO-22): deterministic path resolution, no network,
  no writes. Semantic search remains optional and separate.

### myPKA — provenance, freshness and keep-both conflict policy

- **Mechanism.** Immutable `myicor_id` per agent, ISO timestamps, session logs in
  `YYYY/MM/`, a manifest with content hashes and the source commit, an `updated`
  stamp that session-start compares against what the source implements
  (`COMPATIBLE / DEGRADED`), a human-in-the-loop consolidation SOP, and a
  file-level conflict policy: the updater never deletes and never overwrites an
  edited file; its new version lands beside as `<file>.update`. Journal entries carry
  `status: durable/superseded`.
- **Source.** <https://github.com/myICOR/myPKA> (see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §2.5).
- **Tradeoff.** Safe and human-readable, but no semantic three-way merge and no
  automatic resolution: the human decides. The manifests are a second bookkeeping
  layer to maintain.
- **Rally: Adapt.** Use this for HO-23's provenance/freshness fields and HO-46's
  write-back review: hash plus observed-at, keep-both on conflict, never delete, and
  mark superseded rather than overwriting.

### myPKA — the "AI team" as Markdown contracts

- **Mechanism.** A root `AGENTS.md` makes the orchestrator ("Larry") the default role and says it must launch specialists through the host's subagent mechanism; each specialist has `AGENT.md` (frontmatter role contract), a bio and `SOUL.md`. Host discovery is per-file shims generated by `scaffold-init.py` from the vault's frontmatter (Claude Code, Codex, Gemini CLI, Cursor).
- **Source.** <https://github.com/myICOR/myPKA> (see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §2.1–2.2).
- **Tradeoff.** Portable across hosts and readable, but it depends on each host's subagent feature and on generated shims staying in sync.
- **Rally: Adapt.** It is the same "Markdown agent definitions + generated host shims" idea rally already has; worth cross-checking rally's agent-file schema against it, not adopting the team model wholesale.

### Claudian — a provider registry of harness adapters

- **Mechanism.** Claudian is a desktop-only Obsidian plugin that embeds coding agents in the vault (the vault is the agent's cwd). Its `ProviderRegistry` has one directory per backend: `claude` (Anthropic Claude Agent SDK), `codex` (app-server JSON-RPC over stdio), `deepseek` (DeepSeek Harness Remote client), `grok` and `antigravity` (ACP over stdio), `opencode` (HTTP client to a spawned `opencode serve`), `pi` (RPC over stdio), plus shared `acp`. A `ProviderModule` declares capabilities (native history, fork, steer, image attachments, reasoning control, rewind modes), a model policy, chat UI config, a subagent adapter, a history service, settings storage and `createExecutionBackend`.
- **Source.** <https://github.com/YishenTu/claudian> (fetched 2026-12-12; see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §3.2–3.4).
- **Tradeoff.** A clean adapter seam and a mature, MIT-licensed, well-tested plugin
  (747 test files), but a single maintainer, a bus factor, and an explicit policy
  that new-provider PRs are not accepted.
- **Rally: Adapt.** The `ProviderModule` capability declaration is a good checklist for any rally client or ACP bridge: say what you support, don't discover it at runtime.

### Claudian — the OpenCode adapter speaks the v2 /api surface, not OpenAI

- **Mechanism.** The `opencode` adapter spawns `opencode serve --stdio --hostname 127.0.0.1 --port 0`, sets `OPENCODE_PASSWORD` to a fresh random secret, and sends `Authorization: Basic base64("opencode:" + password)` on every request. It appends `?location[directory]=<cwd>` to every call, waits for one JSON `{url}` readiness line on stdout, streams `GET /api/event` as SSE (waiting for `server.connected`), and parses the `{data: …}` envelope. It reads `/api/model`, `/api/session`, `/api/session/{id}/message`, and posts prompt, command, model/agent switch, compact, interrupt and inbox-cancel. It is explicitly **not** an OpenAI-compatible client: a search of its tree for `/v1/chat/completions`, `/v1/responses` or `baseURL` found nothing. The version gate accepts only a `2.x` `--version`.
- **Source.** <https://github.com/YishenTu/claudian> (see
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §3.5, §3.5a).
- **Tradeoff.** This is API conformance with rally's own v2 surface (rally's `generated.rs` has the same route family, `Envelope::Location` is `{location:{directory}, data}`, `auth.rs` fixes the Basic username to `opencode`, and rally honours `OPENCODE_PASSWORD`), so it needs no Claudian code. But it depends on Claudian's internal expectations, which are not a supported contract, and it is a compatibility shim rather than an integration.
- **Rally: Experiment.** The cheapest read-mostly path to "rally in Obsidian" appears to be rally-side conformance, not a new plugin. It must be prototyped against a live `rally serve --stdio` with a fake provider and must never point the client at `opencode.db`. No code is copied from Claudian.

### Claudian — unverified conformance edges

- **Mechanism.** The note lists what has not been executed end to end: the exact `--version` output format; whether `serve --stdio` prints the readiness line before any other stdout; per-field SSE payload equality (only event-type names and endpoint families were checked); whether rally's `/api/experimental/job` supports `descendants=true`; Claudian's expectation of `opencode.db` under `XDG_DATA_HOME/opencode` (rally owns `rally.db`); and the undocumented session-tools plugin bridge, which rally does not have. Claudian's managed launch artifacts also layer `OPENCODE_CONFIG_CONTENT` over user config, and whether rally merges it the same way is unknown.
- **Source.** [notes/research-c-obsidian.md](notes/research-c-obsidian.md) §3.5b
  (the primary URLs are in §3.5a of that note).
- **Tradeoff.** Each item is a possible break in a demo that otherwise looks compatible. They are conformance gaps on rally's side, not evidence that the vault-as-memory model is right.
- **Rally: Experiment** with these marked UNKNOWN-pending-verification: no claim that the adapter works until each is executed or explicitly disabled. HO-44 is where they are closed.

---

## Appendix: where each project appears

| Project | Sections |
|---|---|
| Claude Code | 1, 2, 3, 5 |
| OpenAI Codex | 3, 4, 6, 7 |
| DeepSeek Harness | 1, 2, 3, 8 |
| Hermes Agent | 1, 2, 4, 5, 7 |
| Letta / MemGPT | 3, 4, 5 |
| Aider | 6 |
| OpenClaw | 1, 7, 8 |
| OpenHands SDK | 1, 7, 8 |
| Amp | 1, 3, 7, 8 |
| Pi | 1, 2, 5, 7, 8 |
| Cline | 3, 5, 7, 8 |
| Gemini CLI | 3, 8 |
| mini-SWE-agent | 2, 7, 8, 9 |
| Factory Droid | 3, 7 |
| HarnessTax | 9 |
| Anthropic (long-running) | 4 |
| Anthropic (multi-agent research) | 3 |
| OpenAI (harness engineering) | 6 |
| Terminal-Bench | 9 |
| SWE-bench | 9 |
| ICOR | 13 |
| myPKA | 13 |
| Claudian | 13 |
