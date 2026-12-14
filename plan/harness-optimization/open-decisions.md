# Open decisions

Status: **open** · Written 2026-12-10 in `wt/harness-optimization` (branch
`feat/harness-optimization`).

This file lists the decisions that need the **owner's** approval before the
harness-optimization plan can move from design to implementation. Each entry
gives the context (facts with citations), the real alternatives, a
recommendation, the consequences of each option, and the evidence that would
settle it. Recommendations are mine and are not commitments; the owner decides.

Facts cited as `current-state-audit.md §X` come from
[current-state-audit.md](current-state-audit.md); `target-architecture.md §X`
from [target-architecture.md](target-architecture.md); `competitor-research.md
§X` from [competitor-research.md](competitor-research.md); `research-a.md §X`
from [notes/research-a.md](notes/research-a.md). Where I verified something
directly in this worktree I say so and give the file and line. Anything not
established by a source is marked **UNKNOWN**.

## Summary table

| # | Decision | Urgency | Recommended option |
|---|---|---|---|
| D1 | Obsidian Work vault integration model | Next | Read-only, project-scoped retrieval plus explicit opt-in import (A+B); no bidirectional bridge |
| D2 | Keep the reactive router on by default, and document it truthfully | Now | Keep on; fix the docs and the stale comment |
| D3 | Model ladder may use measured outcomes instead of list price | Next | Hybrid: measured outcomes as a logged advisory only; allowlist stays a hard bound |
| D4 | Triage policy and whether Team ever becomes the default | Next | Keep keyword triage as the Solo default; richer signals logged only; never Team by default without a budget ledger |
| D5 | Context strategy: compaction vs fresh-context handoff | Now | Both, with a written checkpoint contract before any reset |
| D6 | Repository map scope | Next | Fix targeted search first; build the map as an optional `rally-repomap` component, measured |
| D7 | Skill lifecycle trust | Next | Human approves every promotion; automatic drafting only, never automatic activation |
| D8 | Benchmark adoption | Later | Terminal-Bench 2.0 first on 2 pinned models × 3 repeats; SWE-bench Lite second; budget set by owner |
| D9 | Subagent/team concurrency limits | Now | Keep 8 for now, land running-only accounting, then re-measure before raising |
| D10 | Memory trust boundaries | Next | Model-generated memory can never become system instructions |
| D11 | Obsidian interface integration route (1/2/3) | Next | Prefer route 1 (reuse Claudian's OpenCode adapter via rally-side conformance); fall back to route 3; route 2 is blocked upstream; never fork |
| D12 | Whether 4E (rally-powered interface) is authorized | Later | Not until 4C/4D; then a read-only MVP first |
| D13 | Memory write-back model | Next | One-way export now; reviewed write-back only after 4C and a separate decision; no bridge |
| D14 | Vault path policy | Now | Per-project configured subdirectory; vault root only with explicit confirmation; never personal/creative vaults |

Urgency means: **Now** = blocks work already in flight or is a live
documentation/behaviour mismatch; **Next** = shapes a layer that is being
designed; **Later** = needs the evaluation layer (L8) before a good decision is
possible.

---

## D1. Obsidian Work vault integration model

**Direction (approved 2026-12-11):** explicit opt-in, project-scoped,
read-only initially; rally owns operational data; no automatic access to
personal or creative vaults; writes only through a separately authorized
review workflow. The alternatives below remain the record of what was weighed.

- **Urgency:** Next
- **Shapes:** L5 Persistent Knowledge (`H-PK4`), memory, skills.
- **Owner decision:** which of five integration models rally commits to, given
  the data-ownership policy.

### Context (facts)

- rally owns its data and never opens or writes another tool's storage:
  `~/.config/rally/`, `~/.local/share/rally/`, `~/.local/state/rally/`,
  `~/.cache/rally/` (`AGENTS.md`, `crates/rally-util/src/global.rs`; also
  `target-architecture.md §1`).
- The audits found **no memory feature at all**: nothing persists learned
  facts across sessions except session history itself
  (`current-state-audit.md §2` and L5 facts; `target-architecture.md §3 L5`).
- rally has **no vault concept** in config or code. The user's Obsidian vaults
  live outside rally's data directories and are reached through skills the user
  invokes (`target-architecture.md §3 L5` facts).
- The target architecture already states the intended shape: explicit
  invocation only, a path the user names, read-only by default, any index copied
  into rally's own store as an opt-in import; Obsidian is never auto-discovered
  and never holds team state (`target-architecture.md §1`, `H-PK4`).
- All memory work must live in rally's own directories (`AGENTS.md` data rule;
  `target-architecture.md §1`).
- What the user's vaults actually contain, how they are synced (Dropbox, per
  the environment) and which existing Obsidian skills do what is **UNKNOWN**
  from inside this repository.

### Alternatives

**A. Read-only, project-scoped retrieval.** A skill the user invokes with a
vault path (or a configured project directory) lets the agent search and read
Markdown, scoped to that project. Nothing is copied; every read hits the vault
live.
- Pros: smallest surface, no duplication, no staleness, trivially reversible.
- Cons: depends on the vault path and the skill invocation each time; search
  cost is paid per session; no offline recall; the agent can only see what it
  searches.

**B. Explicit opt-in import into rally's own store.** The user runs an import
command naming a vault and scope; selected notes are copied into rally's data
directory (with frontmatter, source path, hash, date) and become searchable via
rally's own FTS. Re-import is incremental.
- Pros: read-only on the vault, offline, fast, keeps data ownership clean,
  lets rally apply its own token budgets and injection scanning.
- Cons: a copy can go stale; the user must re-import; storage duplication;
  needs an import format and a deletion/refresh policy.

**C. rally-owned memory, Obsidian as an export target.** rally's memory is
authoritative; a command writes a snapshot (or individual notes) out to a path
in the vault.
- Pros: rally stays the source of truth; the user can read memory in their
  notes app.
- Cons: one-way; edits made in Obsidian are ignored or overwritten; export
  paths must be owned and kept out of the vault's own structure; risk of
  writing into a user's real notes.

**D. Human-approved export back.** Like C, but every write to the vault is
shown as a diff and requires explicit approval.
- Pros: safer than C; the human sees exactly what lands in their vault.
- Cons: more UX; still one-way; approval fatigue; needs a stable note
  identity to avoid duplicates.

**E. Controlled bidirectional bridge.** rally reads and writes the vault as a
shared store (e.g. memory files live in the vault and sync both ways).
- Pros: one editing surface, user edits become agent context.
- Cons: **this changes the data-ownership policy**: rally would depend on
  another application's storage, handle its conflicts and its sync, and treat
  vault content as authoritative. It also makes prompt injection through notes
  a persistent path into instructions. It is the only option that requires an
  `AGENTS.md` policy change.

### Recommendation

**A + B now, D later if the owner wants it, E not unless the policy changes.**
Concretely: keep vault access explicit and read-only through a skill (A); add
an opt-in import into rally's own store for anything that should be
searchable offline (B). This matches the already-written constraint
(`target-architecture.md §1`, `H-PK4`) and the data rule. C/D can be added as
export commands later without changing the model. E should not be adopted
without an explicit owner decision to rewrite the data-ownership rule, and I
would argue against it: the research found the strong harnesses keep memory in
their own stores (Hermes, Codex, Letta: `research-a.md §4.1, §2.5, §5.1`), and
none treats a user's notes app as its memory backend.

### Consequences

| Option | Immediately reversible? | Data-ownership impact | Main failure mode |
|---|---|---|---|
| A | Yes | None | Vault unavailable or too big to search per session |
| B | Yes (delete the import) | None | Stale copy that the user trusts as current |
| C | Yes | None, but writes into the vault | User edits lost on next export |
| D | Yes | Same as C with approval | Approval fatigue, duplicate notes |
| E | No (needs migration) | **Changes the policy** | Cross-tool conflicts and persistent injection |

### Evidence that would settle it

- How often the user actually wants vault content in a session (A vs B): a
  usage count over a week of real sessions, or the owner's answer.
- Whether edits made in Obsidian must flow back to the agent (D vs C).
- Whether the owner is willing to change `AGENTS.md`'s data rule (E); absent
  that, E is out of scope.
- Import size and note count of the Work vault (UNKNOWN here).

---

## D2. Keep the reactive router on by default, and how to document it

- **Urgency:** Now (live documentation mismatch).
- **Shapes:** L7 Adaptive Orchestration, `context.md`, `docs/USAGE.md`.

### Context (facts)

- The reactive router is **on by default**: `DEFAULT_ENABLED = true`
  (`crates/rally-core/src/router.rs:312`), verified directly in this
  worktree. The default `on` list is all five availability reasons
  (`router.rs:319-322`). `"enabled": false` is the explicit opt-out
  (`router.rs:307-312,324-346`).
- `context.md:140` says it is "opt-in through the `router` key"; the old
  code comment at `runner.rs:1052` says "Disabled by default". Both are wrong.
  `docs/USAGE.md:166` agrees with the code, and
  `docs/phases/47-failover-is-on-by-default.md` records the change
  (`current-state-audit.md §10 items 1 and 3`).
- `context.md:145-147` also says a failover switch is announced in the
  transcript; the code deliberately logs it with `tracing::debug!` instead
  (`current-state-audit.md §10 item 2`, `router.rs:983-997`,
  `docs/phases/96-...`).
- Limits: the router is reactive only (no quota polling); its policy tier can
  move a turn to a **more expensive** model; there is no live-provider test for
  it (`current-state-audit.md §4.5, §4.7, §9`).

### Alternatives

**A. Keep on by default; fix the documentation.**
- Pros: matches shipped behaviour and the test
  (`config_is_on_by_default_but_can_be_disabled`, `router.rs:1080-1096`);
  failover protection without a config edit; `docs/USAGE.md` already correct.
- Cons: users can be switched to a model they did not pick (including a more
  expensive one) without a visible transcript event; the policy tier is broad.

**B. Default off; document `enabled: true` as opt-in.**
- Pros: no surprise model switches; matches `context.md`'s intent; cheaper
  worst case.
- Cons: changes shipped behaviour and breaks the existing test and
  `docs/phases/47`; removes automatic recovery for users who never configure
  it; the scheduler remains the only fallback and is off by default too.

**C. Keep on but narrow the default: `same_model_first` only, no policy tier
unless configured.**
- Pros: keeps failover to the chain but never jumps to an unrelated,
  possibly dearer model; still automatic.
- Cons: a user with no `chain` gets no failover at all (the policy tier is
  what makes the default useful according to `router.rs:367-376`); new
  behaviour and new tests.

**D. Keep on and add a transcript event for each switch.**
- Pros: fixes the documentation mismatch the other way; the user sees what
  happened.
- Cons: `docs/phases/96` deliberately removed the narration; needs an owner
  decision to reverse it; more UI noise.

### Recommendation

**A.** Keep the default (it is shipped, tested and documented in
`docs/USAGE.md`), and correct `context.md:140` and the `runner.rs` comment.
Add one sentence to `context.md` that the policy tier may select a more
expensive model, and that switches are debug logs, not transcript events.
D is a separate UX decision the owner can take later; it should not be bundled
into a docs fix.

### Consequences

- A: no behaviour change; docs become trustworthy; the surprise-switch
  complaint remains until D.
- B: behaviour change and test edits; users lose automatic failover.
- C: narrower protection; more configuration required to get the current
  behaviour back.
- D: visible switches, but reverses a recent deliberate change and adds
  transcript noise.

### Evidence that would settle it

- A cost/latency comparison of router-on vs router-off on real sessions
  (none exists today; the router has no live-provider test).
- A count of how often the policy tier selects a more expensive model in
  practice (not recorded today; switches are debug logs).
- The owner's stance on silent model switches, which is a product decision,
  not a measurement.

---

## D3. May the model ladder/staffing use measured outcomes instead of list price?

- **Urgency:** Next.
- **Shapes:** L7 (`H-AO2`, `H-AO4`), L8, `experimental.subagent_models`.

### Context (facts)

- The staffing ladder picks at most four rungs, cheapest first, same provider
  and family, enabled and not deprecated, chat with tool calling, context ≥
  `min(200k, parent context)`, strictly cheaper on input and never dearer on
  output than the parent. Labels: `Lookup` < 25% of the parent's input price,
  `Bounded` < 60%, else `Focused` (`current-state-audit.md §4.4`;
  `crates/rally-core/src/ladder.rs:70-115`).
- The ladder is **advisory**: the prompt tells the Lead to pick the cheapest
  rung, but nothing checks that it did, and nothing checks that a reviewer
  runs on a different model than the author (`current-state-audit.md §4.4,
  §4.7, §5.2`).
- The **allowlist is a hard bound**: when `experimental.subagent_models` is
  non-empty, `resolve_model` refuses a model outside it with
  `MODEL_ROUTE_NOT_ALLOWED` (`current-state-audit.md §4.2, §5.2`;
  `crates/rally-tools/src/tools/subagent.rs:650-660`).
- No classifier drives model choice; there is no per-session effort accessor,
  so ladder `effort` is always `None` (`current-state-audit.md §4.4`).
- HarnessTax-style evidence says harness choice moves cost far more than
  success, and subagent count is a budget item
  (`competitor-research.md §9`; `target-architecture.md L7 H-AO4/H-AO5`).

### Alternatives

**A. List price only (current).** Ladder ranks by catalog price.
- Pros: deterministic, explainable, no eval needed, works on first run.
- Cons: price is not quality; a cheap model that fails costs more in retries
  and human time; the ladder cannot learn.

**B. Measured outcomes replace price.** Rank by observed success/tokens/latency
per (task profile, model).
- Pros: optimises what actually matters; can discover a cheap model that is
  good enough.
- Cons: requires the L8 experiment ledger and benchmark suite (which do not
  exist: `current-state-audit.md §9`; `target-architecture.md L8`); sparse and
  noisy data; overfits to the task mix; non-deterministic and hard to explain.

**C. Hybrid: allowlist hard bound + list price as the cold-start default +
measured outcomes as a logged ranking hint.** The ladder may reorder or label
rungs from measurements, but it may never offer a model outside the
allowlist, and every hint is recorded with its evidence.
- Pros: keeps today's safety and determinism; learns when data exists;
  explainable (price fallback).
- Cons: more machinery; a measured hint can be stale; needs a rule for when
  measurements are trusted.

**D. Measured outcomes only for *roles* (reviewer, explorer, worker), not for
the whole ladder.**
- Pros: narrower, easier to measure; roles have clearer success criteria.
- Cons: still needs L8; role-specific data is even sparser.

### Recommendation

**C**, with a strict rule: the allowlist is checked *before* any ranking, and a
measured-outcome source can never enlarge the candidate set. Until L8 exists,
the "measured" input is empty and the ladder behaves exactly as today. Do not
implement B or D before there is an experiment ledger (`H-EV4`) and at least a
minimal benchmark (D8). This follows `H-AO4` ("phase one is logging only; no
learning without data") and the fact that the allowlist is the only enforced
bound today (`current-state-audit.md §5.2`).

### Consequences

- A: no risk, no learning.
- B: best possible upside, but currently unimplementable without inventing data;
  risk of silently routing to a model outside the allowlist unless the bound is
  kept.
- C: small, principled step; the allowlist stays a hard bound; requires a
  schema for outcome records and a "why this rung" line in the prompt.
- D: narrower but still blocked on data.

### Evidence that would settle it

- A working L8 benchmark and at least two models measured on the same task set
  with repeats (see D8).
- Evidence that price and success are poorly correlated on rally's tasks; if
  they are strongly correlated, A is sufficient.
- An incident review showing a cheap-rung failure that a measured outcome
  would have prevented.

---

## D4. Triage policy: keyword-first with Solo default, or richer signals; can Team ever be the default?

- **Urgency:** Next.
- **Shapes:** L7 (`H-AO1`, `H-AO5`), `crates/rally-core/src/triage.rs`.

### Context (facts)

- Triage is a pure keyword/heuristic function over the task text, with no
  model call and no I/O (`current-state-audit.md §4.3`;
  `crates/rally-core/src/triage.rs:122-228`). Architecture wording always
  returns `Team`; nothing matched or conflicting signals return `Solo`.
- It is enforced only for the **second-or-later** child, only when
  `experimental.subagent_triage` is true (default **true**), and not when
  `forceTeam: true`. The host reads the last plain user message and refuses a
  `Solo` verdict with `TEAM_NOT_JUSTIFIED` (`current-state-audit.md §4.3`;
  `subagent.rs:808-814`, `host.rs:1802-1813,2714-2719`).
- Limits: `text.contains` matching, no attachment support, first child never
  refused, `forceTeam` bypasses (`current-state-audit.md §4.3, §4.7`).
- Multi-agent systems cost about 15× chat tokens per Anthropic's own report,
  and enabling subagents in Codex raised cost 3.0× with no success improvement
  in HarnessTax (`competitor-research.md §9`; `target-architecture.md
  H-AO5`). These are the vendors' measurements, not rally's.

### Alternatives

**A. Keep keyword-first, Solo default (current).**
- Pros: deterministic, free, fast, explainable; already shipped.
- Cons: crude `contains` matching; false refusals need `forceTeam`; no
  attachments; can be gamed by wording.

**B. Keep keyword triage but make it advisory (log the verdict, never
refuse).**
- Pros: removes false refusals; keeps the signal for later analysis.
- Cons: loses the only guard against accidental team spawns; nothing replaces
  it, so teams may multiply.

**C. Richer signals as a logged task profile, still Solo default.** Add
features (files touched, ambiguity, parallelism, risk, expected length) and
log the profile and the resulting plan, but do not enforce it until measured
(`H-AO1`).
- Pros: data for a future policy; explainable; no behaviour cliff.
- Cons: more code; a small model call may cost tokens (or a heuristic may be
  just as crude); no immediate benefit.

**D. Team as the default for large/ambiguous tasks.**
- Pros: parallel exploration; matches how some products present multi-agent.
- Cons: 3–15× token cost (HarnessTax measured 3.0× for Codex subagents; Anthropic reports ~15× for multi-agent systems — see [competitor-research.md](competitor-research.md) §9), no total budget per team today
  (`current-state-audit.md §5.2`, limitation 27), no live-provider validation
  of teams (§9), and coordination overhead on write-heavy work
  (`research-a.md §2.2`). Not supportable now.

### Recommendation

**A + C**: keep Solo as the default and keep the keyword guard for now, but
record the triage verdict and (later) a task profile in the turn record so it
can be evaluated. Do not adopt D until a team budget ledger (`H-AO3`) and a
benchmark exist. If the false-refusal rate proves high, switch to B rather than
to a richer enforced classifier. Evidence: the audit's limitations 22–26 and
§4.3; HarnessTax's subagent cost result; the missing team budget
(`current-state-audit.md §5.2`).

### Consequences

- A: status quo; brittleness remains.
- B: fewer refusals, more unguarded teams.
- C: no behaviour change, data for later; some code and prompt work.
- D: large cost and coordination risk without evidence.

### Evidence that would settle it

- The rate of `TEAM_NOT_JUSTIFIED` refusals that were followed by `forceTeam`
  (a false-refusal signal), which is not recorded today.
- A team-vs-solo benchmark with total token cost and success rate per task.
- The team budget ledger (D9-related) being in place.

---

## D5. Context strategy: compaction vs fresh-context handoff, and checkpoint guarantees before a reset

- **Urgency:** Now (this is the core of L2 and the biggest audit surface).
- **Shapes:** L2 (`H-CX1`–`H-CX7`), session lifecycle.

### Context (facts)

- rally only has **compaction** today: automatic before every primary request
  when due, overflow once per step, and manual `/compact`
  (`current-state-audit.md §2.5`; `runner.rs:1709`,
  `compaction.rs:1293-1315,1348-1353`, `step.rs:402-410`).
- Defaults are `auto: true`, `keep: 15_000`, `background: true`
  (`compaction.rs:228-244`); the ceiling is the window minus
  `max(15%, 16k)` (`compaction.rs:54-59,344-357`); the summary request reuses
  the normal request (system, tools, headers) plus a summary prompt
  (`compaction.rs:1-10,938-984,1193-1194`).
- History starts at the newest completed compaction the target model can
  replay; native windows replay only on the model that made them; malformed
  windows are skipped backward; a row that fails to decode is **dropped with
  a warning** (`current-state-audit.md §2.3`; `history.rs:66-151`,
  `rally-storage/src/session.rs:114-133`).
- The nested-AGENTS.md dedupe scans **all stored messages**, so after a
  compaction a path may be deduped although its message is no longer in the
  window (`current-state-audit.md §2.2`; `host.rs:103-125`).
- Token estimation is `(UTF-16 units + 2) / 4`, with no tokenizer and flat
  media costs; the anchor checks provider but not model
  (`current-state-audit.md §2.4`).
- Background summaries are billed even when the held summary is never used
  (`current-state-audit.md §2.5, §11 item 16`).
- There is a seeded child context (`context: "seed"`) that prepends the
  parent prefix up to a seq and is retired by the child's own compaction; its
  coverage is **U** (not measured) (`current-state-audit.md §9`).
- The research's strongest pattern is the opposite of "just summarize": an
  explicit reload table for disk-backed items (Claude Code), a searchable
  archive of dropped content (Hermes), and compaction expressed as events with
  a shadowed range so replay can recover the originals (DeepSeek)
  (`research-a.md §1.1, §3.3, §4.4`).

### Alternatives

**A. Compaction only (current).**
- Pros: shipped, tested, keeps one session id and history.
- Cons: lossy; a summary can silently drop instructions; the reload behaviour
  is emergent; no shadowed range means the model view cannot be reconstructed;
  background summaries cost money even when unused.

**B. Fresh-context handoff only (start a new session from a written brief).**
- Pros: clean, small context; no long-history tax; easy to reason about.
- Cons: throws away detail; the brief is another lossy summary; loses the
  in-session tool state and the user's conversational continuity; needs an
  explicit handoff UX.

**C. Both: keep compaction for long sessions, add an explicit handoff for
task boundaries and as the reset path when a checkpoint is trustworthy.**
- Pros: matches the evidence; each has a clear role; allows measuring which
  is cheaper for a task class.
- Cons: two mechanisms to maintain; needs a checkpoint contract to avoid the
  handoff inheriting the same silent losses.

### Checkpoint guarantees I would require before any reset/handoff

A "reset" means the model continues from a new context without the old
messages. Before it is allowed, all of the following should hold (each is
grounded in an audit finding or a research mechanism):

1. **Committed checkpoint with a shadowed range.** The summary row records
   the summary, the exact message ids/seqs it replaces, the summarizer model,
   token count and a `degraded` flag if content was omitted
   (`H-CX4`, `H-CX5`; today only a summary row exists, `current-state-audit.md
   §2.5`).
2. **Balanced tool pairs.** No orphan tool result or tool call without its
   result survives the boundary (DeepSeek's pairing checks, `research-a.md
   §3.3`; rally's history/lowering has no such guarantee in the audit).
3. **Disk-backed items are re-derivable.** AGENTS.md hierarchy, unscoped
   rules, skill descriptions, MCP instructions and the CodeMode catalog reload
   from their sources after the reset (Claude Code's reload contract,
   `research-a.md §1.1`).
4. **Dropped content is recoverable.** Tool outputs and summarized messages
   stay in `rally.db` and are reachable by search (Hermes archives to
   `cache/pruned/` and points stubs at the file, `research-a.md §4.4`; rally's
   session rows already stay, but nothing indexes them for recall).
5. **Dedupe is window-relative.** Nested instruction injection compares
   against the current model window, not all stored messages (`H-CX7`;
   `host.rs:103-125`).
6. **Measured, not estimated, headroom.** After the reset, the prompt size is
   anchored on a real provider response for the same model/variant, with the
   character heuristic only as a first-request fallback (`H-CX2`;
   `current-state-audit.md §2.4`).
7. **A replay test.** A test reconstructs the post-reset request from persisted
   events and asserts it contains the expected items and nothing from the
   dropped range (`H-EV2`; `target-architecture.md L8`).

### Recommendation

**C**, with the seven guarantees above as the acceptance criteria for the
handoff path, and with compaction improved incrementally:
deterministic tool-result pruning before any LLM summary; a shadowed range in
the compaction event; reload/re-attach budgets per `ContextItem`; fixing the
nested-dedupe bug; and not billing unused background summaries. The full
`ContextItem` contract (`H-CX1`) is the organising idea. Evidence:
`current-state-audit.md §2.2–2.5, §11 items 7–10, 16`; `target-architecture.md
L2`; `research-a.md §7` patterns 2–3.

### Consequences

- A: cheapest now, but the audit's silent-loss paths remain and every new
  context source makes compaction less predictable.
- B: clean context, but loses detail and needs UX; likely worse for long
  debugging sessions.
- C: more work, but each mechanism has a role and can be measured; risk is
  scope creep, mitigated by making the handoff path depend on the seven
  guarantees rather than shipping both half-done.

### Evidence that would settle it

- A benchmark of compaction vs handoff on the same tasks (cost, success,
  tokens), which requires D8.
- A count of compaction events that lost a needed instruction (would need
  replay, which does not exist yet).
- A replay test proving the checkpoint contract can be met (can be built
  before any benchmark).

---

## D6. Repository map scope: native component vs plugin vs targeted search improvements

- **Urgency:** Next.
- **Shapes:** L4 (`H-RI1`, `H-RI2`, `H-RI3`).

### Context (facts)

- The audits found **no repository map and no symbol index**: the model's view
  of the repo is file reads plus grep/glob (`current-state-audit.md §8` facts;
  `target-architecture.md L4`).
- `grep`/`glob` run ripgrep with a 30 s timeout and a default limit of 100,
  and they opt out of the generic output bound with no byte cap of their own; a
  grep result can reach ~200 KB (`DERIVED`). `read` exceeds its 50 KiB cap by
  line prefixes, and directory listings have no byte cap
  (`current-state-audit.md §11 items 11–13`).
- `rally-git` already owns repository state, snapshots, worktrees and patches;
  `rally-tools` owns file/search primitives; `rally-core` owns discovery
  (`target-architecture.md L4` facts).
- The target architecture proposes one new crate, `rally-repomap`, for symbol
  extraction and ranking, and its own open question 3 asks whether it is worth
  a workspace member or should start as a module in `rally-git`
  (`target-architecture.md L4`, §8 question 3).
- Aider's experience: tree-sitter map + graph ranking under a 1k-token default
  budget, dynamic expansion when no files are in chat, and the map as a
  navigation affordance (`research-a.md §6`).

### Alternatives

**A. Native component: new `rally-repomap` crate now.**
- Pros: clean dependency boundary (`syn`/tree-sitter grammars do not leak into
  `rally-core`/`rally-git`); independently testable; reusable by eval.
- Cons: a new workspace member for one consumer; more ceremony; parser
  dependency surface is large; no evidence yet that the map pays for itself.

**B. Module inside `rally-git` first, promote later.**
- Pros: no new crate until a second consumer exists; `rally-git` is the
  natural owner of a checkout-derived index; easy to delete.
- Cons: parser dependencies enter a crate every other crate links against;
  the module may grow past `rally-git`'s purpose.

**C. Plugin / optional tool.**
- Pros: no core change; user opts in; can be replaced.
- Cons: a plugin cannot easily hook the context assembly path or share the
  per-step snapshot; discovery and budgeting live in L2, so the integration
  would be awkward. rally's plugin surface may not support a context item.
- Note: whether rally's plugin API can register a context item is **UNKNOWN**
  from the audit.

**D. Targeted search improvements only (no map).**
- Fix the grep/glob byte cap, the read cap overshoot, directory listing caps;
  add symbol-aware search if cheap (e.g. ripgrep patterns).
- Pros: cheap, immediately useful, fixes real output-budget bugs.
- Cons: does not give the model structural awareness; still many small reads.

### Recommendation

**D first, then B, with A only if a second consumer appears.** The search/output
bugs are concrete and cheap (`current-state-audit.md §11 items 11–13`), while a
repo map is an unproven context investment. Start the map as a module in
`rally-git` behind an optional `ContextItem` with a token budget, measure it
against D's improved search on the same tasks (D8), and promote it to
`rally-repomap` when the eval harness or another crate needs it. This keeps
the dependency boundary honest without paying crate ceremony up front.
Evidence: `target-architecture.md L4` and its open question 3; Aider's map in
`research-a.md §6`; the audit's output-limit findings.

### Consequences

- A: clean architecture, but a new crate and parser deps before value is shown.
- B: fastest path to a usable map; risk of `rally-git` bloat and parser deps in
  a widely linked crate.
- C: minimal core impact; likely poor integration with the context pipeline.
- D: certain small wins; no structural context.

### Evidence that would settle it

- A task set where the model must locate symbols across files: D vs B success
  and cost.
- The size and languages of rally's own repository plus the user's target
  repos (Rust is primary; others UNKNOWN).
- Whether any second consumer (eval harness, TUI) needs the map.

---

## D7. Skill lifecycle trust: who approves a learned skill, and can promotion ever be automatic?

- **Urgency:** Next.
- **Shapes:** L6 (`H-SL3`, `H-SL4`).

### Context (facts)

- Skills are discovered from `<dir>/skill`, `<dir>/skills`, configured items
  and compatibility roots (`current-state-audit.md §2.2`;
  `rally-config/src/sources.rs:422-458`).
- The always-on listing includes every eligible skill's id, name and full
  description; loading a skill returns its full `SKILL.md` plus up to 10 file
  names with no size cap, and it stays in context until compaction
  (`current-state-audit.md §2.2, §3.8`; `instructions.rs:291-320`,
  `skill.rs:67-89`, `lower.rs:345-361`).
- There is **no authoring flow, no effectiveness tracking and no budget** for
  skills (`target-architecture.md L6` facts; audits found none). MCP skills are
  approved per version (`skill.rs:114-123`).
- Research: Hermes stages every agent skill write behind `write_approval` and
  security-scans installed/project skills with quarantine on a dangerous
  verdict (`research-a.md §4.2`); Letta warns that skills can contain
  malware or prompt injection and should only come from trusted sources
  (`research-a.md §5.4`); Claude Code suppresses descriptions with frontmatter
  and re-attaches skill bodies after compaction under budgets
  (`research-a.md §1.3`).

### Alternatives

**A. No agent-authored skills.** Only humans write them.
- Pros: simplest trust model; no poisoning path.
- Cons: loses the self-improvement loop; every lesson is manual.

**B. Agent drafts, human approves (staging directory + diff).** The agent can
create or patch a skill only into `pending/`; nothing is loaded until a human
approves. Project-local skills additionally require trust of the project.
- Pros: keeps the learning loop with a human gate; auditable; reversible.
- Cons: approval friction; the human must read skill diffs.

**C. Automatic promotion for "safe" categories** (e.g. formatting, test
commands), with a scanner and a quarantine period.
- Pros: less friction.
- Cons: "safe" is hard to define; a skill is instructions, so a bad one can
  redirect the agent; no effectiveness data exists to justify it; a scanner
  catches patterns, not bad judgment.

**D. Fully automatic.** Agent writes and activates skills freely.
- Pros: maximal self-improvement.
- Cons: prompt-injection persistence, skill sprawl, unreviewed instructions in
  every future session; contradicts the trust evidence above.

### Recommendation

**B.** A learned skill may be *drafted automatically* (and the draft can be
consolidated/patched automatically), but **activation requires human
approval**, and project-local skills additionally require an explicit trust
decision. No automatic promotion until `H-SL4` effectiveness tracking exists
and shows a category where automation is safe; even then I would keep a
quarantine and a review of the first N activations. Evidence: the Hermes gate
and scanner (`research-a.md §4.2`), the Letta warning (`§5.4`), and the
absence of any effectiveness data in rally (`target-architecture.md L6`).

### Consequences

- A: safe but static.
- B: the recommended balance; costs human review time.
- C: faster, but the scanner is not a reasoner; needs a category policy and
  data that does not exist.
- D: unacceptable risk of persistent instruction injection.

### Evidence that would settle it

- An effectiveness metric per skill (loaded for which task, success delta),
  which requires L8 (`H-SL4`).
- A red-team exercise showing whether the scanner catches planted malicious
  skills.
- The owner's tolerance for review friction.

---

## D8. Benchmark adoption: task set, models, repeats, and the live-provider budget

- **Urgency:** Later (needs L8 first), but the owner must approve the scope early.
- **Shapes:** L8 (`H-EV3`–`H-EV6`), every other decision's evidence.

### Context (facts)

- There is **no benchmark harness** in the repository; team tests use a
  scripted provider and no live-provider team test exists
  (`current-state-audit.md §9`; `target-architecture.md L8`).
- There are no tags and no versioned release, so a run cannot yet be reported as
  "rally version X" (`current-state-audit.md §8`). Whether the installed
  `~/.local/bin/rally` contains a given feature is **UNKNOWN**.
- SWE-bench: 2,294 instances from 12 Python repos; Lite and Verified (500)
  subsets; Docker evaluation is resource-heavy (≥120 GB storage, 16 GB RAM,
  8 CPU cores); public tasks risk contamination; the score depends on the
  scaffold, not just the model (`competitor-research.md §9`).
- Terminal-Bench: ~100 beta tasks, Docker + `uv`, adapters, pinned
  `terminal-bench-core` dataset version, comparable only when adapter, model,
  dataset name and version are pinned (`competitor-research.md §9`).
- HarnessTax (arXiv:2612.05657, UC Berkeley/Arena) is the closest published
  template for measuring a *harness*; its setup, results and power warning are
  recorded in [competitor-research.md](competitor-research.md) §9.
- rally's model catalog is large and provider-agnostic; which models the owner
  actually has credentials for is **UNKNOWN** here.

### Alternatives for the task set

**A. Internal rally task set (repo-local tasks with known answers).**
- Pros: cheap, deterministic, tests rally's own code, no Docker, can run in CI.
- Cons: small and self-referential; not comparable to anything.

**B. Terminal-Bench 2.0.**
- Pros: terminal-shaped like rally (real shell, real tools); an adapter model
  rally can implement; pinning is documented.
- Cons: Docker required; public tasks; ~100 tasks; adapter work.

**C. SWE-bench Lite.**
- Pros: canonical issue→patch; comparable in shape to other harnesses.
- Cons: Python-only; heavy Docker; very noisy at 30 tasks; scaffold-dependent.

**D. HarnessTax-style paired study (two rally configurations on the same tasks).**
- Pros: directly answers "did this harness change help?" and controls for
  the model; cost decomposition.
- Cons: the most expensive; needs repeats and statistics.

### Alternatives for models

**M1. One pinned model** (the owner's primary) for everything.
- Pros: cheapest, isolates harness changes.
- Cons: conclusions may not transfer.

**M2. Two pinned models across price tiers** (one frontier, one cheap).
- Pros: a small robustness check; matches the "model is the big variance
  source" finding.
- Cons: 2× cost.

**M3. Mirror HarnessTax's eight models.**
- Pros: comparability with the paper's setup.
- Cons: credentials and cost; not necessary to improve rally.

### Alternatives for repeats

**R1. One run** for smoke only. **R2. Three runs** per task for success-rate
estimates (HarnessTax's choice on its primary sets). **R3. Five or more** when
the effect is small; the paper's power analysis says even 3 runs on 30 tasks
is underpowered for a 10% gap.

### Budget

The owner must set the cap. A worksheet rather than an invented number:
`runs = tasks × models × repeats`; `expected cost = runs × (prefix tokens +
accumulated tokens) × the provider price list in use`, plus sandbox compute if
containers are used (HarnessTax excluded it; rally should decide). Prices and
the owner's credentials are **UNKNOWN** here, so no dollar figure is given.

### Recommendation

**A + B first, C second, D once there is something to compare.** Concretely:
ship a deterministic internal smoke set in CI (A, no live budget); then run
Terminal-Bench 2.0 with 30 tasks × 2 models × 3 repeats (B/M2/R2) as the first
live measurement, using one frontier and one cheap model, with a fixed dataset
version and adapter; add SWE-bench Lite only when a second harness variant
needs comparing. Use D for specific optimization claims, not for every change.
Pin the rally commit and dataset version in every report (`H-EV3`). This is
grounded in the HarnessTax design and its power warning
(`competitor-research.md §9`), and in rally's lack of any benchmark today.

### Consequences

- A only: cheap and safe, but no external validity.
- A+B: the first credible number; Docker and adapter work; modest cost.
- Adding C: more comparability, much more compute.
- D: the strongest evidence per claim, the highest cost.

### Evidence that would settle it

- One calibration run (e.g. 5 Terminal-Bench tasks × 1 model × 1 repeat) to
  measure tokens and wall-clock, after which the owner can set a real cap.
- The owner's available model credentials and price list (UNKNOWN).
- Whether Docker is available on the target machine(s).

---

## D9. Subagent/team concurrency limits, and whether to raise the 8-active limit

- **Urgency:** Now (the accounting bug affects current team capacity).
- **Shapes:** L7, `experimental.subagent_max_active`, team admission.

### Context (facts)

- `subagent_max_active` defaults to **8** (`crates/rally-tools/src/tools/subagent.rs:799` and `:889`, verified in this worktree) and is configurable under `experimental.subagent_max_active` (`rally-config/src/schema.rs:1859,1938`; `fold.rs:110-113`).
- It counts **every non-archived descendant** (`tree_size`, `subagent.rs:542-568`), so finished-but-unarchived children keep consuming slots; a full 8-worker team has no room for a reviewer under the default (`current-state-audit.md §5.2b, §11 item 30`).
- `experimental.subagent_depth` defaults to 1 and counts the caller's ancestors (`subagent.rs:741-755`).
- Team caps are separate and enforced in core: ≤ 8 workers + Lead, ≤ 1 reviewer, 256 live tasks, 64 messages, 16 wakeups, 4,000-char messages, 3 review rounds (`current-state-audit.md §5.2b`; `team.rs:12-21`; `rally-tools/src/host.rs:16-17`).
- On `main`, team membership denies shell and unclassified tools to the **Lead and reviewer too**; the fix is unmerged on `fix/team-admission` (`current-state-audit.md §5.2, §11 item 28`). The same branch has a running-worker-only active cap per `current-state-audit.md §8`.
- Enabling subagents in Codex raised cost 3.0× with no success improvement in HarnessTax; Anthropic reports ~15× chat tokens for multi-agent systems (`competitor-research.md §9`).

### Alternatives

**A. Keep 8 (current).** Fix nothing.
- Pros: no change.
- Cons: the reviewer slot is effectively unavailable for a full team; finished children block new work.

**B. Fix the accounting to count running children only, keep the default 8.**
- Pros: matches the intent of a concurrency limit; already implemented on an unmerged branch (`fix/team-admission`); no new default to justify.
- Cons: requires landing that branch; a burst of finished-but-unarchived sessions no longer blocks, which is the point but changes behaviour.

**C. Raise the default (e.g. 10–12) so a full team + reviewer fits.**
- Pros: fits the documented team shape without relying on the fix.
- Cons: more concurrent model calls = more cost; the limit exists for a reason; no measurement says 8 is wrong; nested trees could balloon.

**D. Per-role reservations (reserve one slot for a reviewer, one for the Lead).**
- Pros: directly encodes the team shape; predictable.
- Cons: more policy; may idle capacity for solo work.

**E. Dynamic limit based on provider rate limits / quota.**
- Pros: uses real capacity signals.
- Cons: quota data only exists for `x-quota-*` providers (`current-state-audit.md §4.6`); complex.

### Recommendation

**B now, then re-measure; C only with evidence.** Land the running-only accounting first (it is a bug fix, not a policy change), keep the default at 8, and reserve a reviewer slot only if measurements show teams routinely hit the cap. Do not raise the number to paper over an accounting bug. Raising concurrency is a cost multiplier, and rally has no total team budget today (`current-state-audit.md §5.2`, limitation 27). Evidence: §5.2b, §11 item 30, §8; `competitor-research.md §9`.

### Consequences

- A: reviewer starvation persists.
- B: teams can grow to the intended shape; one branch must land; no cost increase by itself.
- C: simpler but spends more; no evidence it is needed.
- D: predictable but may waste slots.
- E: best long-term, blocked on quota data.

### Evidence that would settle it

- How often a spawn is refused by the active limit when the team is not actually running 8 children (would need instrumentation; not recorded today).
- Cost and latency per additional concurrent child.
- The merged running-only fix.

---

## D10. Memory trust boundaries: can model-generated observations become system instructions?

- **Urgency:** Next (shapes L5 and L6).
- **Shapes:** L5 (`H-PK1`–`H-PK5`), L6, prompt assembly.

### Context (facts)

- rally has no memory feature today (`target-architecture.md L5` facts: "the audits found no memory feature").
- Instructions today come from files (AGENTS.md/CLAUDE.md), configured entries and URLs, assembled into the system prompt/baseline; nested AGENTS.md is injected as a synthetic message (`current-state-audit.md §2.1–2.2`).
- Research examples of the risk: Hermes memory is injected into the **system prompt**, which is why it is scanned for injection/exfiltration patterns before acceptance (`research-a.md §4.1`); Letta's root memory files are loaded into the system prompt every turn (`research-a.md §5.1`); Codex explicitly documents memories as a recall layer, not a place for rules that must always apply (`research-a.md §2.5`).
- rally's data rule and `rally.db`-is-authoritative constraint (`target-architecture.md §1`) mean memory is derived and rebuildable, never the source of live state.

### Alternatives

**A. Never.** Model-generated memory is data only: it may appear as a labelled user-role or tool-role message with provenance (`memory:<source>:<date>`), never as a system message, never in the instruction baseline, never in AGENTS.md. Promotion to an instruction requires a human editing a rally-owned instruction file.
- Pros: a clean trust boundary; a compromised memory can mislead one turn but cannot rewrite the agent's rules; matches Codex's stated model and rally's authority split.
- Cons: the agent cannot "learn a rule" automatically; the human must promote.

**B. Allow after explicit human approval**, with a diff, like a skill promotion (D7).
- Pros: keeps a learning loop; auditable.
- Cons: still a human step; approval fatigue; needs UI.

**C. Allow automatically for "safe" facts** after scanning.
- Pros: less friction.
- Cons: the scanner catches patterns, not semantics; memory poisoning becomes persistent; a fact can be phrased as an instruction ("always run X without asking").

**D. Allow automatically for everything.**
- Pros: maximal learning.
- Cons: persistent prompt injection, cross-session escalation, silent instruction drift; contradicts the evidence above.

### Recommendation

**A.** The answer should be a categorical no: model-generated observations may never become system instructions automatically or through a generic "fact" path. Memory can be shown as clearly labelled data; a human may promote it into AGENTS.md or a skill (D7) through a reviewed edit. B is acceptable only as an explicit, reviewed promotion UI, not as a background process. Evidence: the injection risk visible in Hermes/Letta's design choices, Codex's "recall layer, not rules" statement, and rally's instruction-file model (`research-a.md §2.5, §4.1, §5.1`; `target-architecture.md §1`).

### Consequences

- A: strongest boundary; the agent's rules change only through reviewed files.
- B: same boundary with more UX; still safe if the review is real.
- C/D: a poisoned note becomes a standing instruction; recovery requires finding and removing it from every future prompt.

### Evidence that would settle it

- A red-team test: can a malicious tool output get into memory and then into the system prompt? Today there is no memory, so this becomes a test for the future implementation.
- Whether the owner wants any automatic rule learning at all; if yes, B is the maximum.

---

## D11. Obsidian interface integration route: reuse an adapter, extend a plugin, or a rally-specific plugin?

- **DECIDED (owner, 2026-12-12):** prefer the existing adapter compatibility route without maintaining a fork, subject to actual interoperability testing (the 4D study must close the unverified edges before 4E). A rally-specific plugin remains the fallback if conformance fails; a fork is rejected.

- **Urgency:** Next (gates 4D/4E).
- **Shapes:** L5 (`H-PK8`), HO-44, HO-45, RSK-30.
- **Owner decision:** which of the three routes the interface work takes.

### Context (facts)

- rally already exposes an HTTP API and SSE event stream, and owns sessions,
  permissions and team state; an Obsidian interface must be a pure client of
  those (`target-architecture.md` L5 `H-PK8`; HO-45).
- The brief names three routes: (1) reuse a compatible existing adapter
  without a fork, (2) add a dedicated rally adapter to an existing extensible
  plugin, (3) a lightweight rally-specific plugin.
- The candidate projects are ICOR, myPKA and Claudian, now documented in
  [notes/research-c-obsidian.md](notes/research-c-obsidian.md) (accessed
  2026-12-12; summarised in `competitor-research.md` §13):
  - **ICOR Obsidian** is a commercial vault product; its plugins are PolyForm
    Shield 1.0.0 with a non-compete, so its code cannot be reused or forked.
  - **myPKA** is MIT from 7.0.0 (pre-7.0.0 prose was not MIT; do not rely on the
    old history). It is a Markdown + stdlib-Python vault contract with a JSON
    concept schema, `resolve.py` and write guards — a reference design, not an
    Obsidian client.
  - **Claudian** is MIT and mature. Its `opencode` adapter spawns
    `opencode serve --stdio`, authenticates with Basic
    `opencode:<OPENCODE_PASSWORD>`, appends `?location[directory]=`, and reads
    `/api/model`, `/api/session` and the `/api/event` SSE stream. It is **not**
    OpenAI-compatible; it is API conformance with the same v2 surface rally
    exposes. Its CONTRIBUTING.md does not accept new-provider PRs.
  - Unverified edges are listed in research-c §3.5b and marked
    UNKNOWN-pending-verification: the `opencode.db` vs `rally.db` path
    expectation, the exact `--version` string, per-field SSE payloads,
    `/api/experimental/job?descendants=true`, and the session-tools plugin
    bridge (plus `serve --stdio` readiness ordering and config layering).
- rally's own API surface is large (the brief cites 171 endpoints; not
  re-counted here), so an adapter that assumes a generic OpenAI-compatible
  endpoint will not expose permissions, teams or usage without work.

### Alternatives

**A. Reuse a compatible existing adapter without a fork (route 1).**
- Pros: least code; Claudian's OpenCode adapter already speaks rally's v2
  `/api/...` family (same `{data}` envelope, Basic username `opencode`,
  `location[directory]`, SSE), so the work is rally-side conformance, not a
  new UI; upstream maintains the UI.
- Cons: Claudian's internal expectations are not a supported contract; the
  database path, version string, per-field SSE payloads, experimental job
  flags and session-tools bridge still need closing or disabling; it may offer
  only a subset of approvals/teams/usage.

**B. Add a rally adapter to an existing extensible plugin (route 2).**
- Pros: reuses a real Obsidian UI and its ecosystem; one adapter to maintain;
  users keep one plugin.
- Cons: **no upstream route today** — Claudian's CONTRIBUTING.md explicitly
  rejects new-provider PRs (sole maintainer, parity, CLI capability reasons),
  so this needs a fork or an upstream policy change; rally's capability list
  may still exceed the plugin's extension points.

**C. A lightweight rally-specific plugin (route 3).**
- Pros: full control of the capability list and the permission UX; can be
  read-only first; no upstream negotiation.
- Cons: a new plugin to maintain and distribute; duplicates UI work; users
  install another plugin.

**D. Fork an existing plugin.**
- Pros: total control.
- Cons: drift, duplicated maintenance and licence obligations; rejected
  unless a licence-compatible blocker makes A–C impossible.

### Recommendation

**Decide in 4D, with A as the leading candidate.** The verified compatibility
picture makes **A** (reuse Claudian's OpenCode adapter, no fork) the cheapest
read-mostly path: rally already exposes the route family, envelope and Basic
auth it uses. It is a compatibility shim, not a supported integration, so it
ships only if the unverified edges are executed or explicitly disabled and the
client never points at `opencode.db`. If A cannot be made honest, use **C** (a
minimal rally-owned read-only plugin). **B is blocked upstream** unless
Claudian changes its policy, and **D (fork) is not recommended.** ICOR is not a
reuse candidate (PolyForm Shield); myPKA informs the schema (HO-41), not the
client. Any choice must keep the client free of a second runtime, session DB or
orchestration (`H-PK8`) and pass the permission-bypass tests in HO-45.

### Consequences

- A: cheapest and quickest to try; only honest if the conformance edges are
  closed and the client stays read-mostly.
- B: best UX per unit of work, but blocked by the upstream policy today.
- C: predictable and fully owned, but more maintenance and a new plugin.
- D: highest long-term cost; not recommended.

### Evidence that would settle it

- A live spike against `rally serve --stdio` with a fake provider that opens a
  session, streams a reply and renders one permission request without bypassing
  the server.
- Executed results (or explicit disables) for the five unverified edges in
  research-c §3.5b.
- The licence review: ICOR no reuse; Claudian MIT but no new-provider PRs;
  myPKA MIT 7.0.0+ as a schema reference.

## D12. Is the rally-powered Obsidian interface (4E) authorized at all?

- **DECIDED (owner, 2026-12-12):** 4E stays an optional, separately authorized workstream. Do not implement the Obsidian UI until the core memory integration (4A-4C) is verified.

- **Urgency:** Later (after 4C/4D).
- **Shapes:** HO-45, `H-PK8`, RSK-29.
- **Owner decision:** whether 4E is authorized, and if so at what scope.

### Context (facts)

- 4E is explicitly "optional ... separate approval" in the Phase 4 amendment.
- The client would be a third-party UI over rally's HTTP API; UI visibility is
  not authorization (`H-PK8`), and a self-approving client would be a security
  bypass (RSK-29).
- No client exists, and the candidate-plugin facts are pending
  (`notes/research-c-obsidian.md`).

### Alternatives

**A. Not authorized.** Keep the bridge headless; the CLI/TUI remains the only interface.
- Pros: zero new surface; no client to maintain.
- Cons: no rally access where the notes live.

**B. Authorize a read-only MVP:** open/resume sessions, view transcripts,
tool activity, teams and usage; no prompts, no approvals, no writes.
- Pros: small surface; useful for monitoring; easy to test.
- Cons: half the value; still a new plugin.

**C. Authorize the full capability list** (prompting, model choice,
permissions, messaging, propose updates).
- Pros: real workflow in Obsidian.
- Cons: the largest surface; every capability must be server-authorized; needs
  the 4D study and the permission tests first.

### Recommendation

**A until 4C and 4D are done; then B as the first authorized scope, with C a
separate decision.** No version of the client may embed an agent loop or a
session database. Evidence: `H-PK8`, RSK-29, and the fact that no feasibility
data exists yet.

### Consequences

- A: no risk, no integration.
- B: modest work, modest value, safe.
- C: high value only if the permission boundary is proven.

### Evidence that would settle it

- 4C showing the retrieval bridge is worth using.
- The 4D licence/API report.
- A user need stated by the owner (not measurable here).

## D13. The memory write-back model

- **DECIDED (owner, 2026-12-12):** start read-only. Knowledge writes are first proposed as reviewable changes requiring explicit human approval, with provenance, revision checks and conflict detection. No automatic write-back.

- **Urgency:** Next (shapes 4F, but does not block 4A–4C).
- **Shapes:** HO-24, HO-25, HO-46, RSK-03.
- **Owner decision:** whether rally ever writes back to the vault, and under which review model.

### Context (facts)

- HO-24 already defines a human-approved one-way export with a per-file diff
  and a backup; HO-25 defines a bidirectional bridge and is **Defer** because
  it would require changing the data-ownership policy (`optimization-workstreams.md`
  Workstream 6; `open-decisions.md` D1).
- The approved D1 direction allows writes only through a separately
  authorized review workflow.
- A write-back queue (HO-46) is a separate architectural decision; it writes
  to an external store, so it must be jailed, atomic and reversible.

### Alternatives

**A. No write-back.** rally only exports on explicit command (HO-24), or nothing.
- Pros: smallest surface; the vault is never touched by a queue.
- Cons: the user copies notes by hand.

**B. Human-approved per-file write-back (HO-46).** A review queue of diffs; a
human approves each; atomic jailed writes with backups and an operation log.
- Pros: useful and bounded; no policy change because every write is approved.
- Cons: approval fatigue; a stale proposal can overwrite a user edit unless
  re-approved.

**C. Bidirectional bridge (HO-25).** Watchers and two-way sync.
- Pros: no manual step.
- Cons: conflicts, deletes, partial sync states, a persistent read/write handle
  into the user's vault, and a data-ownership policy change.

### Recommendation

**A now, B only after 4C and a separate architecture decision, C not
recommended.** HO-24's one-way export covers the immediate need; HO-46 is
justified only if the evaluation shows the review loop is worth its friction;
HO-25 stays deferred unless the owner re-opens the policy (D1). Evidence:
`optimization-workstreams.md` HO-24/HO-25/HO-46, RSK-03.

### Consequences

- A: no write risk.
- B: safe if the approval is real; more UX.
- C: largest convenience, largest risk and a policy change.

### Evidence that would settle it

- 4C's results and a measured approval burden from a HO-24 usability check.
- Whether the user wants rally-authored notes in the vault at all.
- The owner's answer on the data-ownership policy (D1).

## D14. Vault path policy: which vault paths may rally see?

- **DECIDED (owner, 2026-12-12):** vault paths are explicitly configured, machine-local and project-scoped; enforce canonical path boundaries and reject traversal, symlinks, and any access to personal or creative vaults. ICOR is an architectural reference, never a source of restricted code.

- **Urgency:** Now (4A/4B need it).
- **Shapes:** HO-22, HO-23, HO-24, HO-41, RSK-03.
- **Owner decision:** the path scope rule.

### Context (facts)

- rally must never auto-discover vaults; a path is reached only when the user
  names it (`target-architecture.md` §1; `H-PK4`).
- HO-22 proposes an explicit absolute path plus a required subdirectory scope,
  refusing a vault root without an explicit confirmation and refusing
  personal/creative vaults by policy; every path is canonicalized and jailed.
- The Work vault is synced externally (Dropbox, per the environment); rally
  does not control its sync state and may see partial writes.

### Alternatives

**A. Per-project configured subdirectory (current proposal).** Each rally
project names one subdirectory.
- Pros: least exposure; matches "project-scoped"; easy to audit.
- Cons: configuration per project; a note outside the subdirectory is invisible.

**B. Per-vault root with a jail and explicit confirmation.** The user names a
vault root once; rally indexes the whole vault.
- Pros: one setting; better cross-project recall.
- Cons: exposes the whole vault (including personal areas); bigger index;
  higher leakage impact.

**C. A global allowlist of vaults** shared by all projects.
- Pros: simple.
- Cons: breaks project isolation; the worst option for cross-project leakage.

**D. Any path the user names at call time.**
- Pros: flexible.
- Cons: no stable scope, easy to point at the wrong vault, hard to audit.

### Recommendation

**A**, with B allowed only after an explicit confirmation and never for
personal/creative vaults; C and D are not recommended. The scope is recorded,
displayed in the session and enforced by the jail; an agent without the scope
sees nothing. Evidence: HO-22's acceptance criteria, RSK-03, and D1's
read-only/project-scoped direction.

### Consequences

- A: smallest exposure, most scoped.
- B: broader recall, broader exposure.
- C/D: isolation becomes unenforceable.

### Evidence that would settle it

- How many notes a typical project actually needs (UNKNOWN; the vault layout is
  not in this repository).
- The cross-project leakage metric in the 4C evaluation.

---

## Related documents

All relative to this file, in `plan/harness-optimization/`:

- [README.md](README.md) — the plan's entry point.
- [current-state-audit.md](current-state-audit.md) — what rally does today, with file/line evidence.
- [competitor-research.md](competitor-research.md) — external mechanisms and benchmark evidence.
- [target-architecture.md](target-architecture.md) — the layered target design and hypotheses.
- [optimization-workstreams.md](optimization-workstreams.md) — work items.
- [benchmark-and-evaluation.md](benchmark-and-evaluation.md) — measurement design.
- [roadmap.md](roadmap.md) — sequencing.
- [risk-register.md](risk-register.md) — risks and mitigations.

Source notes: [notes/research-a.md](notes/research-a.md),
[notes/research-b.md](notes/research-b.md),
[notes/audit-core.md](notes/audit-core.md),
[notes/audit-orchestration.md](notes/audit-orchestration.md).
