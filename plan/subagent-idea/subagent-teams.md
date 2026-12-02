# Plan — Subagent Teams: a Lead chat that builds a workspace of subagents

**Status:** **implemented** — every phase landed (D0, A, B, C, D, E, A′, F1, F2, F3). The status
table in `README.md` names the phase record for each, and the phase text below is the original
design, not a description of current behaviour. For what ships, read `context.md` and the
`docs/phases/` entries.
**Owner:** main session (orchestrator) + one subagent per phase.
**Rule reminder:** each phase lands in its own worktree `wt/<feature>` and its own PR
(see `AGENTS.md`). This file is the brief; it is not an implementation.

---

## 1. The idea

One rally conversation is the **Lead**. The human gives it a task. The Lead decomposes the
task and spawns named subagents into **one workspace per task** (a git worktree + branch, shared
by every agent working that task), then collects their diffs and decides what to merge.

In one sentence: a board dsh has and rally does not, over isolated workspaces dsh cannot build.

**First the Lead decides whether it needs a team at all.** Phases A–E make a team *possible*;
Phase F makes it *earned*. A pure, model-free triage reads the task and answers `Solo` or `Team`
before anything is spawned: a typo, a lookup, a question or a review stays with one agent; a
feature, a refactor or a design spanning files gets helpers. When the task is unclear the answer is
`Solo` — the expensive path is never the default. An enforcement guard refuses a second child of
a `Solo` task, so the rule is not advice the model can ignore. See §5, Phase F.

**The Lead runs a loop, and the loop is the point.** It does not hand out work once and stop. It
keeps going until a **machine-checkable** stop condition holds — a test command that exits 0, not
a model's opinion that the work looks finished. rally already ships that engine (`/goal`); this
plan is what lets it run a *team* instead of a single session. See "The Lead's loop" below.

### The Lead's loop

Loop engineering is the practice of designing the system that prompts the agent, instead of
prompting it yourself: an **outer** loop that triggers a run, reads what came back, checks it
against a stop condition, and decides whether to go again or stop. The inner loop (model calls a
tool, sees the result, calls another) already ships in every harness; the outer loop is the part
you design.

Four sources, one definition:

- Anthropic's Claude Code team: a loop is *"agents repeating cycles of work until a stop
  condition is met"*.
- IBM: each iteration is goal → action → observation → adjustment, and the goal is *"evaluated at
  every iteration"* so the loop stays on task **and** terminates.
- The arXiv survey's working definition (`2608.21884`): *"triggered agent runs bounded by
  machine-checkable stop conditions"*, plus *"persistent state files, verifier sub-agents, token
  budgets, and defined points of escalation to humans."*
- a16z, on why the stop condition cannot be the worker's own opinion: *"'Done' is rarely a
  property of the work itself. It is a judgment produced by the system around the work."*

**rally already has this engine, and it is not a toy.** `/goal` (`crates/rally-core/src/goal.rs`)
is the outer loop, written natively:

| loop-engineering piece | rally's implementation |
|---|---|
| objective + stop condition | `/goal <objective>`, per session, `MAX_OBJECTIVE = 4_000` |
| verifier separate from the worker | a judge pass with its own prompt (`assets/prompt/goal/judge.txt`) — *"The assistant claiming the goal is met is not evidence."* |
| continue vs settle | `{"verdict":"done"\|"continue"\|"blocked"\|"paused"}`, `goal.rs:420` |
| iteration cap | `MAX_ROUNDS = 50` |
| stop when nothing is progressing | `MAX_STALLS = 3` |
| watchdog for silent work | `WAIT_LIMIT = 30 min` |
| survives compaction | the `REMINDER` prompt reinjects the objective |
| **does not judge while its own children work** | `goal.rs:650` returns early while the session has a running `subagent` job |
| **a working grandchild keeps the goal alive** | `goal_touch` (`goal.rs:858`) walks the ancestor chain |

So this plan does **not** build a loop. It makes the loop able to run a team.

Once the phases land, the Lead's loop looks like this:

```
/goal "rate limiting on /api/quote: cargo test -p quoting passes and reviewer approves"
  |
  +- Lead decomposes, spawns into one task worktree            (B names, D workspace)
  |    ratelimit, wire, verify
  +- children settle -> completion notices arrive back          (exists, job.rs:794)
  +- Lead spawns `reviewer` on a DIFFERENT model, briefs it
  |    with the diff                                           (C + the `model` field)
  +- the goal judge reads the transcript:
       tests green + reviewer's verdict -> done
       otherwise -> "continue" with the next step, loop again
```

Three rules make it converge. None of them is new code — each is a decision already made
elsewhere in this plan, or a constraint the shipped engine already enforces:

1. **The stop condition is a command, not a feeling.** `cargo test -p <crate>` exiting 0 is what
   `AGENTS.md` already demands of every phase ("the command that proves it works"). The Lead's
   objective must be phrased so the judge can check it against tool output it can actually see.
2. **The verifier is a different agent, ideally on a different model.** `/goal`'s judge today is
   the Lead's own model reading the Lead's own transcript — the weakest possible reviewer. A
   `reviewer` child spawned with `model: "<otherProvider>/<model>"` is an **independent**
   transcript with the opposite incentive over the same files. This is the one place the
   provider question actually pays off, and it needs no new code: `subagent` already accepts any
   provider's model (`subagent.rs:203`).

   **One collision to resolve first.** `subagent`'s schema description currently reads *"NEVER
   set this unless the user explicitly asks for a particular model or variant"* — correct for a
   single occasional child, actively wrong for a Lead that has to staff a team. See open
   question 9.
3. **State lives on disk, not in a context window.** Osmani's line is the whole reason: *"The
   agent forgets, the repo doesn't."* The team's plan is a file inside the task worktree
   (§Phase D step 9), not a `todowrite` the next agent never sees.

**Not in the loop, deliberately:** the children chatting with each other. See below.

### Why the agents do not chat with each other

This is the one place every source agrees, including the ones selling autonomy:

> *"Results cross the boundary; context does not."* — *Loop Engineering: Designing Agents That Run Themselves*

> *"The parent reads child results; children do not write to the parent's memory."* — `harness-engineering-guide`, multi-agent orchestration

> *"No component plans, assigns, or aggregates for the rest... agents never connect to each
> other."* and *"Isolate write authority... You do not want six parallel children all deciding to
> restart the same service."* — AWS, self-organizing agent clusters

Three mechanical reasons, not stylistic ones:

- **Context multiplies.** Six peers messaging is six transcripts crossing into each other. The
  reason to delegate disappears the moment a child's log lands in a peer's window.
- **They loop.** Two agents that can talk will find a way to keep talking, which is why every
  framework carries an iteration cap — Google ADK's `LoopAgent` documents exactly this failure
  mode, and the arXiv survey puts *"token budgets"* in its definition for the same reason.
- **Authority leaks.** Sibling-to-sibling messaging is the privilege-escalation surface: a child
  that can address a peer can be talked into anything that peer is allowed to do.

rally's substitutes for peer chat are already in this plan: results return as completion notices
(`job.rs:794`, exists), coordination happens through **claims** (§Phase D step 5), and the shared
picture is a **file** (§Phase D step 9). Decision 3 keeps it that way.

### What dsh is, and what it is not a model for

dsh is an **all-plugin** harness on Cordis: 397 package directories, 225 distinct plugins
referenced across its bundle patches, 101 rows in `dsh-base` alone, and a claim that is literal
(`docs/architecture.md:7`) — *"Every part of the product is a plugin, including the model
adapter, the tool registry, the session log, and the agent loop itself."* The model can even
install plugins at runtime through a `plugin_manager` tool, with the honest caveat that
*"installed Host code executes in-process outside the workspace sandbox."*

Take the composition model, not the plugin count. Their own repo carries the costs: a
`verify-application-entrypoints` script that exists to reject packages bypassing their launcher,
a deliberate escape hatch (`sdk-minimal` *"owns its complete explicit SDK tree and does not apply
`dsh-base`"*), and a README that warns **"THERE WILL BE COMPATIBILITY-BREAKING CHANGES."**

rally's plugin layer is a different thing entirely: `rally-plugin` is an upstream-opencode
**compatibility** surface (Bun sidecar, JSON-RPC over stdio), not the product's own architecture.
Two consequences for this plan:

- **Do not** build a plugin registry, config table, or loader for subagents (§Phase A step 5: a
  trait with two impls is the whole design).
- **Do** take the *seam* idea — definition, provider, consumer, all three or it is not a seam —
  because that is what makes "delegate to Codex" additive later instead of a rewrite.

### Why this is not a copy of dsh

`/tmp/rally/project/deepseek-harness/packages/team/agent-team/README.md` says it plainly:

> Team does not create isolated working directories, coordinate across processes, or
> automatically release task owners.

> **One process** — members can observe shared filesystem edits; this package provides no
> worktree, remote member, merge, or filesystem lock.

> **Advisory write scopes** — Bash, formatters, code generators, and direct external writers
> can bypass filesystem version checks; Leads must coordinate ownership and review the final diff.

So dsh = **one checkout, many agents, one board.** rally = **many checkouts, no board.**
The product is the union.

---

## 2. Where rally is today (facts, with references)

### The subagent tool

`crates/rally-tools/src/tools/subagent.rs` — 265 lines, schema has five fields
(`agent`, `description`, `prompt`, `model?`, `sessionID?`).

| Concern | Today | Reference |
|---|---|---|
| Depth limit | walks `parent_id` upward, compares to `experimental.subagent_depth` (default **1**) | `subagent.rs:143-161` |
| Permission | `assert("subagent", [agent.id])` against the **caller's** ruleset | `subagent.rs:169` |
| Create child | `host.session_create(parent, description, agent, model)` — no directory | `subagent.rs:204` |
| Seed | literal prefix `"You are a subagent spawned by another session.\n"` + prompt | `subagent.rs:213` |
| Prompt / resume | `host.session_prompt(child, text, resume)` | `subagent.rs:214`, `host.rs:228` |
| Report | `host.subagent_job_start(JobRecovery::Subagent { .. })` → outbox → `<subagent>` notice | `subagent.rs:217-224`, `job.rs:794` |
| Continuation | re-call with `sessionID`, ownership checked via `parent_id` | `subagent.rs:181-186` |
| Interrupt | **human only** (`composer.subagent.interrupt`, `ctrl+d`) → `Coordinator::interrupt` | `coordinator.rs:236` |

The description tells the model:

> Do not sleep, poll, or proactively check on the child's progress.

i.e. the only wait mechanism is "end your turn".

### What already exists underneath (this plan is mostly plumbing)

- `Coordinator::wake(key, scope)` — `coordinator.rs:223`
- `Coordinator::is_active(key)` — `coordinator.rs:94`
- `Coordinator::interrupt(key, reason, await_settlement)` — `coordinator.rs:236`
- `Jobs::get(id)` — `job.rs:205`; `Jobs::prepare_subagent_report` — `job.rs:618`
- `inbox::admit` — `inbox.rs:186`; `inbox::pending_steers` — `inbox.rs:114`
- `worktree::create` — `worktree.rs:147`; `worktree::remove` — `worktree.rs:218`; `worktree::list` — `worktree.rs:329`
- model-visible worktree tools already registered — `tools/opencode.rs:38`
- per-session working directory already threaded into every tool — `tool.rs:251-260`
  (`ToolContext.directory`, `ToolContext.worktree`)
- `vcs::diff` for collecting a branch's changes — `vcs.rs:271`
- `kv_get` / `kv_set` / `kv_scan` for a board without a schema change — `rally-storage/src/kv.rs`

### Where rally is already ahead (keep it; do not regress)

Two things rally does that neither reference does, and both are easy to lose in a rewrite:

**1. Instruction deltas mid-session.** `instruction_state.rs` diffs each `Source`, admits the
changed values as blobs, and publishes `SessionEvent::InstructionsUpdated { delta, text }`; the
model sees only what changed (`instructions::render_update`, `instruction_state.rs:111`). dsh
arrives at the same design independently — `dsh-system-prompt` *"Each Session receives only new
or changed system text; unchanged instructions remain in history"* — and Hermes deliberately does
the opposite, freezing the prompt for prefix-cache reasons
(`agent/system_prompt.py:842`: *"Never re-rendered mid-session"*). rally's choice is the right one
for a coding agent; the cost is a cache miss when instructions change, and the millisecond-grain
`instructions::hash` dedupe is what keeps that rare. **Do not trade this away for a frozen prompt
in the name of caching.**

**2. Per-file mutation locks.** `file_mutation::with_lock` (`file_mutation.rs:33`) is a
process-wide keyed mutex that `edit` and `patch` hold across the whole read-modify-write. dsh
explicitly does **not** have one — its own README says write scopes are advisory and *"Bash,
formatters, code generators, and direct external writers can bypass filesystem version checks."*
Hermes has no lock either; its answer is one process per profile. rally has the primitive both
lack; §Phase D0 is the small fix that extends it to `write`, and §Phase D is what makes it matter
(several agents in one directory).

### The trap: rally's fork is not a subagent fork

`Sessions::fork` (`session.rs:356`) copies messages up to a boundary, then `project_fork`
(`rally-storage/src/projector.rs:467`) inserts the new session with **`parent_id = NULL`** and
`fork_session_id` pointing at the original. A forked session is a **sibling branch**, not a child.

Reusing it directly breaks three things:

1. the depth walk in `subagent.rs:143` (walks `parent_id`),
2. the ownership check in `subagent.rs:181-186` (`existing.parent_id != ctx.session_id`),
3. `fork_notice.rs` would inject *"background subagents started before the fork go to the
   original, never here"* — the opposite of what a child needs.

**Decision: do not reuse `session.forked` for subagent seeding.** Keep the fork feature as-is.

---

## 3. Gap table vs dsh

| Capability | dsh | rally today | Phase |
|---|---|---|---|
| Seed child with parent conversation | `subagent-fork-in-process` (completed turns only, one-time snapshot) | literal one-line prefix | **A** |
| Named children, unique among siblings | reserved at admission (`lead`, `reviewer/checker`) | sessionID only | **B** |
| Concurrency ceiling per tree | `maxActiveSubagents` 8, rejects (never queues) | none | **B** |
| Ancestor-only authority | explicit: parent grants do not imply child access | per-call assert, no lineage | **B** |
| `list_agents` / `send_message` / `interrupt_agent` / `wait_agent` | `tool-subagent-control` | none model-facing | **C** |
| Shared durable state across rounds | `agent-team` + `tool-agent-team` (CAS revisions, DAG deps, 256 cap) | `todowrite` only (in-context) | **D** step 9 (file) → **E** (CAS) |
| Worktree isolation | **none** (shared checkout, advisory scopes) | worktrees exist but not wired to subagents | **D** |
| One workspace per task, shared by its agents | no | no | **D** |
| Per-file write serialization (`edit` yes, `write` no) | no | partial — `write` races today | **D0** |
| Published file claims | advisory `writeScopes` | none | **D** |
| A loop that drives the team to done | none — no goal/loop engine anywhere | `/goal`: verifier pass, 50 rounds, 3 stalls, watchdog (`goal.rs`) | **exists** — do not rebuild |
| Independent verifier on a different model | `agentPreset` per child | `/goal`'s judge uses the session's own model and transcript | **C** (a `reviewer` child) |
| Team state that survives the context window | `agent-team` CAS board | `todowrite` only — in-context, invisible to a sibling | **D** step 9 (file), **E** (CAS tools) |
| Pluggable delegation backends | **seven** behind one `ctx.subagents` seam (spawn, fork, acp, codex, claude-code, sdk) | one hardcoded impl (`session_create` inline) | **A** (seam) |
| Per-tool invocation policy | `{modelInvocable, userInvocable}` per skill | `autoinvoke` only; control authority is a runtime check | **C** |

---

## 4. Locked design decisions

1. **Opt-in, not default.** `subagent` keeps today's behaviour unless the caller asks for
   `context: "fork"` / `workspace: "task"`. No silent token or disk cost for existing users.
2. **Admission rejects, never queues.** dsh's reasoning, kept verbatim: *"Admission does not
   queue, because a parent waiting for descendants must not wait for its own occupied slot."*
   A blocked parent is a deadlock.
3. **Ancestors only.** `send_message` / `interrupt_agent` are upward-authorized
   (caller must be an ancestor of the target). **No sibling-to-sibling messaging in v1** — it is
   the privilege-escalation surface for zero product value at this stage.
4. **`wait_agent` waits on the caller's own inbox**, not on a child's status. Waiting on
   arbitrary sources is how deadlocks happen.
5. **Never auto-merge.** A task branch is *collected and reported*; the Lead (or the human)
   merges it once, when the task's last child settles. Auto-merge contradicts `AGENTS.md`.
6. **Cleanup obeys "never force".** A task worktree with uncommitted changes is reported, not
   removed, and is never removed automatically when a child settles. `worktree::remove(force = false)` already refuses; that refusal is the feature.
7. **Isolation is per task, not per agent.** A worktree is keyed by `(root session, task slug)` and
   shared by every child of that task. Conversation is not a lock: a shared directory needs the
   per-file guard plus published claims (§Phase D0 + D).
8. **New `ToolHost` methods always get default impls.** Eight test impls exist:
   `rally-core/tests/codemode.rs`, `codemode_225.rs`, `codemode_231.rs`, `console_watches.rs`,
   `rally-backend/tests/browser.rs`, `rally-tools/src/tests.rs`, `tools/image_generate.rs`,
   `tools/mcp.rs`. Changing an existing signature breaks all of them.
9. **`generated.rs` is generated.** `crates/rally-server/src/generated.rs` comes from
   `assets/openapi.json` via `crates/rally-server/codegen/gen.py`. Any new event or API type is a
   three-file change (schema, openapi asset, regenerate). Prefer avoiding new events.
10. **Delegation is a seam, not a branch.** `subagent` dispatches through a `Backend` trait from
    Phase A, with `InProcess` (spawn) and `InProcessFork` (fork) as the only impls. Authority and
    admission checks live in `dispatch`, so every future backend inherits them. Adding a backend
    is a trait impl, never an `if` in `subagent.rs`.
11. **The loop is `/goal`; do not build a second one.** The Lead's convergence comes from the
    shipped `/goal` engine (judge, `MAX_ROUNDS`, `MAX_STALLS`, `WAIT_LIMIT`, the
    don't-judge-while-children-run early return at `goal.rs:650`). No new loop, scheduler,
    watcher or state machine. What this plan adds is only what `/goal` needs in order to run a
    *team*: names, a ceiling, control tools, one workspace per task, and state on disk.
12. **The verifier is a child, not a new judge mode.** `/goal`'s judge stays exactly as it is. A
    team gets independence by having the Lead spawn a `reviewer` subagent — ideally with
    `model: "<otherProvider>/<model>"` — whose report the judge then weighs. This keeps
    `goal.rs` untouched and makes "a different model checks the work" a config choice rather
    than a code path.
13. **The ladder is a hint; the allowlist is the bound; the human reads the bill.** The Lead
    decides which model staffs a child. Phase F computes a short, inspectable ladder of cheaper
    models that are legal for the parent, labels each rung with the task kind it suits, and the
    spawn brief tells the Lead to choose from it. `experimental.subagent_models` (globs, empty =
    today's behaviour) is the hard bound; a rung outside it is refused with a typed error naming
    the allowed set. No automatic cost router, no auto-escalation from history: outcome stats are
    *shown* in `/usage`, never applied behind the user's back.

---

## 5. Phases

Each phase: one worktree, one branch, one PR, one `docs/phases/NN-slug.md` entry (no index —
`AGENTS.md`, "Rule: keep everything documented").

```
git worktree add wt/subagent-fork -b feat/subagent-fork
```

Verification commands assume the tmpfs workaround from `AGENTS.md`:

```
TMPDIR=/var/tmp/rally-tmp cargo test --workspace
```

---

### Phase A — Fork: seed the child with the parent's completed turns

> **Landed** as `docs/phases/65-a-forked-subagent-is-seeded-with-its-parents-turns.md`, with one
> scope cut worth knowing before reading on: the seed carries **prose only**. `transcript()`
> keeps user text and assistant text and drops `AssistantContent::Tool` (calls *and* results)
> and reasoning, on the grounds that the parent's tool traffic is its private working. So a
> child inherits what the parent *said*, not what it *saw* — a handler signature the Lead only
> learned from a `read` is **not** in the seed. This is the reason `AGENTS.md`'s "every brief is
> self-contained" still holds for file-level detail. Reversing it would mean changing a merged
> design decision and the test that pins it (`transcript_keeps_only_assistant_text`); recorded
> here so the next reader does not assume the walkthrough's `[grep … ] [read … ]` block is real.

**Value:** every brief shrinks. Today the child sees nothing, so the Lead re-types context on
every dispatch — and `AGENTS.md` ("every brief is self-contained") exists only to compensate.

**Shape:** a one-time snapshot of the parent's **completed** turns, taken at fork time. The
parent's in-flight turn is never included (a subagent starts *during* a parent turn).

**Steps**

1. `crates/rally-tools/schemas/subagent.json`: add
   `"context": {"type": "string", "enum": ["fresh", "fork"], "default": "fresh"}`.
2. `crates/rally-tools/src/tools/subagent.rs`:
   - `Input` gains `context: Option<Context>`.
   - New branch at `subagent.rs:213`: when `context == fork` and `existing.is_none()`, build the
     seed instead of the one-line prefix.
3. `crates/rally-tools/src/host.rs`: new method **with a default impl**:

   ```rust
   async fn session_transcript(&self, _session_id: &str) -> Result<String, String> {
       Err(unsupported("transcripts"))
   }
   ```

4. `crates/rally-core/src/host.rs`: implement it with
   `crate::history::load(self.app.db…, session, Boundary::Model(&model))` (`history.rs:187`),
   rendered as a plain `user`/`assistant` transcript block, wrapped so the child can tell it
   apart:

   ```
   <parent-transcript>
   …completed turns…
   </parent-transcript>

   You are a subagent. Continue from the transcript above and do the task below.
   <task>…</task>
   ```

   The transcript becomes part of the child's first message → it is **logged**, satisfying
   *model-visible ⟺ logged* for free.

5. **Introduce the provider seam now, not later** (dsh's one architectural lesson worth taking).
   A *seam* is three roles: a **definition** (the interface), a **provider** (an implementation),
   and a **consumer** (the tool). dsh's own words: *"one role alone is not a seam"* — and their
   subagent group has seven providers behind one interface, from a fresh in-process child to a
   delegated turn in another product (`subagent-acp`, `subagent-codex`, `subagent-claude-code`,
   `subagent-dsh-sdk`).

   rally is one hardcoded impl: `subagent.rs:204` calls `host.session_create` directly, so
   "delegate to Codex" or "delegate to Claude Code" would be a rewrite rather than an impl.

   ```rust
   /// How a child is seeded when it is created.
   pub enum Seed<'a> {
       /// Today: a one-line prefix plus the prompt.
       Fresh,
       /// Phase A: the parent's completed turns, then the prompt.
       Fork { transcript: &'a str },
   }

   /// `subagent::dispatch`: the delegation backend seam.
   #[async_trait]
   pub trait Backend: Send + Sync {
       fn name(&self) -> &str;
       async fn dispatch(&self, ctx: &ToolContext, req: Dispatch<'_>) -> Result<Child, ToolError>;
   }
   ```

   Two impls in this phase: `InProcess` (spawn — byte-for-byte today's behaviour) and
   `InProcessFork` (Phase A's seed). `context: "fresh" | "fork"` selects between them, so the
   enum the model sees is exactly the provider name set. A later `backends: ["codex"]` value is
   then additive: one trait impl, no changes to `subagent.rs`'s body, and the authority checks in
   Phase B/C apply to every backend uniformly because they live in `dispatch`, not in the impl.

   Do **not** build a registry, a config table, or a plugin loader for this in Phase A. Two
   `match` arms and a trait object are enough; dsh needed seven backends before the registry
   earned its keep, and rally has zero external ones today.

**Rejected option (recorded):** a `metadata.seed = {from, seq}` pointer read by `history.rs` at
load time. Cheaper on tokens, but `history::entries_before` (`history.rs:122`) grows a
cross-session case and compaction has to understand a prefix it did not produce. Revisit only if
A's token duplication measurably hurts (→ Phase A′ below).

**Files owned:** `crates/rally-tools/schemas/subagent.json`,
`crates/rally-tools/src/tools/subagent.rs`, `crates/rally-tools/src/tools/subagent_backend.rs`
(new — the `Backend` trait and its two in-process impls), `crates/rally-tools/src/tools/mod.rs`,
`crates/rally-tools/src/host.rs`, `crates/rally-core/src/host.rs`.

**Acceptance**
- `cargo test -p rally-tools subagent` — existing tests still pass with `context` omitted.
- `cargo test -p rally-core history`.
- New test in `crates/rally-tools/src/tools/subagent.rs` (MockHost): `context: "fork"` puts the
  parent transcript in the child's first prompt; `context` omitted keeps the old prefix; a
  second call with `sessionID` never re-seeds.
- Test: `subagent` never branches on `context` itself — it resolves a `Backend` and calls
  `dispatch`, and the `InProcess` impl receives exactly the arguments the old inline code built
  (a MockHost assertion, so a later refactor cannot silently change spawn's behaviour).
- Manual: Lead asks a follow-up question; child answers without the Lead restating the task.

---

### Phase B — Names, ceiling, lineage authority

> **Landed** as `docs/phases/66-a-subagent-has-a-name-a-ceiling-and-a-lineage.md`. Two placements
> moved from what this section says, because the planned one was not buildable:
>
> - **Step 4's `spawn_allowed` is a `ToolHost` method, not a `rally-core` helper.**
>   `rally-core` depends on `rally-tools`, not the reverse, so a tool cannot call into
>   `rally-core`. The lineage intersection is `ToolHost::subagent_spawn_allowed`
>   (`crates/rally-tools/src/host.rs`, default `Ok(true)`), implemented for real by `CoreHost`.
>   The intersection logic itself is where step 4 wanted it; only the call path changed.
> - **Step 1's name is claimed, not reserved synchronously.** The session store has no
>   compare-and-set on metadata, so `claim_name` reads the caller's children and writes the name
>   once the child exists (`subagent.rs`). Two simultaneous spawns with the same explicit name can
>   both take it; the next spawn sees the collision and suffixes. Deliberate: a name is a handle,
>   not a lock.
> - **Step 3 is still open.** Nothing outside this plan tells a user a team needs
>   `experimental.subagent_depth: 2`.

**Value:** no more copying `ses_…` ids; no runaway spawning; a child can never ask for an agent
the Lead was not allowed to spawn.

**Steps**

1. **Name.** `subagent` gains `name: Option<String>` (pattern `^[a-z][a-z0-9_-]{0,31}$`).
   - Default: derived from `description` (slugified, `-2`, `-3` on collision).
   - Uniqueness: among children of the caller, checked and **claimed** at admission — a taken
     name suffixes rather than fails, and a name whose every suffix is taken fails the call.
   - Storage: `metadata.agentName` on the child session (metadata already round-trips through
     `session.created`, no schema change). Expose in `list_agents` (Phase C).
2. **Ceiling.** `experimental.subagent_max_active`, default `8`, counted across the caller's whole
   tree (walk to root, count active children). At the cap: a typed error
   (`SUBAGENT_LIMIT_REACHED` with the limit and live count). **Reject, do not queue.**
3. **Depth.** `experimental.subagent_depth` stays at its default `1`, but document that a team
   needs `2` (Lead → teammate). No code change beyond the doc + the error message already at
   `subagent.rs:158`.
4. **Lineage authority.** Replace the flat assert at `subagent.rs:169` with an intersection down
   the lineage: a child may spawn agent *X* only if the position is allowed for **every**
   ancestor, not just the immediate caller. dsh's rule: *parent/global grants do not imply child
   access.*
   - New `ToolHost` method
     `async fn subagent_spawn_allowed(&self, session_id: &str, agent_id: &str) -> Result<bool, String>`,
     walking `parent_id` upward. **Not** a free function in `crates/rally-core/src/permission.rs`:
     `rally-core` depends on `rally-tools`, so the dependency only permits the call in this
     direction. `CoreHost` implements the intersection.
   - The subagent tool already walks the same chain for depth (`subagent.rs:143`) — extend that
     loop rather than writing a second walk.

**Files owned:** `crates/rally-tools/src/tools/subagent.rs`,
`crates/rally-tools/schemas/subagent.json`, `crates/rally-config/src/schema.rs`,
`crates/rally-config/src/flag.rs`, `crates/rally-tools/src/tool.rs` (`ToolConfig`),
`crates/rally-core/src/host.rs` (wire the new limit), `crates/rally-core/src/agent.rs`.

**Acceptance**
- `cargo test -p rally-tools subagent` and `cargo test -p rally-config`.
- Tests: duplicate sibling name rejected; 9th concurrent child rejected with the typed error;
  a child whose ancestor denies `subagent:review` cannot spawn `review`; depth-2 spawn allowed
  only when `subagent_depth >= 2`.

---

### Phase C — Control tools: turn the Lead into a manager

> **Landed** as `docs/phases/72-phase-c-control-tools.md`. Two placements in the text below did not
> survive implementation:
>
> - The "depends on A's `Backend` seam" paragraph is wrong about what that seam does. A's
>   `subagent_backend::Backend` is **spawn dispatch**; control authority lives in the tools'
>   descendant walk, with one new `ToolHost` method (`session_event_subscribe`) for `wait_agent`.
> - `advertisedTo` was a design sketch, not an upstream schema field. The existing `advertised()`
>   mechanism hides the four tools from a leaf. `DefinitionContext::session_is_task_root` is set
>   for a root session or a session with a `taskOwner`/`taskRoot`/`agentTask` metadata marker; no
>   marker is written yet, so "task root" currently falls back to depth 0. The runtime ancestor
>   check remains the enforcement.
>
> `list_agents` reports running/idle via `ToolHost::subagent_running` rather than reading
> `Jobs::get` directly (the tool cannot reach `rally-core`); `wait_agent` listens for real
> `session.inbox.delivered` envelopes on the bus rather than subscribing to an event-name string.

**Value:** the biggest behaviour change per line, because every primitive already exists.
Turns "end your turn and hope" into real management.

**New tool module:** `crates/rally-tools/src/tools/subagent_control.rs`, registered in
`crates/rally-tools/src/tools/mod.rs` next to `subagent` (`mod.rs:95`), plus schemas in
`crates/rally-tools/schemas/`.

| Tool | Input | Behaviour | Underneath |
|---|---|---|---|
| `list_agents` | `{}` | `{running, limit, agents: [{name, sessionID, agent, model, status, directory}]}` for the caller's tree | `parent_id` walk + `Jobs::get` (`job.rs:205`) + `worktree::list` (`worktree.rs:329`) |
| `send_message` | `{target, text}` | steer a running child; resume an idle one | `session_prompt` (`host.rs:228`) + `Coordinator::wake` (`coordinator.rs:223`) |
| `interrupt_agent` | `{target}` | stop a descendant's current turn; unclaimed queued messages survive | `Coordinator::interrupt` (`coordinator.rs:236`) |
| `wait_agent` | `{timeout_ms}` (10_000–3_600_000, default 60_000) | wait for **the caller's own inbox** to receive something; return the notice | bus subscribe, filter `session.inbox.delivered` (`event.rs:187`) |

`wait_agent` must be cancellable by `ctx.cancel` and must return a distinct
`timeout` result (not an error) so the model can decide to end its turn.

**Authority.** `send_message` and `interrupt_agent` require the caller to be an **ancestor** of
the target; `list_agents` only reveals the caller's own subtree. Reject with a typed error.

**Make the authority visible in the schema, not only in a check.** dsh gives every skill two
booleans — `{modelInvocable, userInvocable}` — so one catalog serves two surfaces and a
human-only command is *never advertised* to the model. The same idea applies to control tools,
and it is worth more than the check alone because the model can then see what it is allowed to do
before it tries:

```jsonc
// subagent_control_list_agents.json
{ "advertisedTo": { "enum": ["lead", "member"], "default": "lead" } }
```

- `lead` — a root session (depth 0) and any depth that is the root of its own task: the tool is
  advertised and works.
- `member` — a leaf child: the four control tools are **not advertised at all**.

The runtime ancestor check stays and remains the enforcement (schemas are not security); the
advertisement is what stops a leaf child from planning around a tool it will be refused. This is
dsh's `modelInvocable` applied at the seam rather than per skill, and it costs one `advertised()`
arm per tool — the same arm `edit` already uses to hide itself when `patch` is on
(`edit.rs:476-478`).

The forward-looking half: once Phase A's `Backend` seam exists, an out-of-process backend
(`codex`, `claude-code`) inherits the same advertisement and the same ancestor check for free,
because both live in `dispatch` — which is exactly the argument for building the seam in A rather
than hardcoding a second branch.

**Files owned:** `crates/rally-tools/src/tools/subagent_control.rs` (new),
`crates/rally-tools/schemas/subagent_control_*.json` (new),
`crates/rally-tools/src/tools/mod.rs`, `crates/rally-tools/src/host.rs`,
`crates/rally-core/src/host.rs`. Depends on A's `Backend` seam for the authority placement;
if A has not landed, put the check at the top of each tool's `execute` and move it in A's
follow-up — do not duplicate it.

**Acceptance**
- `cargo test -p rally-tools` and `cargo test -p rally-core inbox`.
- Tests: `list_agents` on a root with 3 children shows 3 and `limit: 8`; a grandchild's list never
  shows the root's siblings; `send_message` to a non-descendant is rejected; `wait_agent` returns
  when a `session.inbox.delivered` for the caller arrives, and returns `timeout` otherwise.
- Test: a leaf child (depth ≥ 1, not a task root) does not advertise `interrupt_agent` or
  `send_message`, while a root does; the runtime check still refuses a direct call from the leaf.
- Manual: Lead spawns two children, calls `wait_agent`, receives the first completion, keeps working.

---

### Phase D0 — Fix the `write` lock gap (prerequisite, independent)

**Value:** today two agents in the **same directory** can silently lose each other's writes. This
is a real bug in shipped behaviour, not a subagent feature — and every conversation about shared
worktrees is built on top of it.

`crates/rally-tools/src/file_mutation.rs:33` already provides a process-wide keyed mutex:

```rust
/// `FileMutation.withLock(paths)`: process-wide keyed mutex over sorted, de-duplicated resolved paths.
pub async fn with_lock(paths: &[PathBuf]) -> TransactionGuard
```

`edit` holds it across the whole read-modify-write (`edit.rs:481-483`), and `patch` takes it
(`patch.rs:332`). **`write` does not**: it reads at `write.rs:69` and writes at `write.rs:80`
with no guard between. `shell` takes nothing.

```
agent A: read  mod.rs  (write.rs:69)   "pub mod auth; pub mod logging;"
agent B: read  mod.rs  (write.rs:69)
agent A: write mod.rs  (write.rs:80)   "... + pub mod ratelimit;"
agent B: write mod.rs  (write.rs:80)   "... + pub mod tracing;"   ← A's line is gone
```

**Steps**

1. `crates/rally-tools/src/tools/write.rs`: resolve the target, take
   `file_mutation::with_lock(&[target.absolute.clone()])`, and hold it across the read, the diff
   preview, `super::assert`, and the write. The order matters — the preview the model sees must be
   the file the write lands on.
2. Do **not** lock `shell`. A lock around an arbitrary process is a deadlock generator. Record it
   instead: `shell` is the one writer that bypasses every guard (this is exactly dsh's own
   advisory-write-scope caveat), so the Lead must be told, not protected.

**Files owned:** `crates/rally-tools/src/tools/write.rs`.

**Acceptance**
- `cargo test -p rally-tools write`.
- Test: two concurrent `write` calls to the same path with different content never interleave —
  the final file is one of the two inputs, never a mix, and both calls return the content they
  actually wrote.
- Existing tests unchanged (the guard is invisible when there is no contention).

---

### Phase D — One worktree per task, shared by that task's agents

> **Landed** as `docs/phases/74-phase-d-one-worktree-per-task.md`, with these placements in the text
> below changed by implementation:
>
> - Step 2's "registers the row (`worktree.rs:189`) so `worktree_list` / `worktree_remove` already
>   see it" is not how it works. The task record is a rally-owned kv row
>   (`subagent-task:<root>:<task>`); the worktree itself is created through the existing
>   `worktree::create`. Step 9 asks `.rally/team.md` to be both committed and excluded, which is
>   contradictory; it is written and excluded, not committed.
> - Step 5's claim TTL comes from a fixed 600000 ms default. `subagent_claim_ttl_ms` is declared in
>   the schema but not wired through `normalize.rs` (not an owned file), so it cannot be set from
>   config yet; `subagent_claim_enforce` is read directly from the session location's config files.
> - Step 6's extras were moved out of `JobRecovery` (adding fields there broke a struct literal in
>   `rally-backend`, not an owned crate). Branch, claims and diffstat are computed at notice
>   delivery time, so old recovery rows keep replaying.
> - `subagent_backend.rs` is untouched: the task path calls the new `ToolHost::session_create_in`
>   directly and reuses the public seed helper. The shared path is unchanged.

**Value:** the agents working on one task see the **same files**, so "look at line 40 of `mod.rs`"
means the same thing to all of them, and their messages are about the code rather than about two
divergent copies of it. Isolation happens **per task**, not per agent — so there is one branch to
merge, not N.

#### Why not a worktree per agent

Two costs, both measured:

- **Build directories.** A rally worktree costs ~18 MB of `.git`. A *build* costs 2.3 GB
  (`target/` in this repo). Three children each running `cargo test` is three cold workspace
  builds competing for the same cores.
- **Conversation breaks.** In separate worktrees, `ratelimit` says "I added the module to
  `mod.rs`" and `wire` says "I don't see it." Both are correct — they are looking at different
  files. Talking stops being useful exactly when it matters.

Hermes reaches the same conclusion and ships it opt-in
(`website/docs/user-guide/features/delegation.md:756`), and puts the workspace on the **task** row,
not the child (`hermes_cli/kanban_db.py:787`: `workspace_kind`, `workspace_path`, `branch_name`,
`project_id` on `tasks`). dsh has no isolation at all and says so:

> **One process** — members can observe shared filesystem edits; this package provides no
> worktree, remote member, merge, or filesystem lock.

#### Why not one worktree for the whole team with no rules

Because a shared checkout plus "they'll talk about it" is not a lock. `advisory agreement` loses
writes silently — see the Phase D0 trace. Conversation fixes *decisions*; the per-file guard and
an explicit claim fix *writes*.

#### The shape

```
Lead session            ~/work/acme/quoting                     branch main
└── task "rate-limiting"  ~/.rally-wt/quoted-rate-limiting       branch feat/quoted-rate-limiting
    ├── ratelimit   (writer of src/middleware/*)
    ├── wire        (writer of src/routes/quote.rs)
    └── verify      (writer of tests/quote.rs)
```

All three children share **one** directory and **one** branch. They can read anything, message each
other, and edit their own files. `verify` breaking the build also breaks `ratelimit`'s build — that
is the accepted price, and it is the same price a human pays working in the repo.

**Steps**

1. **Schema.** `subagent` gains two fields
   (`crates/rally-tools/schemas/subagent.json`):

   ```jsonc
   "workspace": { "enum": ["shared", "task"], "default": "shared" },
   "task":      { "type": "string", "pattern": "^[a-z][a-z0-9-]{0,39}$" }
   ```

   `workspace: "task"` requires `task`. `workspace: "shared"` ignores it. Default stays `shared`
   so nothing changes for existing callers.

2. **Resolve the task worktree, create once and reuse.** A task worktree is keyed by
   `(root session, task slug)` and recorded in `kv` (durable, no schema change):

   ```
   subagent-task:<rootSessionID>:<task>  →  { directory, branch, created, createdBy }
   ```

   First claimant calls the existing `worktree::create` (`worktree.rs:147`) with
   `from = ctx.directory`, `branch = feat/<lead-slug>-<task>`, parent from
   `experimental.worktree_parent`, and registers the row (`worktree.rs:189`) so `worktree_list` /
   `worktree_remove` already see it. Every later claimant **reads the kv row and reuses it** — no
   second `worktree add`, no second branch.

   Concurrency: create under the same keyed-mutex pattern as `file_mutation::with_lock`,
   keyed on the kv key, so two simultaneous first-claimants cannot both run `worktree add`.

3. **Create the child in it.** `CreateInput.location` exists (`session.rs:29`) but
   `CoreHost::session_create` (`host.rs:198`) never sets it. Add a **new** trait method with a
   default impl (decision 8 — eight test impls exist):

   ```rust
   async fn session_create_in(
       &self, parent_id: &str, title: &str, agent: &str,
       model: Option<ModelRef>, directory: Option<String>,
   ) -> Result<SessionSummary, String> { self.session_create(parent_id, title, agent, model).await }
   ```

   Do **not** add a parameter to `session_create`.

4. **Isolation is then free.** `ToolContext.directory` becomes the task worktree, and
   `read`/`edit`/`patch`/`shell` already resolve against it (`edit.rs:481`, `shell.rs:407`).

5. **Claims — the part that makes talking work.** A claim is *not* a lock. It is a published
   intention, so the other agent learns about a rewrite **before** it reads a stale file.

   ```
   claim   { "paths": ["src/middleware/mod.rs"], "ttl_ms": 600000 }
     → { "path": "src/middleware/mod.rs", "owner": "wire",
         "sessionID": "ses_01J8B...", "expires": "…T14:30:00Z" }

   send_message { "target": "ratelimit",
                  "text": "I have mod.rs. Send me your `pub mod` line and I'll add it." }
   ```

   Storage: `kv` under `subagent-claim:<rootSessionID>:<absolute path>` →
   `{ owner, sessionID, expires }`. Expiry is mandatory (default 10 min) so a crashed child cannot
   hold a file forever.

   Tools: `claim` / `release` / `claims` (no argument → the caller's task worktree).
   `list_agents` (Phase C) reports each child's claims.

   **Enforcement is off by default** (`experimental.subagent_claim_enforce`), because a warning
   the model can read is usually enough and a hard failure in the middle of a legitimate rewrite is
   worse. When on, `edit` / `write` / `patch` reject with `FILE_CLAIMED_BY: <name>` naming the
   holder and its expiry. Wire it through a new `ToolHost` method with a default impl so nothing
   changes until it is implemented:

   ```rust
   async fn claim_check(&self, _session_id: &str, _path: &Path) -> Result<(), String> { Ok(()) }
   ```

6. **Collect on settle — one branch per task, not per child.** Extend the completion notice
   (`job.rs:794`, `format_body` `job.rs:755`) with the task worktree, not the child: the branch and
   a `diffstat` from `vcs::diff` (`vcs.rs:271`), plus which paths that child claimed. The Lead
   merges **one** branch when the last child of the task settles.

7. **Cleanup.** A task worktree outlives its children. It is removed only when the Lead asks
   (`worktree_remove`, `worktree.rs:218`) — which already refuses while changes are uncommitted
   without `force`. Never remove a task worktree automatically on child completion: another
   child may still be working in it.

8. **Failure path.** If the worktree cannot be created (not a git project, `worktree add` failed),
   return a typed error. Do **not** silently fall back to `shared` — a Lead that asked for
   isolation and got the Lead's directory will merge a branch that does not contain what it thinks
   it does. (Hermes degrades silently here; for rally that is the wrong call.)

9. **The task worktree carries the team's state file.** Because the agents do not chat (decision
   3) and the Lead's `todowrite` is invisible to them, the shared picture has to be a file the
   task worktree already holds:

   ```
   <task worktree>/.rally/team.md
   ```

   - **Written by the Lead**, once, when the task worktree is created (step 2): the objective,
     the stop condition as a literal command, the task's subtasks with their owners and their
     declared paths, and the merge order.
   - **Read by every child**: the spawn brief ends with *"the plan is `.rally/team.md`; append to
     your section, do not rewrite another agent's."*
   - **Append-only per agent**, one `## <agent name>` section each, so two agents never edit the
     same lines. The per-file guard (D0) makes the append safe even without a claim.
   - **Committed on the task branch**, so it survives the loop: the next round reads it, and the
     human reads it in the diff. This is the concrete form of *"the agent forgets, the repo
     doesn't."*
   - **Not an event, not a schema change.** A markdown file in the worktree costs nothing
     (decision 9, avoid new events) and is what makes §1's loop converge across rounds.

   `.rally/` is added to the task worktree's `.git/info/exclude`, not to the repository's
   `.gitignore` — rally must never modify the user's tracked ignore file for its own bookkeeping.

   **Why this is not Phase E.** Phase E is a *CAS board with tools* (`team_task_create` etc.).
   This step is a file and a convention, inside a worktree that phase already creates. The loop in
   §1 does not work without it; it works fine without Phase E.

#### Files owned

`crates/rally-tools/src/tools/subagent.rs`, `crates/rally-tools/schemas/subagent.json`,
`crates/rally-tools/src/tools/subagent_control.rs` (claim/release/claims),
`crates/rally-tools/src/host.rs`, `crates/rally-core/src/host.rs`,
`crates/rally-core/src/job.rs`, `crates/rally-core/src/subagent_report.rs`,
`crates/rally-config/src/schema.rs` (`subagent_claim_enforce`, `subagent_claim_ttl_ms`),
`assets/prompt/subagent/*.txt` (the `.rally/team.md` paragraph appended to a spawn brief).

#### Acceptance

- `cargo test -p rally-tools subagent`, `cargo test -p rally-core job`,
  `cargo test -p rally-git worktree`.
- Test: two children with the **same** `task` end up with the same `location.directory` and the
  same branch, and `worktree add` ran once (count the `worktree` rows).
- Test: two children with **different** `task` values get different directories and branches.
- Test: `workspace: "shared"` leaves `location.directory == ctx.directory`, exactly as today.
- Test: `workspace: "task"` in a non-git project returns a typed error, and no session is created.
- Test: `claim` on a path, then a second `claim` from another child reports the holder; with
  `subagent_claim_enforce: true` a `write` to that path fails naming the holder; `release` clears it.
- Test: an expired claim is not reported as held.
- Test: a task worktree contains `.rally/team.md` with the objective and the stop condition, the
  spawn brief names it, and `.rally/` is excluded without touching the repository's `.gitignore`.
- Manual: `list_agents` groups three children under one directory; the Lead merges one branch and
  the suite is green.

### Phase E — The shared board as tools (build last, likely never)

**Do not start this phase until Phase D has been used on real work.** D step 9 already gives the
team a shared, durable picture (`.rally/team.md` in the task worktree), which is what §1's loop
needs to converge. What E adds is a *structured, concurrent-safe* board: revision checks so two
agents cannot silently overwrite each other's task rows, dependencies between tasks, and an
owner field the runtime can enforce. That earns its keep when agents divide **unknown** work with
no human in the loop — a different product from "one human, one task, the Lead decomposes.

If it is built:

- **Storage:** `kv_get`/`kv_set`/`kv_scan` (`rally-storage/src/kv.rs`) under
  `team:<rootSessionID>:task:<n>`, each record carrying `revision`. No schema change; tool results
  are already logged as events, so the board is reconstructable.
  Only introduce a `session.team.task` event if the board must survive replay *without* tool
  results — that costs `assets/openapi.json` + `gen.py` + `generated.rs` (decision 9).
- **Tools:** `team_task_create` / `team_task_list` / `team_task_get` / `team_task_update`.
  Fields: `id`, `title`, `details`, `status`, `owner`, `dependsOn[]`, `writeScopes[]`, `revision`.
- **CAS:** every mutation takes `expectedRevision`; stale → `TEAM_TASK_STALE_REVISION`.
- **Dependencies:** a task is claimable only while `pending` and all `dependsOn` are `complete`;
  otherwise `TEAM_TASK_BLOCKED` (checked *after* ownership).
- **Cap:** 256 non-deleted tasks, typed error on exhaustion.
- **Rally advantage:** in dsh a `writeScope` is an advisory string. In rally a claimed task can
  **own an actual worktree** (Phase D), so overlap is enforced, not suggested. That is the one
  thing worth building here that dsh cannot.

**Files owned:** `crates/rally-tools/src/tools/team.rs` (new),
`crates/rally-tools/schemas/team_*.json` (new), `crates/rally-tools/src/tools/mod.rs`,
`crates/rally-tools/src/host.rs`, `crates/rally-core/src/host.rs`.

**Acceptance**
- `cargo test -p rally-tools team`.
- Tests: stale revision rejected; claim blocked on an incomplete dependency; deleted task leaves
  the active list but stays in history; the 257th create fails with the typed error.

**Landed** — `docs/phases/92-the-team-gets-a-shared-task-board.md`, built to the design above with
one addition the spec did not spell out: **ids are never recycled**. The next id is one past the
highest ever used, including deleted rows, so a stale `id` can never come to mean a different task.
The cap counts live rows only, so deleting frees a slot without reusing a number.

The "rally advantage" bullet is **not** wired: `writeScopes` is stored and returned but nothing
enforces it against a claimed worktree. Enforcing it needs the worktree record from Phase D to name
an owner, which is a separate change to `subagent.rs` and its claim path.

---

### Phase A′ — optional, only if A's duplication hurts

Seeded, no-copy child: `metadata.seed = {from: parentID, seq: N}` on a normally-created child
(`parent_id` kept, so depth/ownership/authority are untouched), and `history.rs` prepends that
prefix at load. Cost: `history::entries_before` (`history.rs:122`) learns a cross-session case and
compaction learns a prefix it did not produce. Do not build this speculatively.

**Landed** as `context: "seed"` — `docs/phases/93-a-seeded-child-points-at-its-parents-turns.md`.
Two details differ from the sketch above, both because they are required for correctness:

- The prefix is read in `history::load`, not inside `entries_before`. `entries` stays the function
  that answers "what did *this* session say", which `session_messages`, compaction and the backend
  store all rely on; `load` is the reader that a model sees, and it is the one place a prefix
  belongs.
- Compaction does not "learn a prefix it did not produce" — it **retires** it. Once the child's own
  history starts with a `Compaction`, `load` stops prepending, because the summary already covers
  those turns. Without that, a compacted seeded child would re-send its parent's history raw on top
  of the summary.

---

### Phase F — Triage, staffing, and the reviewer

> **In flight:** F1 is being built on `feat/subagent-triage`; F2 and F3 are designed but not
> started. Ideas from `github.com/JacobNWolf/opencode-subagent-router`; the parts taken are marked
> below and the parts rejected are recorded at the end of this section. The ladder is a **hint**,
> never an override (decision 13), which is why open question 9 stays answered by F2 rather than
> reopened here.

Today rally never asks **whether a task needs helpers**. `subagent` exists, and Phases A–D make a
team *possible*, but nothing decides that a feature request should be split, and nothing stops the
Lead from spawning five children for a one-line typo. The whole plan is opt-in (decision 1), which
is right for a single child and wrong for "the agent runs the job by itself".

Two smaller gaps sit next to it: the schema still says *"NEVER set this model unless the user
explicitly asks"* — the opposite of what a Lead staffing a team must do — and a team needs
`experimental.subagent_depth: 2` with no user-facing warning (Phase B step 3, still open).

#### Phase F1 — Triage: should this be a team at all?

**Value:** the expensive path is taken only when the task earns it. A solo fix beats a team that
steps on itself, so the default on an unclear task is **solo**.

**Shape:** pure function, no model call. `crates/rally-core/src/triage.rs`:

```rust
pub enum TaskKind { Lookup, Mechanical, Review, Implementation, Architecture }
pub enum Shape { Solo, Team }
pub fn triage(task: &str) -> Triage;
// Triage { kind, shape, reason: String, signals: Vec<Signal> }
```

Rules, cheapest first:

| Signal | Reads as | Shape |
|---|---|---|
| one file named, or < ~200 chars, or "typo/rename/format/fix this line" | Mechanical | **Solo** |
| "explain/look up/search/list/where is" | Lookup | **Solo** (one child at most) |
| "review/check/inspect/audit" | Review | **Solo**, may staff one `reviewer` |
| "add/implement/feature/refactor" + more than one file or crate named | Implementation | **Team** |
| "design/architecture/why/race/debug root cause" | Architecture | **Team** with a strong Lead; no downgrade |
| nothing matches, or conflicting signals | — | **Solo**, and say so |

**Enforcement, not just advice.** `ToolHost::subagent_team_allowed(&self, session_id: &str,
active: u64) -> Result<(), String>` gets a default `Ok(())` (decision 8). `CoreHost` refuses a
**team** spawn (the second child of the same task) when triage of the Lead's current objective says
`Solo`, with `TEAM_NOT_JUSTIFIED: <reason>`. A first child is always allowed — the guard is about
*teams*, not delegation. `experimental.subagent_triage` (bool, default `true`) turns the guard off.
The model also learns the rule from `assets/prompt/subagent/triage.txt`, so it usually never hits
the refusal.

**Files owned:** `crates/rally-core/src/triage.rs` (new), `crates/rally-core/src/lib.rs`,
`crates/rally-core/src/host.rs` (implementation), `crates/rally-tools/src/host.rs` (default impl),
`crates/rally-tools/src/tool.rs` (`ToolConfig`), `crates/rally-tools/src/tools/subagent.rs` (call
the guard), `crates/rally-config/src/{schema,normalize,fold}.rs`,
`assets/prompt/subagent/triage.txt` (new). The prompt text is created but not loaded yet.

**Acceptance**

- `cargo test -p rally-core triage`, `cargo test -p rally-core host`,
  `cargo test -p rally-config`, `cargo test -p rally-tools subagent`.
- "fix this typo in README" → Solo; "add rate limiting to every endpoint" → Team; an ambiguous
  prompt → Solo (asserted, not just observed); a second child under a Solo objective is refused
  with `TEAM_NOT_JUSTIFIED` naming the reason; a first child is never refused; `subagent_triage:
  false` disables the guard.

#### Phase F2 — Staffing: whose model does a child get?

**Value:** a lookup runs on a cheap model; a verifier runs on a different, strong one. Today the
schema forbids the Lead from choosing and there is no allowlist.

**Steps**

1. Replace the "NEVER set this model" text in `crates/rally-tools/schemas/subagent.json`: keep it
   for the non-team case, and add "choose from the ladder in your brief for team staffing, or when
   the user asked for a model" for the team case.
2. **The ladder.** `crates/rally-core/src/ladder.rs`, computed from the existing catalog
   (`catalog/models_dev.rs`), deliberately simpler than the upstream router: candidates are the
   same provider and family, strictly cheaper at the base tier, keep tool calling and a context
   window `>= min(parent, 200_000)`; `parent#low` is appended when the parent runs at `high` or
   above; at most 4 rungs, cheapest first, each labelled `lookup` / `bounded` / `focused`;
   `experimental.subagent_ladders` allows an explicit per-parent override, which wins (the
   upstream router's `routes`).
3. **The allowlist.** `experimental.subagent_models: Vec<String>` (globs, default empty = any).
   `resolve_model` (`subagent.rs:71`) refuses a model outside it with `MODEL_ROUTE_NOT_ALLOWED`
   naming the allowed set.
4. The brief (`assets/prompt/subagent/staffing.txt`) tells the Lead the triage kind, the ladder,
   and that price comes from the `models` tool's `cost`. The Lead still chooses.

**Files owned:** `crates/rally-tools/schemas/subagent.json`,
`crates/rally-tools/src/tools/subagent.rs`, `crates/rally-core/src/ladder.rs` (new),
`crates/rally-config/src/schema.rs`, `crates/rally-config/src/normalize.rs`,
`assets/prompt/subagent/staffing.txt` (new).

**Acceptance**

- `cargo test -p rally-core ladder`, `cargo test -p rally-config`, `cargo test -p rally-tools subagent`.
- A cheaper same-family model yields that rung, never a more expensive one; a candidate that drops
  tool calling is excluded; `parent#low` appears only for a high-effort parent; an explicit
  `subagent_ladders` entry overrides the computed rungs; a model outside `subagent_models` is
  refused with the typed error; an empty allowlist changes nothing. The ladder never contains a
  model more expensive than the parent, at any effort level.

#### Phase F3 — The reviewer closes the loop

**Value:** "they check each other until it's done" without sibling chat, which decision 3 and §7
keep out. `/goal` is the loop (decision 11); the reviewer is the independent witness it weighs.

1. After the last child of a task settles, the Lead spawns one `reviewer` child: its model is a
   rung from a **different** provider when one exists, else the strongest allowed model; its brief
   carries the task branch, `vcs::diff` (`vcs.rs:271`) and the stop condition.
2. The reviewer replies with
   `{"verdict":"approve"|"block","blocking":[{"path","line","issue"}]}`. A `block` becomes the
   next round's brief; the child that owns the path is resumed via `send_message` rather than a new
   spawn.
3. `/goal`'s objective is what the human was given: `cargo test ... passes and reviewer
   approves`. Nothing in `goal.rs` changes — `goal.rs:650` already refuses to judge while children
   work, and `goal_touch` already keeps the goal alive for a working grandchild.
4. If the project has no test command, the objective is reviewer-only, and the plan says so in
   `.rally/team.md`.

**Files owned:** `assets/prompt/subagent/reviewer.txt` (new),
`crates/rally-core/src/subagent_report.rs`,
`crates/rally-tools/src/tools/subagent_control.rs` (resume path), and `crates/rally-core/src/goal.rs`
**only** if the reviewer verdict needs an accessor.

**Acceptance:** `cargo test -p rally-core goal`, `cargo test -p rally-core subagent`. A `block`
produces a `continue` round whose brief names the blocked paths; `approve` with red tests still
continues; the reviewer is never the same model as the child it reviews when another provider is
available; a project without tests produces a reviewer-only objective. Manual: one feature request
→ team → reviewer blocks once → child fixes → reviewer approves → `/goal` settles `done`, and the
human sees one branch.

**Order:** F1 → F2 → F3. F1 and F2 both edit `subagent.rs`, so they must not run in parallel; F1
can start as soon as D is green. F3 needs F2's ladder to give the reviewer a different model.

**Upstream ideas deliberately not taken:** a fallback model call to classify the task (a second
model call on every spawn; triage is rules-first and free); writing routing text into
`session.instructions` (rally has no keyed instruction API; the brief carries it); auto-escalation
from prompt-similarity history (invisible model changes; `/usage` shows the stats instead); vector
embeddings (heavy dependency for an escalation-only heuristic); a parent-chosen model with no
allowlist (decision 13 needs a bound).

---

## 6. Order and parallelisation

| # | Phase | Value | Est. | Depends on |
|---|---|---|---|---|
| 0 | D0 — `write` lock gap | fixes a silent data-loss bug today | 0.5 day | — |
| 1 | A — fork seed (inline transcript) + `Backend` seam | briefs shrink ~half; one-impl delegations become additive | 1.5 days | — |
| 2 | B — names, ceiling, lineage authority | usable at scale | 1–2 days | A (same file) |
| 3 | C — `list_agents`, `send_message`, `interrupt_agent`, `wait_agent` | Lead becomes a manager | 3–4 days | B (names) |
| 4 | D — one worktree per task + claims | agents share files and still don't clobber | 3–4 days | B (names), C (messaging), D0 |
| 5 | E — board as CAS tools | only if the D step 9 file proves insufficient | 5+ days | D |
| 6 | F1 — triage + team guard | no team for a one-file fix or an unclear task | 1–2 days | D |
| 7 | F2 — staffing + allowlist | cheap models for cheap work, bounded | 2–3 days | F1, B |
| 8 | F3 — reviewer loop | "they check each other until done" | 2–3 days | F2, C |

Every row above is landed — including 5 (E) and A′, which the plan had marked "likely never" and
"only if A's duplication hurts" respectively, and which the human asked for once everything else was
done. See the status table in `README.md` and, for each, the phase record it names.

**D0 is independent and should ship first** — it is a one-file fix to shipped behaviour, so it does
not need any of the others.

**A, B, C and D all edit `crates/rally-tools/src/tools/subagent.rs` → sequence them, never
parallel.** D is the largest `subagent.rs` change, so it goes last. Its claim tools live in
`crates/rally-tools/src/tools/subagent_control.rs` (created in C), so D can start on that file
while C is still landing its `subagent.rs` hunks — split ownership by file.

**Deliberately dropped from D:** per-agent worktrees, archive/sweep machinery, and
`refs/…/archive` retention. A task worktree is one long-lived branch the Lead merges once, so it
needs none of that. If per-agent isolation is ever wanted, it is an additive `workspace: "agent"`
value — not a rewrite.

---

## 7. Non-goals (deliberately out of scope)

- **Reusing `session.forked` for subagents** (see §2, the trap).
- **Sibling-to-sibling messaging** — authority surface, and every published loop-engineering
  source says the same thing: results cross the boundary, context does not (§1, "Why the agents
  do not chat"). Substitutes: completion notices, claims, and `.rally/team.md`.
- **A second loop engine** — `/goal` is the loop (decision 11). No scheduler, no watcher, no
  new state machine for teams.
- **Cross-process / remote team members** — dsh does not have it either; it needs the relay story
  to be designed first.
- **Auto-merge of child branches** — contradicts `AGENTS.md`; the human decides.
- **A plugin/backend registry for subagents.** dsh needs one at seven backends; rally has two
  in-process impls. A trait and a match are enough until an external backend actually exists
  (§Phase A step 5).
- **A worktree per agent** — the unit of isolation is the task, not the agent (§Phase D).
  Per-agent trees break the conversation (two agents describing "the same" file), cost a
  cold `target/` each (2.3 GB measured), and produce one merge per agent.
- **Codex / Claude Code as subagent *backends*** — rally already dispatches any provider's *model*
  as a subagent (`subagent.rs` `model: "providerID/modelID"`), which is ~90% of the value at ~5%
  of the surface.
- **YAML profile/patch config layering** — a dsh need created by 101 config rows; rally ships one
  binary.

---

## 8. Open questions (resolve before the phase that needs them)

1. **Fork boundary for a child that *is* a child.** A's snapshot ends at the parent's last
   completed turn. Should a `context: "fork"` child also inherit the parent's **system prompt and
   tool list**, or only the messages? (Recommendation: messages only — a child keeps a fresh tool
   scope, as dsh does.)
2. **Name lifetime.** If a child is removed and another spawned with the same name, is the old
   `send_message` target dead or does it resolve to the new one? (Recommendation: dead; names are
   never recycled within a tree.)
3. **Where the ceiling is counted.** Per tree root, or per location? (Recommendation: per tree
   root — that is what the deadlock argument requires.)
4. **`wait_agent` timeout ceiling.** 1 hour like dsh, or shorter because a rally turn is usually
   shorter? (Recommendation: 1 hour, matching dsh, since the caller controls the value.)
5. **Claim enforcement default.** Warn (`false`) or reject (`true`)? (Recommendation: warn.
   A hard failure in the middle of a legitimate rewrite is worse than a message the model reads.)
6. **Claim lifetime.** Default TTL 10 min with renewal on each edit, or a single non-renewed TTL?
   (Recommendation: renew on edit — a long refactor is normal, a crashed child is not.)
7. **Who may claim.** Only the writer, or any child in the task? (Recommendation: any child —
   claims are communication; enforcement is the option that restricts.)
8. **Board persistence without tool results.** Only matters if Phase E is built; resolve then.
9. **Who allocates a model, and how.** *(Resolved by Phase F2 and decision 13: the Lead chooses,
   the ladder is a hint, `experimental.subagent_models` is the bound, and no cost router is built.)*
   The original question: the Lead needs to choose per child (a cheap model for a
   mechanical edit, a strong one for the verifier), but `subagent`'s schema tells the model to
   **never** choose one, and there is no allowlist: `resolve_model` (`subagent.rs:71`) only checks
   that the model exists in the catalog and is a chat model. Three parts, one small phase:
   (a) replace the "NEVER" text with guidance for team staffing; (b) an
   `experimental.subagent_models` allowlist of globs (empty = any, i.e. today's behaviour), with a
   typed `MODEL_ROUTE_NOT_ALLOWED` naming the allowed set, the way dsh does; (c) let the Lead
   weigh price — the `models` tool already returns `cost` per million tokens
   (`opencode_models.json`), so this may only need the spawn brief to say so. Do **not** build a
   cost-optimising router: the Lead chooses, the allowlist bounds it, the human reads the bill.

### 8a. What the built code already answers

Written after F and D landed, by reading the implementation rather than deciding in the abstract.
Each answer matches what ships today, so this section is a record, not a wish list. Where the
recommendation above and the code differ, the code is what a reader should trust — and the difference
is called out.

1. **Fork boundary — messages only.** `subagent_backend::transcript` keeps user text and assistant
   text parts from **completed** turns only (reasoning and tool parts are the parent's private
   working, and a turn still in flight is dropped). The child keeps its own system prompt and its
   own tool scope; `fork` never carries the parent's system prompt. This matches the recommendation.
2. **Name lifetime — never recycled.** `unique_name` derives a slug from the description and takes
   the first free suffix from `-2` to `-99`, then refuses with a message telling the model to pass a
   different name. A removed child's name is not reused within the task, so a stale `send_message`
   target is dead rather than silently reaching a different agent.
3. **Where the ceiling is counted — per tree root.** `active` is counted from `root_session(...)`,
   the same root the claims use, so `experimental.subagent_max_active` bounds the whole tree and not
   one location. A follow-up to an existing child is not counted again; refusing it at the cap would
   strand a team already running.
4. **`wait_agent` ceiling — 1 hour, default 60s.** `TIMEOUT_MIN_MS` 10s, `TIMEOUT_DEFAULT_MS` 60s,
   `TIMEOUT_MAX_MS` 3_600_000, clamped rather than rejected. Matches the recommendation.
5. **Claim enforcement default — warn.** `experimental.subagent_claim_enforce` defaults to off; when
   it is on, `write` / `edit` / `patch` refuse a path another subagent holds. The refusal message
   names the owner and the expiry, so the model can talk to it instead of retrying.
6. **Claim lifetime — single TTL, no renewal on edit, default 10 min.** This is the one place the
   code does **not** follow the recommendation: `subagent_claim_ttl_ms` defaults to `600000` and a
   claim is not renewed when the owner edits. A child working longer than the TTL loses the claim and
   has to publish it again. That is safe (a stale claim is worse than a lapsed one) but it is not what
   this document proposed; changing it is a small, separate piece of work.
7. **Who may claim — any child in the task.** The tool takes the path and the caller's session; it
   does not require the caller to be the one that will write. Claims are communication; enforcement
   is the option that restricts.
8. **Board persistence without tool results — not applicable.** Phase E (the CAS board) was never
   built, deliberately: `.rally/team.md` already carries the committed plan, and the timeline is
   observed from events. Nothing needs a board.

