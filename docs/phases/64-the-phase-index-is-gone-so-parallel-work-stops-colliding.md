# Phase 64 — the phase index is gone, so parallel work stops colliding

`PHASES.md` is deleted. `docs/phases/NN-slug.md` files stay exactly as they are, numbers and all.

## Why

The index was one table with one row per phase, appended at the end. With several agents working
different tasks at once, that single append point was the worst merge-conflict magnet in the repo:

- every branch appended at the same spot, so any two branches touching the log conflicted;
- every merge or rebase into a moved `main` forced a **manual renumber** of the later branch.

That is not a theoretical cost. On one branch in a single afternoon it happened three times:
written as **57**, renumbered to **60** when 56–58 landed, then to **64** when 59–63 landed. Each
time the work was correct and only its label was wrong. A fourth agent's branch was rebased by
another actor and had its commit hashes rewritten for the same reason.

The index bought nothing that was not already available: `git log --oneline` gives the same
one-line-per-change view, and the detail files carry the prose the index never held.

## What replaced it

A rule that makes collisions structurally impossible rather than resolving them:

- **One file per change, never a shared one.** A change writes `docs/phases/NN-slug.md` and
  nothing else under `docs/`. Two branches writing `NN-different-slugs.md` cannot conflict,
  because the filenames differ.
- **The number is a label, not an allocation.** Take the next free number when you write the file.
  If another branch lands first and takes it, that is harmless — two files with the same `NN` and
  different slugs coexist, and the slug carries the meaning. Do not rebase to renumber, do not
  edit another branch's file.
- **The "Next" roadmap moved** to where the work actually is: a `plan/` document, an issue, or the
  PR description. No central todo list in the repo.

## Files changed

- `PHASES.md` — deleted (109 lines: the "How to continue" preamble, the 64-row index, and the
  "Next" roadmap).
- `AGENTS.md` — "Rule: keep everything documented (continuity)" rewritten: the index entry
  removed, the "why the log is split" section replaced by the no-index rule above, and the
  collision story recorded so it is not re-litigated. Step 2 of "when you finish a
  functionality" no longer asks for a row, and the closing paragraph no longer points at the
  index.
- `context.md` — the one-line "read this first" pointer now names `docs/phases/` instead of
  `PHASES.md`.

Left alone on purpose: `docs/phases/*.md` (historical record; they mention `PHASES.md` because it
existed when they were written) and `plan/subagent-idea/*` (a plan document, not live policy).

## Verification

No test covers documentation, and none was expected to: nothing mechanical reads `PHASES.md`.
Checked before deleting — no CI workflow, no script, no Rust source references it:

```
grep -rn "PHASES" .github/ scripts/ xtask/     # no matches
grep -rn "PHASES" --include=*.rs crates/       # no matches
```

The only live references were `AGENTS.md` and `context.md`, both updated above.

```
grep -rn "PHASES.md" --include=*.md . | grep -v "^./docs/phases/" | grep -v "^./plan/"
```

returns only the new explanatory paragraph in `AGENTS.md`, which is intended.

## Consequence for the branch in flight

`feat/fork-seed` was carrying a `PHASES.md` row labelled **60**, which was already stale when it
was written (57 → 60 → 64 against a moving `main`). That row is now simply deleted from that
branch and its detail file renumbered, with no other change — the first landing under the new
rule.
