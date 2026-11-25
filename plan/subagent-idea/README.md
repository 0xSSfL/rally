# `plan/subagent-idea/` — the subagent-teams proposal

Proposals written down before any code exists. Nothing in this directory is tracked work, and
nothing here should be quoted as current behaviour.

One idea per directory under `plan/`, so two unrelated proposals never share a README or a
phase table.

## What belongs here

- A feature we decided to design but have not started.
- The evidence behind it: file paths and line numbers read from the tree, not remembered.
- Phases, the files each phase owns, and the command that proves it works.
- The rejected options, and why they were rejected.

## What does not belong here

- Anything already implemented — that goes in `PHASES.md` (index) + `docs/phases/NN-slug.md`.
- Anything in flight — that is a worktree `wt/<feature>` on branch `feat/<feature>`.
- Workflow rules — those live in `AGENTS.md`.

## Lifecycle

1. Written here while the design is still being argued.
2. When implementation starts, the plan becomes the brief for the subagents, and each phase
   lands as **two files** as it completes (`AGENTS.md`, "when you finish a functionality"):
   a row in the `PHASES.md` index table and `docs/phases/NN-slug.md` with the full entry.
3. Once every phase of the plan has landed, delete this directory: `PHASES.md`, `docs/phases/`
   and the code have superseded it.

A plan that outlives its implementation is stale documentation, the same way a merged
worktree is a bug.

## Files

| File | What it is |
|---|---|
| [`subagent-teams.md`](subagent-teams.md) | the proposal: the Lead's `/goal` loop (§1), D0 (`write` lock gap), A (fork seed + `Backend` seam), B (names/ceiling/authority), C (control tools), D (one worktree per task + `.rally/team.md`), E (CAS board, likely never) |
| [`example-walkthrough.md`](example-walkthrough.md) | one worked session with the plan implemented, including the verifier that closes the loop |

## The one-paragraph version

One chat is the Lead. It decomposes the human's task, spawns named subagents into **one
worktree per task**, and runs `/goal` — rally's existing loop engine — until a
**machine-checkable** stop condition holds (tests exit 0, and an independent reviewer on a
different model reports no blocking issues). The agents do not chat with each other: results
come back as completion notices, coordination happens through file claims, and the shared
picture is `.rally/team.md` inside the task worktree.

**What the plan adds:** names and a ceiling (B), control tools (C), one worktree per task with
claims and the state file (D), plus the `write` lock fix (D0) and the fork seed (A).
**What it does not add:** a second loop engine, peer messaging, per-agent worktrees, or a
delegation-backend registry.
