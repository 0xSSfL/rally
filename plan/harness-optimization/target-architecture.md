# Target architecture

- **Status:** planning document. No code, no schema, no crate is created by it.
- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Inputs:** the four notes in [`notes/`](notes/) — `audit-core.md`,
  `audit-orchestration.md`, `research-a.md`, `research-b.md`.
- **What this document is:** rally's proposed future architecture, stated as
  eight conceptual layers with one owner each. For every layer it says what is
  responsible, which existing rally components are reused, and whether the new
  work lands in an existing crate or genuinely needs a new one.

---

## 0. Purpose and rules of the document

The goal is not a rewrite. rally already has a working agent runtime, context
pipeline, tool registry, team machinery and storage. The goal is to give each
responsibility a clear owner, so that later work can be placed instead of
accumulating in whatever file happened to be open.

Two rules apply to every section:

1. **Facts are separated from design.** Everything under **Reused today
   (facts)** comes from the two audits and carries a file path (and line
   numbers where the audit gave them). Everything under **Proposed (design
   hypothesis)** is a proposal, informed by the two research notes; it is
   labelled `H-…` and is not a commitment. Open questions are tracked in
   [open-decisions.md](open-decisions.md).
2. **Ownership is explicit.** Each layer names one primary owner crate or
   module. "Everyone touches it" is the failure mode this document exists to
   prevent.

---

## 1. Non-negotiable constraints

These hold in every layer below and are not up for redesign:

- **rally owns its data.** rally reads and writes only its own XDG directories
  (`~/.config/rally/`, `~/.local/share/rally/`, `~/.local/state/rally/`,
  `~/.cache/rally/`, resolved by `crates/rally-util/src/global.rs`). It never
  opens or writes another tool's storage.
- **`rally.db` is authoritative for live state.** Sessions, events, team
  generations, task-board rows, claims, credential bindings and runtime
  bookkeeping live in rally's own SQLite database and kv store. Anything else
  (a memory file, a summary, a projection, a dashboard) is derived and
  rebuildable, never the source of truth.
- **Obsidian is a notes vault, not a team task board.** Team tasks, claims,
  reviews and message delivery stay in rally's kv/DB (`team:<root>:task:<n>`,
  `subagent-claim:…`, `subagent-task:…`). External notes are never the place
  where team state is read or written.
- **No automatic access to personal or creative vaults.** rally does not
  discover, index or open a user's Obsidian vaults on its own. A vault is
  reached only when the user explicitly invokes a notes skill for a path they
  name; any indexing is an explicit, opt-in, read-only import into rally's own
  store. (This is a decision adopted by this plan, consistent with the
  data-ownership rule above; it is not yet written in `context.md` and would
  need to be added there if adopted.)
- **Compatibility surfaces stay.** `.opencode/`, `OPENCODE_*` variables,
  `@opencode/ai/providers/*` package ids and the upstream HTTP shape keep their
  names on purpose. They are formats, not another tool's storage.
- **The provider request stays the contract.** Any intelligence added below
  must ultimately produce a normal provider request; no layer may require a
  provider-specific side channel.

---

## 2. The layer map

Eight layers, one owner each. Arrows show which layer feeds which; the dashed
arrows show the measurement loop.

```mermaid
flowchart TB
  subgraph L1["1 · Agent Runtime"]
    RT["turn loop · step · session · team runtime · retries<br/>rally-core, rally-server"]
  end
  subgraph L2["2 · Context Intelligence"]
    CX["prompt · instructions · history · lower · estimation · compaction<br/>rally-core"]
  end
  subgraph L3["3 · Tool Intelligence"]
    TI["registry · schemas · output bounds · MCP · CodeMode<br/>rally-tools, rally-codemode, rally-mcp"]
  end
  subgraph L4["4 · Repository Intelligence"]
    RI["git state · worktrees · symbols · path-scoped instructions<br/>rally-git, rally-repomap, rally-tools"]
  end
  subgraph L5["5 · Persistent Knowledge"]
    PK["bounded memory · history search · explicit external notes<br/>rally-storage, rally-core"]
  end
  subgraph L6["6 · Skill Learning"]
    SL["skill discovery · loading · authoring gate · effectiveness<br/>rally-config, rally-tools"]
  end
  subgraph L7["7 · Adaptive Orchestration"]
    AO["task profile · model roles · accounts · team budgets<br/>rally-core, rally-ai, rally-tools"]
  end
  subgraph L8["8 · Evaluation and Observability"]
    EV["request telemetry · replay · benchmarks · experiment ledger<br/>rally-core, rally-backend, rally CLI"]
  end

  AO --> RT
  RT --> CX
  RT --> TI
  CX --> TI
  RI --> CX
  PK --> CX
  SL --> CX
  RT -.->|records| EV
  CX -.->|records| EV
  TI -.->|records| EV
  EV -.->|informs| AO
```

Read the stack as: **Orchestration decides how much harness a task gets;
Runtime runs it; Context assembles what the model sees; Tool and Repository
Intelligence supply what goes into that assembly; Knowledge and Skills are the
durable inputs; Evaluation measures all of it and feeds Orchestration back.**

---

## 3. The eight layers

### L1. Agent Runtime

**Owner:** `crates/rally-core` (the runtime). `crates/rally-server` is the
transport around it; `crates/rally-tui` and `crates/rally` are clients.

**Responsible for:** the turn/step loop, session lifecycle, event publication,
retry and failover handoff, team runtime enforcement, and the run's terminal
state. It is the only layer that talks to providers and the only layer that
writes session events.

**Not responsible for:** what goes into the prompt (L2), which tools exist
(L3), or which model and team a task gets (L7). It executes the plan it is
given and records what happened.

**Reused today (facts)**

- One drain is one turn under its own trace root (`crates/rally-core/src/runner.rs:1036-1041`); the router config is re-read every turn (`runner.rs:1053`).
- Before every step the runner re-runs `prepare_context` (`runner.rs:1179`), which is `select` plus `instruction_state::prepare` (`runner.rs:833-837`); `select` redoes discovery and the tool snapshot (`runner.rs:595-647`), and the step then reloads history in `load` (`runner.rs:815`, called at `1196`).
- A step streams the provider response, forks tool executions, and joins them (`crates/rally-core/src/step.rs:170-185`, `322-381`); a user stop is cooperative for up to 5 s (`step.rs:147-168`).
- Retry budgets are 10 general, 3 timeout and an hour of unreachable-host retries (`crates/rally-core/src/retry.rs:13-15`, `41-43`, `76-102`), with at most 64 provider failures per step (`runner.rs:1831-1834`).
- Provider overflow is detected before output and handed to the runner's compaction closure (`step.rs:121-123`, `402-410`).
- Duplicate concurrent runs of one session are prevented by the coordinator (`crates/rally-core/src/coordinator.rs:94-96`, `203-234`) and the inbox promotion lock (`crates/rally-core/src/inbox.rs:198-215`).
- Session creation and prompt admission are idempotent on id (`crates/rally-core/src/session.rs:94-101`, `137-181`).

**Proposed (design hypothesis)**

- `H-RT1` **Per-turn context memo.** Compute discovery, instructions and history once per turn and reuse them across steps, invalidating only on a steer, a compaction or a config change. (Fixes the repeated reload the audit measured; no behaviour change intended.)
- `H-RT2` **Explicit run state.** A small enum of terminal reasons (`submitted`, `limits_exceeded`, `format_error`, `timeout`, `interrupted`, `provider_exhausted`) recorded in the session, so every stop is explainable and replayable instead of an ad-hoc flag. (mini-SWE-agent's exception-as-control-flow is the model.)
- `H-RT3` **Runtime budget ledger.** One object carrying tokens, cost, wall-clock and steps, enforced inside the loop and shared with team generations. Today `step_limit` only counts steps (`runner.rs:1720`) and a team has only message/wake counters (`crates/rally-core/src/team.rs:40-51`).
- `H-RT4` **Writer-claim fencing for transcript appends.** Every append presents the run id it believes is active, and a superseded run cannot commit stale rows. Builds on the existing coordinator and inbox locks rather than replacing them. (OpenClaw's `activeWriterRunId` is the reference.)
- `H-RT5` **A `prepare_turn` seam.** The runtime asks Context Intelligence for a prepared prompt through one interface, instead of calling discovery, lowering and estimation as free functions in order.

**Grow, don't fork:** all of L1 stays in `rally-core`. `rally-server` already
owns transport and `rally-backend` owns read projections; neither becomes a
second runtime. No new crate.

---

### L2. Context Intelligence

**Owner:** `crates/rally-core` context modules: `prompt.rs`, `instructions.rs`,
`instruction_state.rs`, `discovery.rs`, `history.rs`, `lower.rs`,
`compaction.rs`, `warming.rs`, `shared_cache.rs`, `recent_text.rs`.

**Responsible for:** everything that decides what the model sees and how much
of it: instruction discovery and epochs, history load and lowering, prompt
assembly, token estimation, compaction policy (trigger, sizing, delivery,
background summaries), warming and prompt-cache accounting. It owns the
"reload vs re-attach vs summarize vs drop" contract.

**Not responsible for:** tool behaviour (L3), repository indexing (L4),
durable memory (L5), or which model runs (L7). It assembles a request; the
runtime sends it.

**Reused today (facts)**

- Estimation is `(UTF-16 units + 2) / 4` with no tokenizer and no script awareness (`crates/rally-core/src/compaction.rs:250-257`); media is flat 1,500/2,000 tokens (`compaction.rs:263-272`) while `read` can ingest 20 MiB (`crates/rally-tools/src/tools/read.rs:17`).
- The estimate that sizes the output limit omits the model-family prompt, the identity block, the step-limit message and post-hook changes (`compaction.rs:746-752` vs `crates/rally-core/src/prompt.rs:77-81`; `runner.rs:903-917`).
- `estimate_tools` uses default definition context, so it counts `patch` even when the request swaps it for `edit`/`write` (`runner.rs:878-885`; the test at `crates/rally-core/tests/compaction.rs:856-863` asserts the divergence).
- The measured anchor checks provider but not model (`compaction.rs:368-373`), while compaction's own `measured_prompt` checks model/variant/agent (`compaction.rs:990-1007`).
- The flatten-room formula ignores tools while the un-flattened history fit check counts them (`compaction.rs:657-661`, `1138`).
- Up to three full prompt estimates run per step (`runner.rs:916`; `compaction.rs:1350`, `1476`).
- Instruction files are read whole with no size cap (`crates/rally-core/src/discovery.rs:54-67`); the skill listing carries every eligible skill's full description (`crates/rally-core/src/instructions.rs:291-320`); loaded skill bodies have no cap (`crates/rally-tools/src/tools/skill.rs:67-89`).
- History since the newest usable compaction is re-read and re-lowered every step (`crates/rally-core/src/history.rs:92-116`, called from `runner.rs:815`; `crates/rally-core/src/lower.rs:328-403`); a row that fails to decode is dropped with a warning (`history.rs:106-115`).
- Nested AGENTS.md injection dedupes against **all stored messages**, not the current window (`crates/rally-core/src/host.rs:103-125`), so a path can be suppressed forever after a compaction.
- Compaction defaults are `auto: true`, `keep: 15_000`, `background: true` (`compaction.rs:228-244`); the ceiling is the window minus 15 %, with the 16k floor applied only when the window is at least 32k (`compaction.rs:54-59`, `344-357`); shrink steps are 0.85/0.7/0.5/0.35 (`compaction.rs:52-53`); overflow aims at 85 % (`compaction.rs:1364-1366`).
- Background summaries start within 60k tokens of the ceiling, keep one held summary, give up after two failures, and are billed even when never used (`compaction.rs:77-90`, `923-936`, `1424-1567`).
- Prompt-cache keys derive from session/affinity, so a subagent shares its parent's key (`runner.rs:924-949`, `927`, `947-948`); prefix stability is deliberate (`runner.rs:624-634`; `prompt.rs:212-215`; `compaction.rs:3-10`).

**Proposed (design hypothesis)**

- `H-CX1` **A `ContextItem` contract.** Every thing that can enter the prompt declares: whether it is disk-backed or conversation-derived, its budget, its cost function, and its lifecycle (`reload`, `reattach`, `summarize`, `drop`). Compaction's reload table then becomes explicit policy instead of an emergent side effect. (Claude Code's post-compaction reload contract is the reference.)
- `H-CX2` **Provider-anchored estimation as the primary path.** Keep the last measured prompt of the same model/variant and estimate only the delta; keep the character heuristic as a fallback for the first request and for providers that report nothing. This fixes the anchor check and the omitted system parts in one place. (Hermes' usage-anchor design.)
- `H-CX3` **Per-source budgets.** AGENTS.md files, skill descriptions, skill bodies, MCP instructions and the CodeMode catalog each get a budget; exceeding it is a visible warning or a typed error, never silent growth.
- `H-CX4` **Compaction as an event with a shadowed range.** Persist a compaction event (summary, shadowed message ids/seqs, token count, provider/model of the summarizer) plus deterministic tool-result pruning before any LLM summary, with boundaries aligned to tool-call/result pairs. The original rows stay in `rally.db`; only the model-visible view changes. (DeepSeek Harness, OpenHands' Condensation event, Pi's summary entry.)
- `H-CX5` **A reload policy after compaction.** Per item: reload from disk, re-attach with a budget newest-first, or summarize. Mark a checkpoint `degraded` when the summary did not fit its schema or messages were omitted. (OpenClaw's checkpoint schema and degraded flag.)
- `H-CX6` **Cache-aware accounting.** Log estimated vs measured on every request, and treat cache TTL as a scheduling input so warming only runs when it demonstrably pays.
- `H-CX7` **Fix the nested-instruction dedupe** to compare against the current model window, not all stored messages.

**Grow, don't fork:** this is a property of the runtime and stays in
`rally-core`. Grouping the files under a `context/` module tree is a file
move, not a new crate. Extracting a `rally-context` crate is only worth it if
the eval harness later needs the same code outside the runtime; not now.

---

### L3. Tool Intelligence

**Owner:** `crates/rally-tools` (`registry.rs`, `tool.rs`, `tool_output.rs`,
`host.rs`, `file_access.rs`), with `crates/rally-codemode` as the programmatic
execution surface and `crates/rally-mcp` as the MCP client.

**Responsible for:** which tools are visible to the model, how they are
described, how results are bounded and persisted, how MCP and CodeMode tools
are admitted, and how execution policy is applied.

**Not responsible for:** how much total context the prompt may use (L2),
which model or agent runs (L7), or storing results outside rally's own data
directory.

**Reused today (facts)**

- The registry is rebuilt per step (`runner.rs:670-728`); the snapshot filters by permission, splits direct vs CodeMode and sorts (`crates/rally-tools/src/registry.rs:171-203`).
- `codemode` is false by default (`crates/rally-tools/src/tool.rs:18-38`, `490-492`); MCP, machine, Console and MCP-resource tools are the explicit CodeMode ones (`runner.rs:717-726`).
- Input schemas sum to 18,949 bytes; the direct-by-default set is ≈16.4 KB if every one were advertised at once (`crates/rally-tools/schemas/*.json`, audit §C2). Any token figure for these (≈4.7k and ≈4.1k) is DERIVED at 4 chars/token — the same heuristic this document criticises in L2 — so treat it as rough, not measured. Output schemas are never sent (`runner.rs:2620-2625`).
- The CodeMode catalog has a 2,000-token inline budget and a 1,000-token update budget, filled round-robin with pinned tools always listed (`crates/rally-codemode/src/catalog.rs:61-66`, `155-214`).
- `execute` returns compact JSON (`crates/rally-codemode/src/execute_tool.rs:72-79`); nested tool output is bounded only by the outer `execute` result (`runner.rs:2234-2238`).
- `read` pages at 2,000 lines / 50 KiB but its final text exceeds the cap by line prefixes (`read.rs:15-17`, `501`); directory listings have no byte cap (`read.rs:255-271`).
- `shell` returns the tail of the output file with a marker (`crates/rally-tools/src/shell/result.rs:289-361`).
- `grep`/`glob` put `truncated` in metadata and thereby opt out of the generic bound, with no byte cap of their own (`crates/rally-tools/src/tools/grep.rs:176-178`; `glob.rs:122-124`; `crates/rally-tools/src/tool_output.rs:36-38`); a grep result can reach ≈200 KB.
- The generic bound is 2,000 lines / 50 KiB, with overflow written to `<data>/tool-output/tool_<12 hex>` kept 7 days (`tool_output.rs:11-14`, `207-245`).
- Permission and capability checks are spread across tool implementations, `file_access.rs` and the host (`crates/rally-tools/src/file_access.rs:115-139`; `crates/rally-core/src/host.rs:759-769`).

**Proposed (design hypothesis)**

- `H-TI1` **Deferred disclosure for MCP and plugin tools.** A tiered manifest (names + descriptions when the budget allows, names only otherwise) plus `tool_search` / `tool_describe` / `tool_call` bridge tools, with a budget of `min(% of context, max tokens)` and BM25 retrieval over name, server, description and parameter names. The CodeMode catalog's budget/round-robin machinery is the thing to reuse. (Hermes Tool Search; Claude Code's deferred MCP schemas.)
- `H-TI2` **A declared output contract per tool.** Max bytes, max lines, whether the result was truncated, and where the overflow lives. Every tool result is bounded exactly once; no tool opts out implicitly by setting a metadata flag.
- `H-TI3` **Per-tool static cost.** Schema plus description tokens are reported to Context Intelligence, so the tool budget is a line item in the context budget rather than an invisible tax.
- `H-TI4` **One monotonic pre-execute guard.** A single deny-only stage composed from permission rules and the team write fence, so policy is a pipeline step instead of checks inside each tool. (DeepSeek's `ToolGuard`, OpenHands' `Security`, Gemini's policy engine.)
- `H-TI5` **Per-agent tool scoping as a first-class input.** The snapshot already takes a context; make the agent's scope, not just the session's, the unit that is filtered and recorded.

**Grow, don't fork:** all of L3 lands in `rally-tools`, with
`rally-codemode` staying the programmatic surface and `rally-mcp` staying the
server client. A separate "tool search" crate would split a registry from its
own index for no dependency benefit; don't create one.

---

### L4. Repository Intelligence

**Owner:** `crates/rally-git` (repository state, snapshots, worktrees, diffs),
`crates/rally-tools` (file and search tools), `crates/rally-core`
(`discovery.rs`, step git snapshots), and one new crate, `rally-repomap`, for
symbol extraction and ranking.

**Responsible for:** what the harness knows about the repository it is working
in: file tree, symbols, git state and diffs, worktrees, and which instruction
file applies to which path.

**Not responsible for:** prompt assembly (L2), cross-session memory (L5), or
performing git mutations beyond the worktree flows the runtime already
authorises.

**Reused today (facts)**

- Git snapshots are captured at step start (overlapped with the request) and step end, with changed files computed when both exist (`crates/rally-core/src/step.rs:188-204`, `494-524`); `crates/rally-git/src/` already holds `repository.rs`, `snapshot.rs`, `worktree.rs`, `patch.rs` and `vcs.rs`.
- Task worktrees are created per task and per branch, keyed in rally's kv, and `.rally/team.md` is excluded through the worktree's own `.git/info/exclude` (never the repository `.gitignore`) (`crates/rally-tools/src/tools/subagent.rs:155-454`; `context.md:221-236`).
- Reading a path injects nested AGENTS.md for that location (`read.rs:798-824`, `922-927`) as a synthetic message (`crates/rally-core/src/host.rs:101-145`); discovery walks from the session directory up to `$HOME` or the project root (`crates/rally-core/src/discovery.rs:73-123`).
- `grep`/`glob` default to a limit of 100 results and a 30 s timeout (`crates/rally-tools/src/tools/grep.rs:16-17`; `glob.rs:10` imports both), and match lines are capped at 2,000 UTF-16 units (`crates/rally-tools/src/ripgrep.rs:182`).
- No repository map or symbol index exists in the workspace (checked: no `repomap`/`symbol_index` code and no tree-sitter or `syn` dependency), so the model's view of the repo is file reads plus grep/glob.

**Proposed (design hypothesis)**

- `H-RI1` **A repository map.** Extract definitions and signatures (`syn` for Rust, tree-sitter grammars for other languages), rank by the reference graph, cut to a token budget, and expose it both as an optional `ContextItem` and as a "request file" affordance the model can follow up on. (Aider's repo map.)
  - **Why a new crate:** this is the one place where the dependency argument is real. Parser grammars and `syn` must not enter `rally-core` or `rally-git`, which every other crate links against; the map is a pure function of a checkout, independently testable, and reusable by the eval harness. `crates/rally-repomap/` is justified; nothing else in this document is.
- `H-RI2` **A path-scoped instruction index.** Map path patterns to instruction sources, re-attach on match, and dedupe against the current window (fixes the fact in L2). Grows `rally-core/src/discovery.rs`.
- `H-RI3` **A cheap repo-state item.** Branch, dirty files and diffstat since the last turn, taken from the snapshot the runtime already captures. Grows `rally-git`'s snapshot API and is consumed by L2.
- `H-RI4` **Worktree-aware context.** The runtime already knows the task worktree; instructions, the map and searches should resolve against it by default, not against the Lead's checkout.

**Grow, don't fork:** `rally-git` grows the git-state item; `rally-core`
grows the path index; `rally-tools` keeps the file/search primitives. Only
`rally-repomap` is new.

---

### L5. Persistent Knowledge

**Owner:** `crates/rally-storage` (the database, kv, and any memory tables) and
`crates/rally-core` (recall and consolidation). External notes are reached
only through explicitly invoked skills.

**Responsible for:** durable knowledge across sessions: a small
always-in-context memory, searchable history, and project facts. It is
explicitly **not** the source of truth for live state and **not** the user's
notes vault.

**Not responsible for:** live sessions, teams or runtime state (that is
`rally.db`), procedural knowledge (L6), or the user's external vaults (only an
explicitly invoked skill reaches those).

**Reused today (facts)**

- `rally.db` in `~/.local/share/rally/` is the single SQLite database (`context.md:258-261`); the kv store is a table in `crates/rally-storage/src/kv.rs`, used for team/task/claim/session bindings (`crates/rally-core/src/team.rs`; `crates/rally-tools/src/tools/subagent.rs`; `crates/rally-core/src/models.rs:997-1031`).
- The Factory Board is a read-only projection over rally's own kv prefixes `subagent-task:`, `subagent-claim:` and `team:`, with bounded pages and a field allowlist (`crates/rally-backend/src/rally_factory.rs:22-31`, `67`). That is the right shape for every knowledge view: a projection, never a second store.
- Sessions move as JSON via `rally session export` / `import` (`context.md:259`); `crates/rally-storage/src/projector.rs` folds events into readable rows.
- No memory table exists in the storage schema (checked: `memory` in `crates/rally-storage` matches only SQLite `:memory:` handles), so nothing persists learned facts across sessions except the session history itself.
- The user's Obsidian vaults live outside rally's data directories and are reached through skills that the user invokes; rally has no vault concept in its config or code.

**Proposed (design hypothesis)**

- `H-PK1` **A memory store in rally's data dir.** Files plus a SQLite index, **off by default**, scoped per user and per project, with hard size caps that return an error instead of silently evicting, secret redaction on write, and injection-pattern scanning before acceptance. (Hermes' `MEMORY.md`/`USER.md`; Codex memories; Letta MemFS.)
- `H-PK2` **Two cost tiers, never one blob.** A bounded always-in-context block for facts (small, frozen per session to protect the cache) and on-demand searchable history (FTS over `rally.db`) for everything else. Procedural knowledge is skills (L6), not memory.
- `H-PK3` **Consolidation as a budgeted subagent.** Background review of recent sessions that writes only into rally's own directories, with per-chat read/contribute switches and an opt-out for tool-assisted sessions. (Letta's "dreaming"; Codex's per-chat controls.)
- `H-PK4` **An external-notes connector contract.** Explicit invocation only, a path the user names, read-only by default, and any index copied into rally's own store as an opt-in import. Obsidian is never auto-discovered, and never holds team state.
- `H-PK5` **Derived and rebuildable.** Every knowledge artifact can be regenerated from `rally.db` plus explicit imports; deleting the memory store must lose no live session, team or task.
- `H-PK6` **A Work-vault knowledge schema that adds, never replaces.** The existing vault structure (AGENTS.md, REPOS.md, project indexes, docs/wiki, decisions, work logs, templates, validation scripts) stays the source; rally defines structured note properties, a validation script and templates on top of it. Notes carry provenance (source path, hash, imported/observed at) and a freshness field, and consolidation is a reviewed pass, not an automatic rewrite. Dashboards are read-only projections over the index in rally's own store. The schema is documentation plus a validator; rally never reorganises the vault unasked.
- `H-PK7` **A read-only retrieval bridge with progressive disclosure and an explicit budget.** Project-scoped, opt-in, path-jailed retrieval (configured subdirectory, no auto-discovery, no personal/creative vaults) exposes a cheap index first and loads note bodies only on demand, under a token budget. It runs headless: no Obsidian GUI is required for indexing, retrieval or memory work, and the GUI can never block it. Authorized agents in one project share the same scoped index; the scope, not the UI, decides who sees what.
- `H-PK8` **The Obsidian interface is a client, not a runtime.** A rally-powered Obsidian view (if authorized) talks to rally's HTTP API and SSE event stream and reuses rally's sessions, storage, permissions and team state. It never implements its own agent loop, session database or orchestration. UI visibility is not authorization: every action is checked server-side, and the client holds no policy.

**Grow, don't fork:** `rally-storage` grows the schema (memory, FTS,
imports) and `rally-core` grows the recall/consolidation logic. A separate
memory crate would duplicate the storage layer it depends on; don't create one.
The Obsidian client (`H-PK8`) consumes `rally-server`'s HTTP API, so it adds no
owner to this table and no second runtime.

---

### L6. Skill Learning

**Owner:** `crates/rally-config` (discovery and trust), `crates/rally-tools`
(`tools/skill.rs`: loading and authoring), `crates/rally-storage` (proposals
and effectiveness rows).

**Responsible for:** the lifecycle of procedural knowledge: discovery,
loading and budgeting, authoring with approval, and measuring whether a skill
actually helped.

**Not responsible for:** rules that must always apply (AGENTS.md), fact
memory (L5), or whether the model chooses to invoke a skill (that is the
model's decision, shaped by the description).

**Reused today (facts)**

- Skills are discovered from `<dir>/skill`, `<dir>/skills`, configured items and compatibility roots (`crates/rally-config/src/sources.rs:422-458`).
- The prompt listing includes every eligible skill's id, name and full description (`crates/rally-core/src/instructions.rs:291-320`; filtering at `runner.rs:738-745`).
- Loading a skill returns its full `SKILL.md` plus up to 10 file names, with no size cap (`crates/rally-tools/src/tools/skill.rs:67-89`); the content becomes a user message and stays until compaction (`crates/rally-core/src/lower.rs:345-361`).
- MCP skills are approved per version (`skill.rs:114-123`).
- There is no authoring flow, no effectiveness tracking and no budget in the current skill path (checked: `skill.rs` only loads and lists; the only approval is MCP per-version); the built-in team skill exists only on the unmerged `feat/team-skill` branch (audit-orchestration §5.1).

**Proposed (design hypothesis)**

- `H-SL1` **A description budget plus invocation control.** Keep the always-on listing small and allow frontmatter to suppress a skill's description entirely. (Claude Code's `disable-model-invocation`.)
- `H-SL2` **Body budgets and post-compaction re-attach.** Per-skill and total caps; after compaction, re-attach the most recent invocation of each skill newest-first under the total budget. (Claude Code's 5k/25k policy.)
- `H-SL3` **Agent-authored skills behind a gate.** Writes go to a pending directory and require human approve/reject; project-local skills are trust-scanned and quarantined on a dangerous verdict. (Hermes' `skill_manage`; Letta's agent-scoped skills.)
- `H-SL4` **Effectiveness tracking.** Record which skills were loaded for which task profile and whether the task succeeded (from L8), so a skill can be proposed for revision or retirement. Never auto-delete without review.
- `H-SL5` **Three kinds of durable knowledge, three homes.** Rules that must always apply → AGENTS.md; facts → memory (L5); procedures → skills. Each has its own budget and write gate. (Research A, cross-cutting pattern 6.)

**Grow, don't fork:** `rally-config` handles discovery and trust,
`rally-tools/src/tools/skill.rs` handles loading and authoring, and
`rally-storage` holds proposals and effectiveness. No new crate.

---

### L7. Adaptive Orchestration

**Owner:** `crates/rally-core` (`triage.rs`, `ladder.rs`, `router.rs`,
`scheduler.rs`, `team.rs`, `host.rs`), `crates/rally-ai` (the catalog),
`crates/rally-tools` (`subagent.rs`, `subagent_control.rs`, `team.rs`).

**Responsible for:** how much machinery a task gets: solo vs team, which model
for which role, which provider/account, the budget, and the lifecycle of a
team generation.

**Not responsible for:** the mechanics of a turn (L1), the contents of a
request (L2), or durable team state (that stays in rally's DB). It chooses and
budgets; the runtime executes and persists.

**Reused today (facts)**

- Triage is a pure keyword heuristic over the task text (`crates/rally-core/src/triage.rs:122-228`), enforced only for the second-or-later child, on by default, bypassable with `forceTeam` (`crates/rally-tools/src/tools/subagent.rs:808-814`; `crates/rally-core/src/host.rs:1802-1813`; `crates/rally-config/src/fold.rs:128-131`).
- The staffing ladder picks at most four cheapest-first rungs and is advisory (`crates/rally-core/src/ladder.rs:70-115`; `assets/prompt/subagent/staffing.txt`).
- Subagent model resolution is explicit model → agent model → parent model (`subagent.rs:854-857`), with `experimental.subagent_models` as a hard bound (`subagent.rs:650-660`).
- The reactive router is on by default and only acts after a failure or a health preflight (`crates/rally-core/src/router.rs:312`, `551-593`); the per-credential scheduler is off by default, with 5 slots and quota only for providers that send `x-quota-*` (`crates/rally-core/src/scheduler.rs:36-38`, `341-390`).
- Team caps are 8 workers + Lead + at most 1 reviewer, 64 messages, 16 wakeups, 4,000-char messages, 256 live tasks and 3 review rounds (`crates/rally-core/src/team.rs:12-21`; `crates/rally-tools/src/host.rs:16-17`, `385-390`).
- `writeScopes` are enforced for direct file tools during an active generation when the path falls under a claimed task's live claim (`crates/rally-core/src/host.rs:2045-2068`, `709-737`); `context.md:246` still says they are stored but not enforced and is stale.
- A reviewer running on a different provider/model than the author is only advisory; no runtime check exists. A team's total effort/cost is not bounded (roadmap gap). `subagent_max_active` counts every non-archived descendant (`subagent.rs:542-568`).

**Proposed (design hypothesis)**

- `H-AO1` **A task profile.** A small, explainable feature vector (files touched, ambiguity, parallelism, risk, expected length) that outputs a staffing plan and a budget. Triage stays as one input, not the whole policy. The profile is logged with the turn so the decision can be reviewed.
- `H-AO2` **Model roles with explicit precedence.** Pin → complexity tier → inherit → fallback (Factory's order), plus a hard rule that a reviewer never runs on the same provider/model as the author. This closes an advisory-only guarantee.
- `H-AO3` **A team budget ledger.** Tokens, cost and wall-clock per generation, enforced by the runtime (L1) and shown read-only on the Factory Board. This closes the roadmap gap without inventing a new store.
- `H-AO4` **Evidence-based routing.** Record outcomes per (task profile, model, harness settings) and let `free_first`/`cheapest` be replaced by a measured policy later. Phase one is logging only; no learning without data.
- `H-AO5` **Escalate on expected benefit, not on vibes.** Start solo; form a team only when the profile's expected benefit exceeds the measured multiplier. HarnessTax measured 3.0× cost for Codex subagents with no success gain, and Anthropic reports ≈15× chat tokens for multi-agent systems.
- `H-AO6` **Keep account selection separate.** The scheduler changes credential labels, not models, which preserves the prompt cache; do not merge it with model choice.

**Grow, don't fork:** all of L7 stays in `rally-core` and `rally-tools`;
`rally-ai` remains the model catalog. No new crate.

---

### L8. Evaluation and Observability

**Owner:** `crates/rally-core` (`usage.rs`, `provider_usage.rs`,
`publisher.rs`, trace spans), `crates/rally-backend` (projections),
`crates/rally` (CLI and eval commands), with benchmark adapters under
`crates/rally/tests/`.

**Responsible for:** making the harness measurable: per-request telemetry,
replay, benchmark adapters, regression gates, and an experiment ledger.

**Not responsible for:** changing behaviour. It records, reconstructs and
reports; every optimisation it measures is a separate hypothesis in another
layer.

**Reused today (facts)**

- Step usage rides on `StepEnded`/`StepFailed`; title, generate and compaction emit `UsageRecorded` (`crates/rally-core/src/step.rs:494-523`; `crates/rally-core/src/publisher.rs:210-222`; `crates/rally-core/src/usage.rs:55-77`).
- `provider_usage::query_records` reads only assistant `session_message` rows (`crates/rally-core/src/provider_usage.rs:611-649`), so auxiliary spend (compaction, warming, titles) is in session totals but has no provider/model row: the two accounting surfaces can disagree by exactly that amount.
- There is one trace root per drain and one span per compaction (`runner.rs:1036-1041`; `compaction.rs:1334-1338`; tests in `crates/rally-core/tests/trace_roots.rs`).
- The estimated/measured prompt, the output limit, the ceiling and the precompute trigger are local variables and are never recorded (`runner.rs:916-918`; `compaction.rs:1350`, `1476`).
- Cache read/write tokens are recorded, but there is no cache-hit-rate metric (`publisher.rs:210-222`).
- There is no benchmark harness in the workspace (checked: no `benches/` directory and no `criterion` dependency); team tests use a scripted provider, and no live-provider team test exists (audit-orchestration §2.4). The full workspace suite was not run by the audits (`UNKNOWN`).

**Proposed (design hypothesis)**

- `H-EV1` **One persisted request record.** For every provider request: model, agent, task profile, estimated and measured prompt, output limit, ceiling, precompute trigger, cache tokens, cost, latency and tool-definition tokens. Written by the runtime, read by the TUI and the CLI. This fixes the two-surface divergence and makes the estimate auditable.
- `H-EV2` **Replay from the event log.** Rebuild a request offline from persisted events to diff harness variants. ("Model-visible means logged", DeepSeek; OpenHands' view-from-events; Pi's session tree.)
- `H-EV3` **Benchmark adapters that drive the real binary.** Report a number only as a model + rally commit + dataset version + adapter tuple, with cost split into prefix vs accumulated context. (HarnessTax; research B, Part 3.7.)
- `H-EV4` **An experiment ledger.** One row per run (config hash, commit, metrics) in rally's own data dir, so every "this is faster/cheaper now" claim has a before and after.
- `H-EV5` **A minimal control configuration.** A Pi-like four-tool setup kept runnable in eval, so any added machinery must show a gain over it.
- `H-EV6` **A gate on the plan itself.** Every optimization in [optimization-workstreams.md](optimization-workstreams.md) names the metric it moves and how it will be measured.

**Grow, don't fork:** telemetry in `rally-core`, projections in
`rally-backend`, commands and adapters in `rally` and its tests. The eval
harness drives the shipped binary, so it does not need its own crate. See
[benchmark-and-evaluation.md](benchmark-and-evaluation.md).

---

## 4. One request, end to end

Where each decision happens during a single user turn. The runtime is the only
participant that talks to the provider; the others are consulted.

```mermaid
sequenceDiagram
  autonumber
  actor U as User
  participant RT as Agent Runtime
  participant AO as Adaptive Orchestration
  participant CX as Context Intelligence
  participant RI as Repository Intelligence
  participant PK as Persistent Knowledge
  participant TI as Tool Intelligence
  participant P as Provider
  participant EV as Evaluation

  U->>RT: prompt
  RT->>AO: profile the task
  AO-->>RT: model, staffing, budget

  loop each step of the turn
    RT->>CX: prepare context
    CX->>RI: repo state, path matches, map slice
    RI-->>CX: diff, instructions, ranked symbols
    CX->>PK: recall (bounded, opt-in)
    PK-->>CX: memory block or none
    CX->>TI: tool snapshot
    TI-->>CX: visible tools, catalog budget
    CX->>CX: assemble prompt, lower history, estimate
    CX-->>RT: prompt, tools, estimate

    RT->>P: request (stream)
    P-->>RT: text and tool calls
    RT->>TI: execute tool calls
    TI-->>RT: bounded results, overflow files
    RT->>EV: step usage, estimate vs measured, trace
  end

  RT->>CX: compaction check
  CX-->>RT: summarize, prune, or continue
  RT->>EV: turn summary
  RT-->>U: reply
```

| Moment | Layer | Decision it owns |
|---|---|---|
| prompt received | Adaptive Orchestration | task profile, model, staffing, budget |
| before each step | Context Intelligence | what to include, reload, re-attach or summarize |
| before each step | Tool Intelligence | which tools are visible and how big the catalog may be |
| during context prep | Persistent Knowledge | whether to recall, and how much |
| during context prep | Repository Intelligence | repo state, path-scoped instructions, map slice |
| request | Agent Runtime | provider, retries, router/scheduler handoff |
| after the stream | Tool Intelligence | execute and bound results |
| after each step | Evaluation | record usage, estimate vs measured, trace |
| near the ceiling | Context Intelligence | compact now, precompute, or continue |

---

## 5. Ownership summary

One row per layer. "New crate?" is the deliberate answer to the
do-not-force-everything-into-a-crate rule.

| Layer | Owner | Key files | New work lands in | New crate? |
|---|---|---|---|---|
| 1 Agent Runtime | `rally-core` | `runner.rs`, `step.rs`, `session.rs`, `host.rs`, `coordinator.rs`, `inbox.rs`, `retry.rs` | `rally-core` | no |
| 2 Context Intelligence | `rally-core` | `prompt.rs`, `instructions.rs`, `instruction_state.rs`, `discovery.rs`, `history.rs`, `lower.rs`, `compaction.rs`, `warming.rs`, `shared_cache.rs` | `rally-core` (`context/` module group) | no |
| 3 Tool Intelligence | `rally-tools` | `registry.rs`, `tool.rs`, `tool_output.rs`, `host.rs`, `file_access.rs`; `rally-codemode/src/{catalog,execute_tool}.rs`; `rally-mcp` | `rally-tools` | no |
| 4 Repository Intelligence | `rally-git` | `repository.rs`, `snapshot.rs`, `worktree.rs`, `patch.rs`; `rally-tools/src/ripgrep.rs`; `rally-core/src/discovery.rs` | `rally-git` + `rally-core` + **`rally-repomap`** | **yes (one)** |
| 5 Persistent Knowledge | `rally-storage` | `db.rs`, `kv.rs`, `session.rs`, `projector.rs`; `rally-core` recall | `rally-storage` + `rally-core` | no |
| 6 Skill Learning | `rally-config` | `sources.rs`; `rally-tools/src/tools/skill.rs`; `rally-core/src/instructions.rs` | `rally-config` + `rally-tools` + `rally-storage` | no |
| 7 Adaptive Orchestration | `rally-core` | `triage.rs`, `ladder.rs`, `router.rs`, `scheduler.rs`, `team.rs`, `host.rs`; `rally-tools/src/tools/{subagent,subagent_control,team}.rs` | `rally-core` + `rally-tools` | no |
| 8 Evaluation and Observability | `rally-core` | `usage.rs`, `provider_usage.rs`, `publisher.rs`; `rally-backend`; `rally/src/commands/` | `rally-core` + `rally-backend` + `rally` | no |

**Dependency direction** (a design hypothesis, consistent with the current
workspace): `rally` → `rally-tui`/`rally-server`/`rally-backend` →
`rally-core` → {`rally-ai`, `rally-tools`, `rally-storage`, `rally-config`,
`rally-git`, `rally-repomap`, `rally-mcp`, `rally-codemode`} →
`rally-util`/`rally-schema`. `rally-repomap` sits beside `rally-git`: it
depends on neither `rally-core` nor `rally-ai`, so both the runtime and the eval
harness can use it.

---

## 6. Facts → hypotheses ledger

Each hypothesis, the fact that motivates it, and the external evidence it
borrows from. A hypothesis with no fact behind it should be deleted, not
implemented.

| Hypothesis | Motivating fact (audit) | External evidence (research) |
|---|---|---|
| H-RT1 per-turn memo | discovery, snapshot and history re-run every step (`runner.rs:595-647`, `1179`) | HarnessTax: cost, not success, is what harnesses move |
| H-RT2 explicit run state | stop/limit/overflow are handled in several ad-hoc places (`step.rs`, `runner.rs:1720`) | mini-SWE-agent control flow |
| H-RT3 budget ledger | only step count is bounded; teams have message/wake counters (`team.rs:40-51`) | mini-SWE-agent limits; team roadmap gap |
| H-RT4 writer fencing | coordinator and inbox locks exist (`coordinator.rs:94-96`, `inbox.rs:198-215`); an append-level owner check is the gap this hypothesis investigates | OpenClaw `activeWriterRunId` |
| H-CX1 ContextItem contract | compaction reload behaviour is emergent (`compaction.rs`, `history.rs`) | Claude Code reload table; DeepSeek log-derived view |
| H-CX2 anchored estimate | char heuristic, anchor checks provider only, system parts omitted (`compaction.rs:250-257`, `368-373`, `746-752`) | Hermes usage anchor |
| H-CX3 per-source budgets | no cap on AGENTS.md, skill listing or skill body (`discovery.rs:54-67`, `instructions.rs:291-320`, `skill.rs:67-89`) | Claude Code skill budgets |
| H-CX4 compaction events | compaction reaches the model as a checkpoint summary (`lower.rs:377-396`; `history.rs:119-151`); no deterministic pruning step runs before the summary (`compaction.rs` has none; `docs/spec/03-session-agent-loop.md:1384` says nothing is deleted) | DeepSeek, OpenHands, Pi, Hermes, OpenClaw |
| H-CX5 reload policy | nested-instruction dedupe survives compaction (`host.rs:103-125`) | Claude Code reload contract; OpenClaw degraded flag |
| H-CX6 cache accounting | estimate/limit never recorded; no hit-rate metric (`runner.rs:916-918`) | HarnessTax prefix-vs-accumulated cost split |
| H-TI1 deferred tools | MCP schemas sit in every request; CodeMode catalog already budgeted (`runner.rs:717-726`, `catalog.rs:61-66`) | Hermes Tool Search; Claude Code deferred MCP |
| H-TI2 output contract | `truncated` metadata opts tools out; grep ≈200 KB; nested output unbounded (`tool_output.rs:36-38`) | HarnessTax: capping tool output lowers cost |
| H-TI3 per-tool cost | schemas ≈4.7k tokens total (`schemas/*.json`) | HarnessTax: smaller tool sets cost less |
| H-TI4 pre-execute guard | permission checks spread across tools and host (`file_access.rs`, `host.rs:759-769`) | DeepSeek ToolGuard; OpenHands Security; Gemini policy |
| H-RI1 repo map | no symbol index or repo map exists | Aider repo map |
| H-RI2 path-scoped index | nested AGENTS.md only on read, deduped against all messages (`host.rs:103-125`) | OpenAI docs-as-map |
| H-PK1 memory store | no memory table in the storage schema (only SQLite `:memory:` handles) | Hermes, Codex, Letta |
| H-PK2 two cost tiers | history is a single per-session window (`history.rs:119-151`); no separate durable-facts store | Research A pattern 6 |
| H-PK4 notes connector | Obsidian is external to rally's data dirs | data-ownership constraint |
| H-SL1–4 skill lifecycle | no budgets, authoring or effectiveness tracking (`skill.rs:67-89`) | Claude Code, Hermes, Letta |
| H-AO1 task profile | triage is keyword-only; ladder advisory (`triage.rs:122-228`, `ladder.rs:70-115`) | HarnessTax; Anthropic multi-agent |
| H-AO2 model-role precedence | reviewer-different-model is advisory | Factory model precedence |
| H-AO3 team budget | no total effort bound (`team.rs:40-51`) | Anthropic ≈15× tokens |
| H-AO4 evidence-based routing | policy is a static enum (`router.rs:166-187`); switching only happens on failure or preflight (`router.rs:551-593`) | HarnessTax harness variance |
| H-EV1 request record | auxiliary usage unattributable; estimate local (`provider_usage.rs:611-649`) | HarnessTax accounting |
| H-EV2 replay | events exist but no replay path | DeepSeek; OpenHands; Pi |
| H-EV3 benchmark adapters | no benchmark harness in the repo | SWE-bench, Terminal-Bench, HarnessTax |

---

## 7. What this architecture deliberately does not do

- **No vector database.** The research found none in the serious harnesses; memory is bounded files plus keyword/FTS search, and semantic search is an optional add-on, not a foundation.
- **No second source of truth.** Team state, tasks and claims stay in rally's kv/DB; external notes are never a task board; every dashboard is a read-only projection.
- **No automatic vault access.** Personal and creative vaults are invisible to rally unless the user names one in an explicit skill invocation.
- **No subagents by default.** Delegation is a budget decision with a measured cost, not a default capability.
- **No crate per layer.** Seven layers grow in existing crates; only `rally-repomap` is new, because of its parser dependency surface.
- **No replacement of SQLite with JSONL.** rally's event-sourced store stays; replay and compaction events are expressed as rows, not a new storage model.
- **No provider-specific intelligence.** Every layer produces a normal provider request.

---

## 8. Open questions

Tracked in full in [open-decisions.md](open-decisions.md); the ones this document raises:

1. Does `H-CX2` (anchored estimation) replace the character heuristic, or only supplement it? What is the fallback on the first request?
2. Should compaction events live in the existing message table or a new table? What is the migration cost?
3. Is `rally-repomap` worth a workspace member, or should the map start as a module in `rally-git` until a second consumer exists?
4. Which memory scopes ship first: user, project, or both? What is the default size cap?
5. Does the deferred-tool bridge belong to `rally-tools` or to `rally-mcp` when the tools are MCP tools?
6. What is the team budget's default, and who may raise it?
7. Which benchmark runs first: SWE-bench Lite or Terminal-Bench, and on which model pair?
8. Does the task profile start as a heuristic (logged, not enforced) or as a small model call?

---

## 9. Related documents

All relative to this file, in `plan/harness-optimization/`:

- [README.md](README.md) — what this plan is and how its parts fit.
- [current-state-audit.md](current-state-audit.md) — the consolidated audit of what rally does today.
- [competitor-research.md](competitor-research.md) — what other harnesses do, distilled from the research notes.
- [optimization-workstreams.md](optimization-workstreams.md) — the concrete work items this architecture implies.
- [benchmark-and-evaluation.md](benchmark-and-evaluation.md) — how each claim will be measured.
- [roadmap.md](roadmap.md) — sequencing and phases.
- [risk-register.md](risk-register.md) — what can go wrong and how it is mitigated.
- [open-decisions.md](open-decisions.md) — the decisions still to be made.

Source material: [`notes/audit-core.md`](notes/audit-core.md),
[`notes/audit-orchestration.md`](notes/audit-orchestration.md),
[`notes/research-a.md`](notes/research-a.md),
[`notes/research-b.md`](notes/research-b.md).
