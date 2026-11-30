# Phase 86 — a task worktree can start a branch that does not exist yet

## What was done

`subagent` with `workspace: "task"` names the task branch `feat/<lead-slug>-<task>` and passed it
straight to `CoreHost::worktree_create_from` → `rally_core::worktree::create` →
`rally_git::worktree::Worktree::create` → `Git::worktree_create`, which ran
`git worktree add --detach -- <dir> <ref>`. Git requires `<ref>` to already resolve, so the
**first** child of any task died on a fresh branch:

```
fatal: invalid reference: feat/team-test-alpha-teamreal
```

The existing tests missed it because they pass `main`, which exists.

`Git::worktree_create` now decides on the reference:

- `None`, empty, or a reference that resolves (`git rev-parse --verify --quiet <ref>`) — today's
  command, unchanged: `git worktree add --detach -- <dir> <ref or HEAD>`.
- A non-empty reference that does not resolve — `git worktree add -b <ref> -- <dir> HEAD`, so the
  worktree is created *on* that new branch at the source's `HEAD`. (`-b` cannot be combined with
  `--detach`; git rejects that.) A later create for the same name finds the branch and takes the
  detached path, which is how the team-plan step already expects to find the worktree.
- A name git itself rejects (`bad//name`, `../../evil`, `nope~1`) is not retried against `HEAD`: git's
  own `fatal: '<name>' is not a valid branch name` is returned in `WorktreeError.message`, so a
  path-like name fails readably and nothing is created. `rev-parse` failing with anything other than
  exit 1 (no such ref) is also treated as "exists", so the create reports git's real error rather
  than silently creating a branch.

`WorktreeOperation::Create` and the `WorktreeError` shape are unchanged.

## Files changed

- `crates/rally-git/src/git.rs` — `worktree_create` picks the command; new private
  `Git::reference_exists` (`rev-parse --verify --quiet`).
- `crates/rally-git/src/worktree.rs` — doc comment on `GitWorktreeStrategy::create` only.
- `crates/rally-git/tests/worktree_new_branch.rs` — **new**: a new branch name is created and a
  second create for the same name is detached and reuses it; an existing ref and `None` keep the
  detached create and change no refs; an invalid branch name fails with a readable error and leaves
  nothing behind.
- `crates/rally-tools/tests/subagent_task.rs` — one test, `GitHost` (a host whose
  `worktree_create_from` runs the real `rally_git::Git::worktree_create`) and
  `a_task_spawn_creates_its_worktree_on_a_branch_that_did_not_exist`: `workspace: "task"` on a repo
  where `feat/first-child-rate-limiting` is absent succeeds, and the child's worktree is on that
  branch, one `.rally/team.md` commit above the Lead's `HEAD`.
- `crates/rally-tools/Cargo.toml` — `rally-git` added as a **dev-dependency** only (needed by the
  test above; `rally-tools` did not depend on it before).

## Tests run and results

```
TMPDIR=/var/tmp/rally-tmp cargo test -j4 -p rally-git -p rally-tools --no-fail-fast
```
- `rally-git` lib 35 passed; `capture_trace` 1; `git` 27; `hg` 8; `services` 17; `vcs` 12;
  `worktree_new_branch` 3 — 0 failed.
- `rally-tools` lib 334 passed; `daemon_real` 0 passed / 1 ignored; `subagent_control` 11;
  `subagent_task` 13 — 0 failed.

```
TMPDIR=/var/tmp/rally-tmp cargo check -j4 -p rally --tests
```
EXIT=0.

The new `rally-tools` test was run with the `git.rs` change stashed: it fails with
`fatal: invalid reference: feat/first-child-rate-limiting`, the same message the live spawn hit;
with the fix restored it passes.
