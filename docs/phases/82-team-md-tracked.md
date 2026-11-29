# Phase 82 — `.rally/team.md` is committed on the task branch

Resolves the open Phase D question recorded as deviation 4 in
`docs/phases/74-phase-d-one-worktree-per-task.md`. Branch `feat/team-md-tracked`, worktree
`wt/team-md-tracked`, from `main` = `d13b065`. Nothing committed, pushed or PR'd.

## The decision and why

Phase D wrote `<worktree>/.rally/team.md` and added `.rally/` to the linked worktree's
`.git/info/exclude`. The plan (§Phase D step 9) asked for the file to be *committed* **and** for
`.rally/` to be *excluded*; an excluded path cannot be tracked, so the two could not both hold.

The team plan is the team's shared, durable picture. The Lead merges **one branch per task**, so
the plan has to be on that branch for the human to read it in `git diff` / review — a file only
living in a worktree's working tree is invisible to review and is lost with the worktree. The
decision: **`.rally/team.md` is tracked**, committed on the task branch at first creation so every
child inherits it. Nothing else under `.rally/` is tracked, and the repository's own `.gitignore`
is still never touched.

## What changed

`crates/rally-tools/src/tools/subagent.rs`:

- `write_team_files(root, brief)` is gone. The team file is now `PlanFile` (`root`, `team`,
  `exclude`, `branch`), located once from the worktree's `.git` (a directory for a plain checkout,
  a `gitdir:` file for a linked worktree — the admin dir holds the private `info/exclude`).
  - `PlanFile::write(brief)` writes `team.md` and, first, `drop_exclude_line()`: it removes the
    `.rally/` pattern an earlier rally left in this worktree's exclude, keeping every other line
    byte-for-byte, and deletes the exclude file when it held nothing else. Both spellings are
    matched — the bare `.rally/` rally wrote and `/.rally/`, which is how a worktree exclude rooted
    at the worktree is stored. The repository `.gitignore` is never read or written.
  - `PlanFile::write_once(brief)` writes only when the worktree has no plan yet. A later child's
    spawn must not reset `team.md` to the first brief and throw away what earlier agents appended.
  - `PlanFile::commit(message)` commits `.rally/team.md` **alone**, and only when it is not already
    in `HEAD` — first creation only. A later spawn cannot sweep another child's staged work into a
    plan commit, and does not create a second commit.
- `start_team_plan(root, task, branch, brief)` is the spawn's whole step (locate → write_once →
  commit), public so the integration tests drive exactly the code the tool runs.
  `write_team_file` keeps the previous contract: **any failure is a `tracing::warn!`, never a spawn
  error.** A missing git identity is the ordinary case here: `commit` returns
  `git commit: Author unknown …`, the warning is recorded, the file stays written, and the child
  still starts.
- `team_brief` content is unchanged (objective, stop condition, branch, merge order, per-agent
  section). It gained one line: `- Worktree exclude: <path> (never edit it or the repository
  .gitignore)`, because children are told the plan is committed and should not go looking for an
  ignore file to "fix".
- `TEAM_BRIEF_LINE` now reads: *"the plan is `.rally/team.md`, committed on the task branch;
  append to your section and commit it with your work, do not rewrite another agent's."*

How the commit is made (the parts that are not obvious):

- **The branch.** `CoreHost::worktree_create_from` reaches `rally-git`'s
  `git worktree add --detach -- <dir> <branch>`, which checks out a **detached HEAD** even when a
  branch is named. A child committing there would leave the Lead's merge unattainable. The plan
  step moves the worktree onto the task branch at its current commit (the parent's), before
  anything else runs in it: `-b` for a new name, `-B` after detaching for an existing one — never
  resetting a branch another checkout holds (the Lead's own).
- **A temporary index, seeded from the commit.** The commit runs with `GIT_INDEX_FILE` pointing
  at a fresh file, seeded by `git read-tree HEAD` (never by copying a checkout's index) and given
  `git add .rally/team.md`, so the tree is `HEAD` plus the plan and nothing else. Afterwards the
  child's **real** index is taught this one path with a plain `git add -- .rally/team.md` in the
  worktree: `git status` there is clean for the plan, its later commit does not report it as
  deleted, and anything else the child staged is untouched.
- **Why not `git commit -- .rally/team.md`.** A pathspec commit makes git drop the rest of the
  worktree from its cached stat data; a following `ls-files` then reports tracked files as deleted.
  Measured in a scratch repository.
- **No inherited git environment.** Every git call clears `GIT_DIR`, `GIT_WORK_TREE`,
  `GIT_INDEX_FILE`, `GIT_COMMON_DIR` and sets `GIT_OPTIONAL_LOCKS=0`.
- **Why the first version was wrong.** It seeded the temporary index by copying the *parent
  checkout's* index, so anything the Lead had staged was swept into the team-plan commit (proved:
  a staged `src.rs` appeared in the plan commit with the Lead's uncommitted content). Copying the
  temporary index over the child's real index, the obvious repair, instead dropped the child's own
  staged files. Seeding from `HEAD` and staging one path in the child's index fixes both; this is
  the recipe now, with a regression test that stages a file on **both** sides.

`crates/rally-tools/tests/subagent_task.rs`: the old `team_file_is_written_with_exclude_*` test
(which asserted the exclude line was *written*) is replaced by real-git tests. The fixture
`Repo::new()` / `Repo::without_identity()` builds a repository with one commit, a linked worktree on
a detached HEAD beside it, and a process-wide `GIT_CONFIG_GLOBAL` (serialised by a static mutex)
that is either an identity or empty — so the test controls the identity instead of the machine.

- `team_file_is_tracked_committed_and_gitignore_is_untouched` — `git ls-tree HEAD .rally` lists
  only `.rally/team.md`, the commit subject is `rally: start team plan for rate-limiting`, the
  trailer is `Generated-By: rally`, the commit touches only the plan, a file the child had staged
  stays staged in the child's index, the worktree index is clean for `.rally`, and `.gitignore`
  is byte-identical.
- `the_plan_commit_leaves_the_lead_s_and_the_child_s_staged_work_alone` — the Lead stages
  `src.rs` in its checkout and the child stages `child.rs`; after the plan step the commit touches
  only `.rally/team.md`, `src.rs` is still `A  src.rs` in the parent's index and absent from the
  task branch, `child.rs` is still staged, and `.rally` is clean in the worktree.
- `a_second_child_does_not_commit_again_and_keeps_the_appended_section` — after a child appends
  `## alpha` and commits it, a second spawn leaves the history unchanged, leaves the child's staged
  file alone, and the appended section survives.
- `an_old_rally_exclude_line_is_removed_and_other_lines_survive` — an exclude of
  `# kept verbatim` / `*.bak` / `/.rally/` becomes `# kept verbatim` / `*.bak`, and the plan is
  tracked afterwards.
- `no_git_identity_leaves_the_file_written_and_the_spawn_working` — with no identity,
  `start_team_plan` returns the error for the caller to log, the file is written on the task
  branch, only the init commit exists, and nothing is half-staged.
- `an_old_rally_exclude_line_does_not_error_the_spawn` — both spellings are removed by `write`.
- `a_plain_checkout_writes_the_plan_without_touching_gitignore` — `write` on a plain checkout
  creates no exclude file and leaves `.gitignore` alone.

## Deviations and limits

1. **The "second child" test drives the spawn's helpers, not `SubagentTool::execute`.** The mock
   host's worktree is the non-existent `/wt/<name>`, so the file half of a full `execute` has
   no real repository to commit into. The helper sequence is the same code the tool calls; the
   spawn-level behaviour (one worktree, one brief line) is still covered by
   `two_children_with_the_same_task_reuse_one_worktree_and_branch`.
2. **The no-identity case is simulated with `GIT_CONFIG_GLOBAL`**, not by unsetting `HOME`: the
   helpers run in the test process, so the isolated config has to be process-wide. Same effect
   (no `user.name` / `user.email` resolvable).
3. **`.git/info/exclude` is not written at all now**, so the "nothing else under `.rally/` is
   tracked" rule relies on only `team.md` ever being staged (the commit names that path) rather
   than on an ignore entry. An untracked `.rally/` sibling therefore shows as untracked in the
   task worktree.
4. **A `-B` move after `checkout --detach`** rather than `git branch -f`: this is what keeps a
   branch the Lead's checkout has on `main` from being reset when a task branch happens to share
   its name.
5. **`cargo fmt -- --check` is not clean on this repository** (pre-existing diffs in files this
   change does not touch, e.g. `file_access.rs`), so the new code follows the dense style of the
   surrounding code instead of reformatting the crate.

## Tests (verbatim)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools --no-fail-fast` (line per test binary, in
order lib / daemon_real / subagent_control / subagent_task / doc-tests):

```
test result: ok. 334 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 13.40s
test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.00s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.61s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests`: EXIT=0, `Finished dev profile … in 26.03s`,
0 errors (only pre-existing warnings such as the unused-workspace-dependency set and
`rally-backend/src/plugins.rs` `unreachable call`).

## For the main session

- Deviation 4 in `74-phase-d-one-worktree-per-task.md` is now resolved by this entry; the plan
  (`plan/subagent-idea/subagent-teams.md`, §Phase D step 9) still says `.rally/` goes into the
  exclude, which is no longer true — it needs the same one-line correction when it is next edited.
- `context.md` should say the team plan is tracked on the task branch if it summarises Phase D.
