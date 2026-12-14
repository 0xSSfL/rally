# Research A — Agent-harness mechanisms worth studying

Access date for every source below: **2026-12-10**. All pages were reachable.
Most were fetched directly; the Claude Code pages other than the context-window
page were surfaced through web search against the same official
`code.claude.com/docs` domain and are quoted from their own text.

Method: for each target I read the primary documentation (official docs site
and/or official repository), then extracted only mechanisms that a coding
harness actually has to implement. Claims below are documented claims unless
explicitly marked as my inference. Each target has 3–5 mechanisms.

Read with rally's own constraints in mind: rally owns its data
(`~/.config/rally`, `~/.local/share/rally`, `rally.db`), and never opens or
writes another tool's storage. Everything below is *design inspiration read
from public docs*, not an integration proposal.

---

## 1. Claude Code (Anthropic)

Sources: <https://code.claude.com/docs/>, specifically
`/en/context-window`, `/en/how-claude-code-works`, `/en/skills`,
`/en/sub-agents`, `/en/features-overview`.

### 1.1 Layered context assembly with an explicit "what survives compaction" contract

**Mechanism.** Before the first prompt, Claude Code loads the system prompt,
CLAUDE.md (or AGENTS.md in its place), auto memory, MCP tool *names* and skill
*descriptions* into context. As it works, file reads, path-scoped rules that
match the touched file, and hook output accumulate. On `/compact` (or the
automatic pass near the auto-compact window) the conversation is replaced by a
structured summary, and then a documented list of things is reloaded from disk
rather than trusted to the summary:

- project-root CLAUDE.md and unscoped rules (reloaded from disk),
- auto memory (reloaded),
- skill descriptions (rebuilt from current skills),
- the git status snapshot (re-read fresh),
- the plan written in plan mode (reloaded),
- path-scoped rules and nested CLAUDE.md files (reloaded on demand),
- up to five of the most recently modified files Claude read or edited,
- invoked skill bodies, up to a per-skill and total token limit,
- background commands and background subagents keep running, and Claude is
  reminded which ones are alive.

Hooks matching the `compact` source are also re-run and their output is
appended to the compacted context.

**Source.** <https://code.claude.com/docs/en/context-window> (accessed
2026-12-10).

**Tradeoff / limitation.** The docs are explicit that detailed instructions
from early in the conversation *may be lost* in the summary, and that
path-scoped rules and nested CLAUDE.md files are summarized away because they
live in message history. If a rule must survive, it has to be in the
project-root CLAUDE.md or have no `paths:` frontmatter. Repeated auto-compaction
can also thrash: if one file or tool output refills the window immediately, it
stops after a few attempts and surfaces an error instead of looping. Users can
set the trigger (`/autocompact 500k`), compact with a focus
(`/compact focus on the auth bug fix`), or compact a selected range through
`/rewind`.

**Relevant to rally because ...** rally has a TUI with long sessions and a
compaction story to design: the valuable part is not "summarize", it is the
explicit reload contract that distinguishes disk-backed context (cheap to
restore, always current) from conversation-derived context (lossy, must be
budgeted). rally's config and AGENTS.md discovery already has the disk-backed
half; a compaction policy should name what it reloads, what it re-attaches
with a budget, and what it deliberately drops.

### 1.2 Deferred MCP tool schemas via tool search

**Mechanism.** MCP tool *definitions* are deferred by default and loaded on
demand through tool search, so until a specific tool is used only tool names
and server instructions consume context. The context-window page's token table
illustrates the intent: MCP tool names cost ~120 tokens at startup versus the
schemas that would otherwise be attached to every request.

**Source.** <https://code.claude.com/docs/en/how-claude-code-works>
("When context fills up"), accessed 2026-12-10.

**Tradeoff / limitation.** Deferral trades static per-turn tokens for a lookup
step: the model must decide it needs a tool it cannot fully see and spend a
request discovering it. It also depends on the model writing a good query
(see the more detailed Hermes treatment in §4.3). The docs describe the
savings, not a benchmark for the lookup cost.

**Relevant to rally because ...** rally has MCP support (`crates/rally-mcp`)
and the same problem: every connected server's schema sits in every request.
A deferral layer with a small always-visible manifest is a concrete,
low-risk optimization for the harness.

### 1.3 Skills as progressive disclosure with frontmatter control

**Mechanism.** A skill is a `SKILL.md` plus supporting files. Descriptions load
at session start; the body loads only when used, either because the model chose
it or the user typed `/skill-name`. Frontmatter controls invocation:
`disable-model-invocation: true` keeps even the description out of context, and
`skillOverrides` in settings can do the same for skills you did not write.
Claude Code follows the Agent Skills open standard and adds extensions such as
invocation control, subagent execution and dynamic context injection.

Content lifecycle is deliberate: a rendered SKILL.md enters the conversation
as one message and persists across turns; it is not re-read later. Re-invoking
an identical skill inserts a short "already loaded" note instead of a second
copy; changed content is appended in full. After compaction, the most recent
invocation of each skill is re-attached, keeping the first 5,000 tokens of
each, under a combined 25,000-token budget filled newest-first.

**Source.** <https://code.claude.com/docs/en/skills>, accessed 2026-12-10.

**Tradeoff / limitation.** Persistence cuts both ways: guidance that should
apply for the whole task works well as standing instructions, but a large skill
is truncated after compaction (the beginning is kept, so important content
must be near the top), and older skills can be dropped entirely when the total
budget is exceeded. Descriptions still cost tokens every request unless
explicitly suppressed.

**Relevant to rally because ...** rally already has a skill system; the
documented budget policy (per-skill cap, total cap, newest-first refill after
compaction, dedupe on re-invocation) is exactly the kind of detail a harness
must decide once and write down, and it composes cleanly with a compaction
contract.

### 1.4 Subagents as context isolation, with fresh vs. forked context

**Mechanism.** A subagent runs in its own context window with its own system
prompt, tool access and permission rules, and sends its own requests (counted
against the same usage limits). A non-fork subagent starts fresh: its initial
context is the agent's own system prompt plus environment details, the
delegation task message, the full CLAUDE.md hierarchy (unless
`omitClaudeMd`), a git status snapshot, any preloaded skills named in its
`skills` field, and a sibling roster when it has `SendMessage` and other named
agents exist. A "fork" instead starts with a copy of the parent conversation.
Subagents support their own auto-compaction; `autoCompactWindow` in frontmatter
can lower the trigger (minimum 100,000 tokens). "Agent teams" covers a
coordinated set of sessions Claude spawns and supervises; background agents run
many independent sessions in parallel.

**Source.** <https://code.claude.com/docs/en/sub-agents>, accessed 2026-12-10;
overview in <https://code.claude.com/docs/en/features-overview>.

**Tradeoff / limitation.** Descriptions of subagents are themselves context:
the docs warn when the combined description tokens exceed 15,000 at startup.
Non-fork subagents do not see the parent's output style or auto memory, and a
subagent's window is sized by its own model, not the parent's. Forking avoids
re-briefing but pays the parent's context cost in the child. Each subagent's
requests cost tokens, so delegation is not free.

**Relevant to rally because ...** rally's team/subagent ideas need a precise
answer to "what does the child see": fresh, forked, or a named preset, plus
which model, tools, permissions and memory blocks it inherits. Claude Code's
split between a fresh context with the CLAUDE.md hierarchy and a fork that
copies the conversation is a clean taxonomy to copy conceptually.

---

## 2. OpenAI Codex

Sources: <https://developers.openai.com/codex/>,
<https://openai.com/index/harness-engineering/>, plus the Codex pages for
subagents, skills & plugins, approvals/security, and memories.

### 2.1 AGENTS.md as a table of contents, docs/ as the system of record

**Mechanism.** OpenAI's harness-engineering post describes building a product
with no manually written code and discovering that a giant AGENTS.md fails:
it crowds out the task, makes everything "important", rots instantly, and
cannot be mechanically verified. Their replacement is a short AGENTS.md
(roughly 100 lines) that acts as a map, with the real knowledge in a structured
`docs/` tree: `design-docs/` with an index and core beliefs, `exec-plans/`
(active, completed, tech-debt tracker), `generated/db-schema.md`,
`product-specs/`, `references/` (e.g. vendored `llms.txt` files), plus
top-level ARCHITECTURE.md, DESIGN.md, FRONTEND.md, PLANS.md, PRODUCT_SENSE.md,
QUALITY_SCORE.md, RELIABILITY.md and SECURITY.md. Plans are first-class
checked-in artifacts with progress and decision logs. Dedicated linters and CI
jobs validate that the knowledge base is current, cross-linked and structured;
a recurring "doc-gardening" agent opens fix-up PRs for stale docs.

**Source.** <https://openai.com/index/harness-engineering/> (published
2026-02-11), accessed 2026-12-10.

**Tradeoff / limitation.** This only works when the team invests in the
verification tooling and in keeping docs in the repository. Knowledge that
lives in chat threads or people's heads is simply invisible to the agent; the
post frames that as the design constraint, not a bug. It also assumes
repository-local, versioned artifacts are the only durable source of truth.

**Relevant to rally because ...** rally reads AGENTS.md and has its own
`docs/phases/` record. The "map, not manual" rule plus mechanical validation is
directly applicable: rally's AGENTS.md should stay short and point at
`context.md`, `docs/USAGE.md` and phase records rather than accumulating rules,
and a doc-gardening check could be a later harness feature.

### 2.2 Subagents with per-agent TOML configuration

**Mechanism.** Codex spawns specialized agents in parallel and consolidates
their results in one response; each subagent thread is visible in the app.
Built-ins are `default`, `worker` and `explorer`. Custom agents are standalone
TOML files in `~/.codex/agents/` (personal) or `.codex/agents/` (project), each
requiring `name`, `description`, `developer_instructions`. A file may set
`model`, `model_reasoning_effort`, `model_reasoning_summary`,
`model_verbosity`, and can *disable* capabilities (`features.shell_tool`,
`features.apps`, `features.plugins`, `features.memories`,
`features.request_permissions_tool`) and individual skills. Agents inherit the
parent's permissions, provider and MCP servers; a custom agent file cannot
override `sandbox_mode`, `approval_policy`, `model_provider` or `mcp_servers`.
Global `[agents]` settings include `max_concurrent_threads_per_session`,
`default_subagent_model`, `default_subagent_reasoning_effort` and
`interrupt_message`. Resolution order for model/effort: explicit spawn value →
`[agents]` default → parent value → model default.

**Source.**
<https://developers.openai.com/codex/agent-configuration/subagents>,
accessed 2026-12-10.

**Tradeoff / limitation.** The docs state the rationale plainly: context
pollution and context rot degrade the main thread, and subagents cost more
tokens because each does its own model and tool work. Parallel *write-heavy*
work is discouraged ("agents editing code at once can create conflicts and
increase coordination overhead"); read-heavy exploration, tests, triage and
summarization are the recommended uses. Subagents inherit the parent sandbox,
so delegation cannot create a stricter boundary than the parent chose.

**Relevant to rally because ...** rally is building team/subagent collaboration
(`plan/team-collaboration`). Codex's "inherit permissions, cannot override
sandbox/mcp/provider, may only reduce capabilities" rule is a sound default for
rally's subagent definition format, as is per-agent model/reasoning with an
explicit resolution order.

### 2.3 Skills and plugins as the packaging layer

**Mechanism.** A *skill* packages a name, description, workflow instructions
and supporting resources (templates, examples, schemas, connected tools). A
*plugin* is an installable bundle that can contain skills, MCP servers and
lifecycle hooks for the Codex runtime. ChatGPT and Codex share one plugin
directory; Codex invokes skills with `$` mentions (ChatGPT uses `@`). The
model can choose a skill automatically when the request matches, or the user
can select it.

**Source.** <https://developers.openai.com/codex/skills-and-plugins>,
accessed 2026-12-10.

**Tradeoff / limitation.** Skills are only as good as their descriptions and
the model's judgment about when to load them; the docs' guidance is to keep a
skill to one focused task. Plugins widen the supply chain (they can ship MCP
servers and hooks), so trust is a real concern. The page does not specify a
token budget or deferral scheme for skill content.

**Relevant to rally because ...** rally already has skills and plugins; the
interesting separation here is packaging: skill = instructions + resources,
plugin = distribution unit that may also wire MCP servers and hooks. That is a
cleaner boundary than treating every extension as one kind of object.

### 2.4 Two-layer sandbox: OS enforcement plus an approval policy

**Mechanism.** Codex combines a *sandbox mode* (what commands can technically
do) with an *approval policy* (when it must ask). Defaults: network off, writes
limited to the workspace, `Auto` = `workspace-write` + `on-request` for
version-controlled folders and `read-only` otherwise. Enforcement is
OS-level: macOS Seatbelt via `sandbox-exec` with a policy profile; Linux
`bwrap` plus `seccomp`; Windows MXC (with elevated/unelevated legacy fallbacks);
WSL2 uses the Linux implementation (WSL1 no longer supported). The workspace
includes the current directory and `/tmp`. Even inside writable roots,
`.git`, `.agents`, `.codex` and `.aws` are recursively read-only. Network, when
enabled, can be constrained by a `network_proxy` with allowlist-first domain
rules (`deny` always wins, `*.example.com` vs `**.example.com` semantics,
loopback/private blocked by default, best-effort DNS-rebinding checks). A
separate `auto_review` reviewer agent can evaluate approval requests that are
already required, with a risk policy that fails closed on errors.

**Source.**
<https://developers.openai.com/codex/agent-approvals-security>, accessed
2026-12-10.

**Tradeoff / limitation.** The sandbox may not work inside containers that
block namespaces, setuid bwrap or seccomp; the docs then recommend relying on
the container boundary and running with `danger-full-access` inside it, which
means the inner sandbox is gone. Approval fatigue pushes users toward
`--yolo`; the auto-review middle ground costs extra model calls. Web search
defaults to a cached index specifically to reduce prompt-injection exposure,
which also means less fresh results.

**Relevant to rally because ...** rally runs shell tools and has a
persistent PTY. Codex's layering (technical sandbox vs. approval policy),
protected paths inside writable roots, and deny-wins network allowlists are
concrete requirements worth encoding in rally's tool execution policy. rally
should also note the container caveat: detect when the OS sandbox is
unavailable instead of silently degrading.

### 2.5 Local memories as a background, bounded recall layer

**Mechanism.** Local Codex memories are off by default (`[features] memories =
true` enables them). After eligible prior chats go idle, Codex generates memory
files in the background under `$CODEX_HOME/memories/` or `memories_v2/`
(version selectable via `memories.version`), redacting secrets from generated
fields and skipping active or short-lived sessions. It can skip generation when
the remaining rate-limit percentage is below a configured threshold.
`/memories` controls per-chat whether the current chat may read memories or
contribute to future ones. Settings include `memories.generate_memories`,
`memories.use_memories`, `memories.disable_on_external_context` (keep chats
that used MCP/web/tool-search out of generation), and separate extraction and
consolidation models. The docs explicitly say memories are a recall layer, not
a place for rules that must always apply (those belong in AGENTS.md).

**Source.** <https://developers.openai.com/codex/customization/memories>,
accessed 2026-12-10.

**Tradeoff / limitation.** Memories lag: updates happen in the background
after a chat has been idle, not at its end. They are generated state that users
should not hand-edit as a control surface, and they can capture the wrong
assumption. Privacy controls matter because the store is derived from prior
chats; the docs warn to review files before sharing a Codex home.

**Relevant to rally because ...** rally's data-ownership rule means any memory
feature must live entirely in rally's own directories and be opt-in. Codex's
design choices worth copying are: off by default, per-chat read/write controls,
exclusion of tool-assisted chats, secret redaction, and an explicit "not for
mandatory rules" statement.

---

## 3. DeepSeek Harness (DeepSeek AI, `dsh`)

Sources: <https://github.com/deepseek-ai/deepseek-harness> and its `docs/`
tree (`architecture.md`, `subsystems/tools.md`, `subsystems/subagent.md`,
`subsystems/compaction.md`).

### 3.1 Everything is a plugin: profiles, bundles and patch layers

**Mechanism.** `dsh` is built on Cordis, a framework where plugins contribute
services, typed events and reversible effects to a shared context. The model
adapter, tool registry, session log and agent loop are all plugins, so each is
replaceable from configuration and registrations unwind when a plugin unloads.
A running app is a plugin tree composed at boot from ordered layers: a
*profile* (named composition stored in the Harness home) lists *bundles*
(distribution format for Cordis config rows and their code); layers then apply
the profile's bundles, the profile's own `cordis.patch.yml`, the home patch,
and `--patch` overlays. A patch targets a row by id and replaces its whole
config or inserts new rows. Shipped profiles are `web`, `headless`, `sdk`,
`sdk-minimal` and `acp`; `dsh --profile web --dump-config` prints the tree so
any row can be patched.

**Source.**
<https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md>,
accessed 2026-12-10.

**Tradeoff / limitation.** No privileged core means no single place to patch
behavior; the repo warns it is a developer preview with compatibility-breaking
changes. Whole-row replacement makes patches blunt (to change one field you
restate the row). The layering is powerful but demands that every component be
designed as a seam from day one.

**Relevant to rally because ...** rally is already a multi-crate workspace with
trait-based seams (AI, tools, MCP, plugins). The profile/bundle/patch layering
is a stronger version of that idea: rather than compile-time defaults, a user
can compose and patch the whole runtime. It is a possible long-term direction
for rally's plugin story, though the complexity cost is real.

### 3.2 The append-only session log as the single source of model context

**Mechanism.** The session log is explicitly "the source of the context the
model sees"; `deriveMessages()` projects model history from it. Durable
`SessionEvent`s (`turn/*`, `step/*`, `system/message`, `user/message`,
`assistant/message`, `assistant/attempt`, `tool/*`) are appended and broadcast
through `session/event`. Each `assistant/message` embeds the exact compact
timed stream that produced its assembled content; `assistant/attempt` retains
settled failed/retried/cancelled attempts *without* adding model history.
Fork, resume, transcripts, telemetry and persistence all derive from these
settlements. The project's rule is "**Model-visible means logged**": every
model request must be reconstructable from the log, so new model-visible
inputs require session events, and plugins changing message content register
pure message projections. Storage is versioned JSONL (`session.vN.jsonl`,
optionally zstd) with adjacent `vN -> vN+1` migration packages and exclusive
publication of a successor generation; committed generations are never
renamed, replaced or deleted.

**Source.**
<https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md>,
accessed 2026-12-10.

**Tradeoff / limitation.** A log that must reconstruct everything grows, and migrations are a permanent maintenance burden; the repo invests heavily in that machinery. Anything the model saw but that was not logged is treated as a bug, which is a strict discipline for plugin authors. Compaction must also be expressed as log events rather than by mutating history (see §3.3).

**Relevant to rally because ...** rally has `rally-storage` and a SQLite-backed session model. The "model-visible means logged" invariant is a strong test for rally's event schema: if the TUI can show something the model saw but the log cannot replay it, resume and fork are already broken. rally need not copy JSONL generations, but the invariant and the separation of `assistant/message` (history) from `assistant/attempt` (diagnostics without history) are directly useful.

### 3.3 Compaction as a capability seam expressed in the log

**Mechanism.** Compaction is an optional capability, not part of the agent-loop spine: a Service Definition (`ctx.compaction`), a provider (e.g. `dsh-compaction-basic`) and a human consumer (`/compact`). It adds three log-only session events via declaration merging: `compaction/start` (acquires a log-recorded lock; `turn` number or `null` for manual), `compaction/summary` (summary, optional raw provider output and usage, shadowed range and seqs, shadowed token count, provider/model), and `compaction/end` (releases the lock, records error). The summary itself rides on a separate `user/message` with `surfaceOp: { op: 'replace', startSeq, endSeq }`, because only message-producing events reach the model. The lock brackets the whole operation, so a crash leaves a detectable orphaned `start` rather than a false `end`. Before range selection, an optional tool-result pruner deterministically replaces over-budget text middles (keeping rich blocks, measuring code points) with pruned results that cite the shadowed node. Region boundaries preserve tool-call/result pairing but not whole turns. Triggers are `pressure` and `context-overflow`; `compactNow()` is the manual idle path; image offload is its own declaration.

**Source.**
<https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/compaction.md>,
accessed 2026-12-10.

**Tradeoff / limitation.** The docs note a single oversized retained unit or request envelope "cannot be repaired through surface compaction". Summaries are lossy by nature; the design mitigates that by keeping the original events shadowed (replay can recover them) and by pruning deterministically before paying for a summary. The lock/orphan machinery is complexity that only pays off once crashes and concurrent compaction are real.

**Relevant to rally because ...** rally will need compaction in long TUI sessions. The patterns worth borrowing: (a) express compaction as events with a lock and an explicit shadowed range instead of destructive rewrite; (b) prune cheap tool results before an LLM summary; (c) align boundaries to tool-call/result pairs; (d) keep manual and automatic paths on the same engine. rally's storage can implement the same semantics in SQLite transactions.

### 3.4 Scoped tool registry with a per-step tool snapshot

**Mechanism.** `ctx.tools` is a scoped registry: tools register per agent scope, registries can include other registries, and `ToolRestriction` applies an allow/deny filter over *inherited* tools (the restricting scope's own registrations stay exempt). Each scope selects a *root* registry; a native root exposes tools directly, while a PTC root exposes a single `run_code` entry and binds the other tools inside programs. Before each model step, `AgentLoop` captures `ctx.tools.getAll(agent)` as a `ToolStep`; the step declares exactly those tools, and calls to a tool added or replaced while the model is responding fail as `UNKNOWN_TOOL` until the next step. Execution goes through a shared pipeline with `tools/pre-execute`, `tools/execute` wrappers, and `tools/post-execute` waterfalls; a `ToolGuard` is a final monotonic policy that can only deny, never re-allow. Concurrency is opt-in per tool via `isConcurrencySafe`. Model-facing schemas are an explicit allowlist projection, so execution/presentation callbacks never leak onto the wire.

**Source.**
<https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/tools.md>,
accessed 2026-12-10.

**Tradeoff / limitation.** Snapshotting at step granularity means a mid-response tool change is not visible until the next step, which is safe but can surprise. Composition failures (two definitions under one name, inclusion cycles) must be handled explicitly; the registry lists all conflicting definitions and only the deciding scope fails. Writing the typed schema DSL and output declarations is real per-tool work.

**Relevant to rally because ...** rally's `rally-tools` needs exactly these properties: per-agent tool sets, subagent restriction, a guarded pipeline with pre/post hooks, and a stable declaration per request so the model cannot call a tool that appeared mid-stream. The monotonic guard (deny-only) is a good safety primitive for rally's permission rules.

### 3.5 Subagent tree built on one activation API with a provider seam

**Mechanism.** Subagents are managed through a unified activation API: `startActivation` handles both local children and external executions; capability flags validate requested options (`agentPreset`, `outputSchema`, `depthLimit`, agent options). A local child has a durable Session and at most one live activation; the manager reserves identity and capacity, prepares the child through its backend, and owns input admission, cold resume and child-first disposal. Providers are registered under names (`spawn`, `fork`, ACP, external CLIs, DSH SDK); each may contribute parent history as a seed (fork) or start fresh. Capacity is per subagent tree with `running`/`limit`. Messages flow within the tree (`sendMessage` steers a running target or starts an idle one; only an absent target cold-resumes), and names are model-facing paths from a root called `lead` while Session ids remain the execution identity. A parent-owned `subagentCatalog` projection makes descendants discoverable in stable pre-order without reading child logs; Agent Teams adds task policy and a shared board on top.

**Source.**
<https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/subsystems/subagent.md>,
accessed 2026-12-10.

**Tradeoff / limitation.** The docs acknowledge that external backends are single-execution (no follow-up messages), that names are conveniences while ids are authority, and that a cold target resumes under the tree root without restoring its creation ancestors. The API surface is large (activations, capacity, catalog, disposal, model selection, prompt/interrupt remotes) because it tries to unify local and external children; that is powerful but heavy.

**Relevant to rally because ...** rally's team/subagent plans can reuse the shape: one tree per root, capacity limits, a durable child session per local subagent, a catalog projection instead of scanning logs, and a provider seam so a subagent can be a local rally session, a fork, or an external agent CLI. The "ids are identity, names are for the model" rule is worth adopting directly.

---

## 4. Hermes Agent (Nous Research)

Sources: <https://github.com/NousResearch/hermes-agent>,
<https://hermes-agent.nousresearch.com/docs/> — pages for architecture, memory,
skills, tool search, and context compression.

### 4.1 Small, bounded, curated memory with a frozen system-prompt snapshot

**Mechanism.** Two files form persistent memory: `MEMORY.md` (agent notes; 2,200 chars ≈ 800 tokens) and `USER.md` (user profile; 1,375 chars ≈ 500 tokens), under `~/.hermes/memories/`. At session start they are rendered into the system prompt as a frozen block with a header showing store, usage percentage and counts, entries separated by `§`. The agent edits them with a `memory` tool (`add`, `patch` with substring matching, `remove`); there is deliberately no `read` action because content is injected. Writes over the limit fail with an error naming the overage and listing current entries, forcing the agent to consolidate in one batch. Memory is per agent profile. External providers (Honcho, Mem0, Hindsight, etc.) run alongside, never replacing the built-in stores. Entries are scanned for prompt-injection/exfiltration patterns and invisible Unicode before acceptance.

**Source.**
<https://hermes-agent.nousresearch.com/docs/user-guide/features/memory>, accessed
2026-12-10.

**Tradeoff / limitation.** The frozen snapshot is intentional to preserve prefix caching, but it means a memory written now is invisible to the running session and only appears in the next one. The budget is tiny by design (roughly 1,300 tokens total), so it holds facts, not procedures (skills are the recommended home for those). Two processes sharing one home can compound entries, so the docs say one agent per Hermes home. `write_approval` gates only the memory tool, not direct file edits by other tools.

**Relevant to rally because ...** rally needs a memory story that respects its own data directories. The important lesson is the split: always-in-context bounded memory vs. on-demand searchable history vs. procedural skills, each with a different cost profile. The frozen-snapshot/cache tradeoff and the "error instead of silent eviction" policy are decisions rally should make explicitly.

### 4.2 Skills as progressive-disclosure procedural memory, including agent-authored ones

**Mechanism.** Skills live in `~/.hermes/skills/` (plus optional external dirs and project-local `.hermes/skills` or `.agents/skills`). Loading is three-level: `skills_list()` returns name/description/category (~3k tokens), `skill_view(name)` returns full content and metadata, `skill_view(name, path)` returns one reference file. SKILL.md has YAML frontmatter with optional `platforms`, conditional activation (`fallback_for_toolsets`, `requires_toolsets`, `fallback_for_tools`, `requires_tools`), and config settings. The agent can create and edit its own skills via `skill_manage` (create/patch/delete/write_file/remove_file); with `skills.write_approval: true` every write is staged under `~/.hermes/pending/skills/` for `/skills approve|reject`. Project-local skills are not auto-loaded from untrusted clones: `hermes skills trust` is required, and each project skill is security-scanned with quarantine on a dangerous verdict. Skill installs from the hub are scanned and recorded in a lock file. The system prompt stays fixed during a conversation; a skill installed mid-session is announced in the next user message, and the prompt picks it up at the next compaction.

**Source.**
<https://hermes-agent.nousresearch.com/docs/user-guide/features/skills>, accessed
2026-12-10.

**Tradeoff / limitation.** The always-present index costs ~3k tokens. External skill directories are not a write-protection boundary. Agent-authored skills are a supply-chain risk, hence the approval gate and scanner. A skill's body stays in context for the rest of the session once loaded (the docs' oversized-body lint warns past ~24k chars), so big skills compete with the task.

**Relevant to rally because ...** rally's skills are user-authored today; agent-authored skills would need exactly this gate. The trust model for project-local skills (explicit trust + scan + quarantine) is a good template for rally's `.opencode`-compatible project config discovery, and the "prompt stays fixed, changes announced next turn" rule is a cache-friendly compromise rally could copy.

### 4.3 Tool Search: tiered, budgeted deferral of tool schemas

**Mechanism.** When Tool Search is active, MCP and non-core plugin tools are removed from the model-visible tools array and replaced by three bridge tools: `tool_search(queries, limit?)`, `tool_describe(names)`, `tool_call(calls)`. Core built-ins stay eager unless named in `tools.tool_search.defer`. Disclosure is tiered: tier 0 = nothing deferred (pass-through); tier 1 = bridge plus a name+description manifest of deferred tools that fits the budget (degrading per server to names-only); tier 2 = bare bridge plus one line per server when even names exceed the budget. Budget is `min(threshold_pct % of context, listing_max_tokens)` (defaults 5% and 4,000). Search is BM25 over tool name, source server, description and parameter names with Snowball stemming; a result must contain the query's rarest token, and a relevance floor requires matching half of the query's answerable terms (from four terms up). The catalog is stateless across turns (rebuilt from current tool definitions), scoped to the session's toolsets, and `tool_call` unwraps the bridge so hooks, approvals and guards run against the real tool name.

**Source.**
<https://hermes-agent.nousresearch.com/docs/user-guide/features/tool-search>,
accessed 2026-12-10.

**Tradeoff / limitation.** The docs list the inherent costs: one or two extra round trips on first use of a deferred tool; loaded schemas are cached as conversation history but never benefit from the system-prompt cache; the provider cannot validate deferred arguments natively, so Hermes validates locally and the MCP server remains responsible for what it cannot check; smaller models write worse search queries; editing toolsets invalidates the prompt cache. They also note the manifest exists because benchmarks showed models otherwise substituted visible core tools or declared a capability nonexistent.

**Relevant to rally because ...** this is the most detailed public description I found of a deferred-tool design, and rally has MCP plus a growing tool catalog. The tiered manifest + rare-token retrieval + stateless catalog are all implementable in `rally-tools`/`rally-mcp`, and the documented failure modes (models ignoring hidden tools) are exactly what a rally implementation should test.

### 4.4 Dual-layer context compression with provider usage anchors

**Mechanism.** Two independent layers: gateway session hygiene (fixed 85% of context, before the agent runs, safety net for long-lived messaging sessions) and the in-loop `ContextCompressor` (default 50%, configurable via `compression.threshold`, per-model overrides). The compressor asks a *usage anchor* first: the provider's last prompt/completion counts plus a rough estimate of only the messages appended since, persisted on the session row so it survives restarts. The algorithm is four phases: (1) prune old tool results (cheap, no LLM); (2) choose boundaries, aligned so tool_call/result groups are never split; (3) generate a structured summary (Goal, Constraints, Progress Done/In Progress/Blocked, Key Decisions, Relevant Files, Next Steps, Critical Context) with an auxiliary model; (4) assemble head + summary + tail, sanitizing orphaned tool pairs. Subsequent compactions *update* the previous summary rather than starting over. `in_place: true` (default) rewrites the live message list under the same session id and soft-archives pre-compaction turns (still searchable via `session_search`), instead of rotating to a new session id. `tail_mode: lean` keeps a small clamped tail and carries continuity in the summary: identifier-preserving session log, mechanically extracted anchors (PR numbers, SHAs, paths, error strings), verbatim user messages, and a `session_search` recovery pointer. The engine is pluggable via a `ContextEngine` ABC and `context.engine` config.

**Source.**
<https://hermes-agent.nousresearch.com/docs/developer-guide/context-compression-and-caching>,
accessed 2026-12-10.

**Tradeoff / limitation.** The docs are candid: the summary model must have a window at least as large as the main model's, otherwise the middle turns are dropped *without* a summary. Estimates remain in several paths (appended deltas, post-tool fallback, tail sizing). Summary calls can stall; a failure cooldown (60/300/900s) prevents re-firing every turn, and repeated stalls fall back to a deterministic summary. Compression is lossy; `in_place` keeps searchability, but the model only sees the summary.

**Relevant to rally because ...** rally can copy the layering cheaply: deterministic pruning first, summary second; boundaries aligned to tool pairs; an updateable summary; an anchor-based token estimate rather than a character heuristic; and archival of what was dropped so a search tool can recover it. The "summary model window" failure mode is a concrete bug to guard against in rally's own compaction.

### 4.5 Terminal backends as the sandbox boundary

**Mechanism.** The terminal tool (and everything that runs through it) can execute on six built-in backends: local, Docker, SSH, Modal, Daytona and Vercel Sandbox, plus plugin backends such as Singularity/Apptainer. The architecture documents this as the "Tool Backends" column next to the tool registry; `execute_code` is a separate sandboxed code-execution tool. Daytona and Modal provide serverless persistence (the environment hibernates when idle). Env-var passthrough to sandboxes is an explicit config surface (`terminal.env_passthrough`, plus skill-declared variables), and `credential_files.py` handles file-based credentials.

**Source.** <https://github.com/NousResearch/hermes-agent> (README) and
<https://hermes-agent.nousresearch.com/docs/developer-guide/architecture>,
accessed 2026-12-10.

**Tradeoff / limitation.** Isolation quality depends entirely on the chosen backend; `local` is no sandbox at all. Passing credentials into sandboxes is a deliberate tradeoff. The docs describe the backends, not a uniform policy layer, so permissions differ per backend.

**Relevant to rally because ...** rally already has a persistent PTY and shell tools. A backend seam for execution (local now, container/SSH later) matches rally's "seam" style and lets the sandbox policy be a property of the backend rather than scattered through tool code. rally should keep the default local and make the boundary explicit.

---

## 5. Letta / MemGPT

Sources: <https://docs.letta.com/> and its pages for memory, MemFS, subagents
and skills.

### 5.1 MemFS: a git-backed memory filesystem projected as a real checkout

**Mechanism.** An agent's long-term memory is part of its state, held in a git repository that belongs to the agent (hosted by Letta for cloud agents). MemFS projects that repository onto whatever computer the agent runs on as a real checkout, so the agent reads and edits memory with ordinary file tools. Every edit is committed; for cloud-backed agents commits push to the hosted repo and other projections pull them, giving version history and conflict resolution. Memory is addressed by path: the memory labelled `persona` is `persona.md`. Files at the memory root are loaded into the system prompt on every turn; directories with their own `MEMORY.md` index stay out of context until needed, with names acting as signposts. Skills live under `$MEMORY_DIR/skills` and are versioned with memory. Memory subagents (dreaming, memory doctor) use git worktrees to update memory concurrently without blocking the main agent. Search is ordinary file search by default; an optional MemFS Search mod adds keyword and (with QMD) semantic/hybrid search. Conversation-history search is separate.

**Source.** <https://docs.letta.com/concepts/memfs> and
<https://docs.letta.com/configuration/memory>, accessed 2026-12-10.

**Tradeoff / limitation.** No semantic/vector index by default, so recall depends on the agent knowing where to look or on the optional mod. Cloud memory storage is capped (5 MiB free, 50 MiB Pro per memory repository, counting the latest snapshot of each branch/tag, not history). Local-only agents must back up their own repository. The system-prompt cost of root files is paid every turn, which is why the directory-index scheme exists.

**Relevant to rally because ...** this is a clean answer to "how do we have memory without a vector database": a versioned directory tree in rally's own data dir, root files always in context, deeper material indexed by MEMORY.md and read on demand. It also composes with rally's existing file tools and keeps data ownership simple (one repo under `~/.local/share/rally/`).

### 5.2 Subagents with fork-by-default context and background execution

**Mechanism.** The main agent launches subagents with the `Agent` tool. By default a new subagent *forks* the main conversation (full context); `fork_context: false` starts it with only the prompt. The subagent runs autonomously with its own system prompt, tools and model, and its final message is returned to the main agent. It runs in the background: the tool returns a receipt with a task ID immediately, a completion notification is injected into the conversation later, and `SendAgentMessage` can steer it or reply to the launcher; `TaskStop` stops it. On Letta Cloud, a fresh non-forked subagent runs as an *ephemeral conversation* linked to the main agent (sharing its MCP servers and secrets) rather than a separate agent. Custom subagents are Markdown files with YAML frontmatter in `.letta/agents/` or `~/.letta/agents/`, with `name`, `description`, optional `tools`, `model`, `memoryBlocks` (specific list, `all`, or `none`) and `skills`; the body is the system prompt. Built-ins are `recall` (read-only history search), `init` (memory initialization) and `reflection` (background consolidation). An existing stateful agent can be deployed as a subagent by `agent_id`.

**Source.** <https://docs.letta.com/configuration/subagents>, accessed
2026-12-10.

**Tradeoff / limitation.** Forking is convenient but duplicates the parent's context cost in every child; starting fresh saves tokens but requires a good brief. Model and tools are configured independently (changing a subagent's model does not change its tools). Background receipts mean the parent must handle asynchronous completion. Project-level subagents override global ones.

**Relevant to rally because ...** rally's subagent design needs the same fork/fresh switch and memory-block scoping. "Ephemeral conversation on the same agent" is an interesting middle option: the child shares identity and secrets with the parent but not a full agent. rally's team work could map this onto its own session model.

### 5.3 Dreaming: background memory consolidation as a subagent workload

**Mechanism.** "Dreaming" runs background subagents that review recent conversations, consolidate useful lessons and update memory without interrupting active work. It is configured with `/sleeptime` (CLI) or Dream settings (app), and can run after a set number of completed agent steps or when the context window is compacted. An optional "Agent reviews before applying" setting has the agent review and revise proposed memory updates in a second background conversation (more tokens, and explicitly *not* a user approval). For larger cleanups the agent can reorganize memory; the workflow backs up the repository before splitting/merging/restructuring.

**Source.** <https://docs.letta.com/configuration/memory>, accessed 2026-12-10.

**Tradeoff / limitation.** Consolidation costs tokens and can encode wrong lessons; the review step is model-to-model, not human-in-the-loop. Triggering on compaction couples two features that may have nothing to do with each other. Letta's cloud memory size limits also bound what consolidation can keep.

**Relevant to rally because ...** rally wants session memory without unbounded growth. Treating consolidation as an ordinary background subagent (with a budget and a review pass) fits rally's subagent machinery better than a special-purpose daemon, and it can run entirely inside rally's own data directory.

### 5.4 Skills with agent-scoped persistence through memory

**Mechanism.** Letta Code implements the Agent Skills standard and loads skills from four scopes: project (`.agents/skills/`), computer (`~/.letta/skills/`), agent (`${MEMORY_DIR}/skills/`, inside MemFS), and bundled skills shipped with the harness. Agent-scoped skills are cloned to whatever computer the agent works on, so they persist with the agent's identity rather than the device; project-scoped skills belong to the repo and are not managed by Letta Code. `/skill-name` invokes one explicitly; the agent otherwise decides. `letta install <skill-source> --agent <id>` installs into an agent's MemFS, and skills are versioned along with memory.

**Source.** <https://docs.letta.com/configuration/skills>, accessed 2026-12-10.

**Tradeoff / limitation.** The docs warn that skills can contain malware or prompt injection and should only come from trusted sources. Agent-scoped skills consume memory storage (cloud caps apply). Precedence across four scopes must be understood to know which copy wins.

**Relevant to rally because ...** rally's skills currently live in config directories. Letta's separation of "belongs to the project" vs "belongs to the agent" vs "belongs to the machine" is a useful taxonomy for rally, especially for portable agent identity across machines (rally's Connect fleet).

---

## 6. Aider repository map

Sources: <https://aider.chat/docs/repomap.html>,
<https://aider.chat/2023/10/22/repomap.html>.

### 6.1 Tree-sitter-derived structural map sent with every request

**Mechanism.** Aider builds a concise map of the whole git repository using tree-sitter to extract symbol definitions (classes, functions, methods, types) from source files, and includes the "critical lines" of each definition (signatures, decorators) rather than full bodies. The map is sent to the model alongside each change request, so the model sees the API surface of the repo and how it is organized. It also lets the model ask for specific files; aider then offers to add them to the chat context. Tree-sitter replaced an older ctags-based map, which brought full call signatures, pip-installable language wheels (`py-tree-sitter-languages`) instead of requiring `universal-ctags`, and a foundation for future work.

**Source.** <https://aider.chat/docs/repomap.html> and
<https://aider.chat/2023/10/22/repomap.html>, accessed 2026-12-10.

**Tradeoff / limitation.** The map is syntax-based, not semantic: it knows definitions and references, not types or runtime behavior. It only covers languages with tree-sitter grammars. It is context, not retrieval: it costs tokens on every request, and the model still has to ask for the right files.

**Relevant to rally because ...** rally has `rally-git` and a Rust codebase; a tree-sitter or syn-based symbol map is a cheap way to give the model "where things are" without reading files. For Rust specifically, `syn` can extract items and signatures without a tree-sitter dependency.

### 6.2 Graph ranking under a token budget

**Mechanism.** Each source file is a node, and edges connect files that have dependencies. A graph-ranking algorithm (the docs call it "a graph ranking algorithm"; the blog describes ranking identifiers by how often other parts of the code reference them) selects the most relevant portions of the map to fit the active token budget. `--map-tokens` sets that budget (default 1k), and aider adjusts it dynamically: it usually stays within the setting, but expands significantly when no files have been added to the chat, because then the repo map is the only context about the codebase.

**Source.** <https://aider.chat/docs/repomap.html>, accessed 2026-12-10.

**Tradeoff / limitation.** Ranking by reference frequency favors central, heavily used symbols and may omit exactly the leaf code a task needs. A 1k default is small; expansion when the chat is empty helps discovery but can crowd out the actual prompt. The graph is file-level, so it has no notion of a change's semantics.

**Relevant to rally because ...** this is a concrete, dependency-light alternative to embedding-based code search: build a symbol graph, rank, cut to budget, and let the model request files. rally could ship it as an optional context provider with a configurable budget, and its "expand when no files are in chat" rule is a neat adaptive touch.

### 6.3 The map as a navigation affordance, not just context

**Mechanism.** The two documented benefits are complementary: (a) the model may already have enough context from signatures alone to use a module's API, and (b) if it needs more, it uses the map to decide which files to look at, and aider adds them to the chat on request. In aider's workflow the user still decides which files are editable (`/add`), and the blog lists automatic identification of files-to-change as future work.

**Source.** <https://aider.chat/2023/10/22/repomap.html>, accessed 2026-12-10.

**Tradeoff / limitation.** The loop depends on the model asking well and on the user approving file additions; it is not autonomous. Read-only context files and editable files are distinct concepts the user must manage.

**Relevant to rally because ...** rally's TUI already has file context concepts. Treating the map as a navigational index that produces follow-up reads (rather than as a substitute for them) maps naturally onto a tool the model can call ("request file X") and keeps the context budget honest.

---

## 7. Cross-cutting patterns (synthesis)

These are my synthesis across the sources above, not claims from any one page.

1. **Progressive disclosure is the dominant context strategy.** Every serious harness defers something: tool schemas (Claude Code, Hermes), skill bodies (Claude Code, Hermes, Letta), repo details behind a map or an index (Codex, Aider, Letta MemFS), memory directory trees (Letta). The recurring design is a cheap always-visible index plus an on-demand full load, and the recurring bug is that hidden capabilities become invisible to the model (Hermes documents models substituting visible tools or declaring a capability nonexistent).
2. **Summaries are lossy; harnesses differ in what they reload instead.** Claude Code has an explicit post-compaction reload table. Hermes updates the previous summary and keeps a searchable archive. DeepSeek expresses compaction as log events with a shadowed range so replay can recover. rally should decide, per context item, whether it is reloaded, re-attached with a budget, or summarized.
3. **The durable log vs. the live surface is a real architectural axis.** DeepSeek makes the log the source of truth and derives the model surface from it; Hermes rewrites in place but archives; Claude Code summarizes and reloads. A harness that can replay exactly what the model saw is easier to debug and fork.
4. **Subagents are context isolation first, parallelism second.** The documented motivation is context pollution/rot, and the hard design questions are what the child inherits (fork vs. fresh), which model/tools/memory it gets, how permissions are inherited (Codex: inherit sandbox, may only reduce capabilities), and how results come back (summary, background receipt, catalog).
5. **Sandbox and approvals are two layers, not one.** Codex is the clearest: OS-enforced sandbox (Seatbelt, bwrap+seccomp) plus an approval policy, with protected paths inside writable roots and deny-wins network rules. Hermes treats the execution backend as the boundary. rally should not conflate "the user approved the command" with "the process cannot escape".
6. **Memory splits by cost profile.** Always-in-context bounded facts (Hermes 1.3k tokens; Letta root files), searchable history (Hermes SQLite+FTS5 session_search; Letta conversation search), and procedural skills (all three). None of them use a vector DB by default. A harness that gives each layer its own budget and its own write gate is easier to reason about than one big memory blob.
7. **Everything-is-a-seam enables real configuration.** DeepSeek's Cordis profiles/bundles/patches and rally's trait-based crates point the same direction: the model adapter, tool registry, session log and loop should each be replaceable. The cost is that every feature must be designed against an interface, and patch layers can be blunt.

---

## 8. Gaps / things I could not verify

- No page was unreachable, so nothing above is marked unverified.
- I did not benchmark any of these harnesses; all effectiveness statements are the vendors' own documentation.
- For DeepSeek Harness I read the architecture and four subsystem docs; I did not audit its source code.
- For Claude Code, the skills/subagents/features pages were surfaced through web search against the official domain rather than fetched one by one; the context-window page was fetched directly. All quotes are from the official docs text.
- Codex's "harness engineering" post describes an internal experiment at OpenAI; its practices are documented, not independently evaluated.
