# `plan/subagent-idea/` — the subagent-teams proposal

**Every phase of this proposal has landed.** The phase text below is the original design, not a
spec of current behaviour; the **Status** table names the phase record for each. For current
behaviour, quote `context.md` and the linked `docs/phases/` entries.

One idea per directory under `plan/`, so two unrelated proposals never share a README or a
phase table.

## What belongs here

- A feature we decided to design but have not started.
- The evidence behind it: file paths and line numbers read from the tree, not remembered.
- Phases, the files each phase owns, and the command that proves it works.
- The rejected options, and why they were rejected.

## What does not belong here

- Anything already implemented — that goes in `docs/phases/NN-slug.md`.
- Anything in flight — that is a worktree `wt/<feature>` on branch `feat/<feature>`.
- Workflow rules — those live in `AGENTS.md`.

## Lifecycle

1. Written here while the design is still being argued.
2. When implementation starts, the plan becomes the brief for the subagents, and each phase
   lands as `docs/phases/NN-slug.md` with the full entry (`AGENTS.md`, "when you finish a
   functionality"). There is no phase index: a change writes one file and nothing else in
   `docs/`, so two branches never collide on a shared table.
3. Once every phase of the plan has landed, delete this directory: `docs/phases/` and the code
   have superseded it.

A plan that outlives its implementation is stale documentation, the same way a merged
worktree is a bug.

## Status

| Phase | State |
|---|---|
| D0 — the `write` lock gap | **landed** — `docs/phases/59-write-takes-the-transaction-lock.md` |
| A — fork seed + `Backend` seam | **landed** — `docs/phases/65-a-forked-subagent-is-seeded-with-its-parents-turns.md` |
| B — names, ceiling, lineage | **landed** — `docs/phases/66-a-subagent-has-a-name-a-ceiling-and-a-lineage.md` |
| C — control tools | **landed** — `docs/phases/72-phase-c-control-tools.md` |
| D — one worktree per task + `.rally/team.md` | **landed** — `docs/phases/74-phase-d-one-worktree-per-task.md` |
| E — CAS board as tools | **landed** — `docs/phases/92-the-team-gets-a-shared-task-board.md` |
| A′ — optional seed reduction | **landed** — `docs/phases/93-a-seeded-child-points-at-its-parents-turns.md` |
| F1 — triage + team guard | **landed** — `docs/phases/87-triage-decides-whether-a-task-needs-a-team.md` (PR #70) |
| F2 — staffing + allowlist | **landed** — `docs/phases/88-staffing-a-model-ladder-bounded-by-an-allowlist.md` (PR #70) |
| F3 — reviewer loop | **landed** — `docs/phases/89-the-reviewer-closes-the-loop.md` (PR #70), completed by `docs/phases/90-the-reviewer-exists-and-the-rules-are-files.md` |

Two placements moved during implementation, and one step did not land; the phase text below
records each:

- **`spawn_allowed` is a `ToolHost` method, not a `rally-core` free function.**
  `rally-core` depends on `rally-tools`, not the other way round, so the subagent tool cannot
  call into `rally-core`. Phase B step 4 wanted a helper in
  `crates/rally-core/src/{permission,agent}.rs`; it is `ToolHost::subagent_spawn_allowed`
  instead, implemented by `CoreHost`.
- **A name is claimed, not reserved.** The session store has no compare-and-set on metadata, so
  `claim_name` reads the siblings and writes the name after the child exists. Two simultaneous
  spawns with the same explicit name can both take it. Phase B step 1 said "reserved
  synchronously at admission"; that was not achievable and is not what landed.
- **Phase B step 3 was open when this table was last written, and is now done.** `context.md`
  states that a team (Lead → teammate) needs `experimental.subagent_depth: 2` and that the
  default `1` allows only one level.

## Files

| File | What it is |
|---|---|
| [`subagent-teams.md`](subagent-teams.md) | the proposal: the Lead's `/goal` loop (§1), D0 (`write` lock gap), A (fork seed + `Backend` seam), B (names/ceiling/authority), C (control tools), D (one worktree per task + `.rally/team.md`), E (CAS board, likely never), F (triage, staffing, reviewer) |
| [`example-walkthrough.md`](example-walkthrough.md) | one worked session with the plan implemented, including the verifier that closes the loop |

## The one-paragraph version

One chat is the Lead. It decomposes the human's task, spawns named subagents into **one
worktree per task**, and runs `/goal` — rally's existing loop engine — until a
**machine-checkable** stop condition holds (tests exit 0, and an independent reviewer on a
different model reports no blocking issues). The agents do not chat with each other: results
come back as completion notices, coordination happens through file claims, and the shared
picture is `.rally/team.md` inside the task worktree.

**What the plan adds:** names and a ceiling (B), control tools (C), one worktree per task with
claims and the state file (D), plus the `write` lock fix (D0) and the fork seed (A). Phase F adds
the decision to form a team at all (F1), a model ladder the Lead chooses from (F2), and a
reviewer that closes the `/goal` loop (F3).
**What it does not add:** a second loop engine, peer messaging, per-agent worktrees, a
delegation-backend registry, or a cost-optimising router.
