# Phase 74 — Phase D: one worktree per task, shared by that task's agents

Phase D of `plan/subagent-idea/subagent-teams.md` is implemented on branch
`feat/subagent-task-worktrees` (worktree `wt/subagent-task-worktrees`). Nothing was committed,
pushed or PR'd.

## What was done

- `subagent` gained `workspace: "shared" | "task"` (default `shared`) and a `task` slug. A task
  child resolves (and, on first claim, creates) one task worktree keyed by
  `subagent-task:<root session>:<task>` in rally's own kv, under a per-key mutex so two
  simultaneous first-claimants cannot both run `git worktree add`. Later children reuse the
  stored directory and branch. A failure to create the worktree is a typed error — never a silent
  fallback to `shared`.
- New `ToolHost` methods with defaults: `session_create_in`, `task_worktree_get/set`,
  `claim_scan/get/set/remove`, `claim_check`, `worktree_parent`, `worktree_create_from`.
  `CoreHost` implements them. `session_create_in` commits `SessionEvent::Created` with an explicit
  `LocationRef` outside any location and reads the row back, because `Sessions::create` inherits the
  parent's location whenever `parent_id` is set.
- Three new control tools: `claim`, `release`, `claims`, plus a `claims` field on `list_agents`.
  Claims are published intentions under `subagent-claim:<root>:<absolute path>`, expire after
  10 minutes by default, and `list_agents` / `claims` never report an expired claim. A second
  claim by another agent reports the holder rather than overwriting it.
- `write` / `edit` / `patch` call `claim_check` before mutating. Enforcement is off by default;
  with `experimental.subagent_claim_enforce: true` a live claim held by another child rejects the
  write with `FILE_CLAIMED_BY: <owner> (expires <ISO-8601>)`.
- The task worktree gets `.rally/team.md` on creation: objective, stop condition
  (`cargo test --workspace`), branch, merge order and one append-only section per agent. The spawn
  brief ends with `TEAM_BRIEF_LINE`. `.rally/` is written to the worktree's private
  `.git/info/exclude` (resolved through the `gitdir:` pointer of a linked worktree); the
  repository's `.gitignore` is never touched.
- Completion notices for task children add `Task branch`, `Claimed paths` and `Diffstat` lines
  inside the `<subagent>` tag. The branch comes from the task record, claimed paths from kv, and
  the diffstat from `vcs::diff` on the child's own worktree. Rally never merges automatically.
- Task worktrees are never removed on child completion; removal is only via
  `worktree_remove`, which already refuses uncommitted changes without `force`.

## Deviations from the plan (with reasons)

1. **`JobRecovery` was not extended.** The plan's step 6 said to extend the completion notice,
   and the first implementation added `task_branch` / `task_claims` / `task_diffstat` to
   `JobRecovery::Subagent`. `rally-backend` (not an owned file) has a struct literal for that
   variant, so adding fields broke the workspace build. The fields were reverted. The extras are
   now computed at delivery time from kv and the worktree inside the owned files
   (`crates/rally-core/src/host.rs::task_notice_extras`,
   `crates/rally-core/src/job.rs::deliver_subagent_extras`,
   `crates/rally-core/src/subagent_report.rs`), and a new call path appends the lines to the
   notice. Old recovery rows replay unchanged through `deliver_subagent`.
2. **`experimental.subagent_claim_enforce` is read directly from the location's config files.**
   The schema declares `subagent_claim_enforce`, `subagent_claim_ttl_ms` and `worktree_parent`
   in `crates/rally-config/src/schema.rs`, but `crates/rally-config/src/normalize.rs` is not an
   owned file and drops unknown experimental keys, so a config-file value never reaches
   `Experimental::flag()`. `CoreHost::claim_check` therefore reads the flag from the session
   location's own `rally.json` / `rally.jsonc` with read-only `opencode.json` / `opencode.jsonc`
   fallbacks using `rally_util::jsonc::parse`. No other tool's data is written.
3. **`subagent_backend.rs` was not changed.** That file is not owned. The task path bypasses the
   `Backend` seam by calling `host.session_create_in` directly and reusing the public
   `subagent_backend::seed_text` for the seed. The shared path is untouched.
4. **`.rally/team.md` is not committed to the task branch.** Step 9 asks for both a committed
   file and `.rally/` in `.git/info/exclude`; excluding a path prevents it from being tracked.
   The file is written to the worktree and excluded, so it survives across rounds on disk and
   is visible to humans there, but it is not in `git diff`. Changing this requires deciding
   whether the file should be tracked or ignored.
5. **The `assets/prompt/subagent/*.txt` paragraph was not edited.** The plan lists those assets
   as owned, but the brief for this phase did not include them. `TEAM_BRIEF_LINE` lives in the
   owned `subagent.rs` and is appended to the spawn brief directly.
6. **The claim TTL is fixed at 600000 ms.** `subagent_claim_ttl_ms` is declared in the schema
   but, for the same normalize reason as (2), is not wired into the tool's default. A caller can
   still pass `ttl_ms` per claim.

## Files changed

- `crates/rally-tools/schemas/subagent.json` — `workspace` / `task` properties.
- `crates/rally-tools/schemas/subagent_control_claim.json` (new)
- `crates/rally-tools/schemas/subagent_control_release.json` (new)
- `crates/rally-tools/schemas/subagent_control_claims.json` (new)
- `crates/rally-tools/src/host.rs` — new `ToolHost` methods with defaults; `JobRecovery` unchanged.
- `crates/rally-tools/src/tools/subagent.rs` — placement resolution, worktree creation/reuse,
  keyed mutex, `.rally/team.md`, `session_create_in` dispatch, brief line.
- `crates/rally-tools/src/tools/subagent_control.rs` — `root_session`, `Claim`, `iso_utc`,
  `claims_for`, claim/release/claims tools, `claims` in `list_agents`.
- `crates/rally-tools/src/tools/write.rs`, `edit.rs`, `patch.rs` — `claim_check` calls.
- `crates/rally-tools/tests/subagent_task.rs` (new) — six Phase D integration tests.
- `crates/rally-core/src/host.rs` — `CoreHost` implementations, `task_key` / `claim_key`,
  `claim_enforce`, `claims_for_host`, `task_notice_extras`, `session_create_in`.
- `crates/rally-core/src/job.rs` — `task_diffstat`, `task_extras`, `deliver_subagent_extras`.
- `crates/rally-core/src/subagent_report.rs` — compute extras at delivery time.
- `crates/rally-config/src/schema.rs` — three new `Experimental` fields and `Decode` entries.

## Tests (verbatim results)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools`:

```
test result: ok. 330 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 35.36s
test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.02s
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

(the four test binaries are lib, `daemon_real`, `subagent_control`, `subagent_task`, plus doc-tests)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core job` (lib; all other targets report
`running 0 tests` with the filter):

```
running 2 tests
test job::completion_tests::format_body_lists_running_work ... ok
test job::completion_tests::notice_state_and_body ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 295 filtered out; finished in 0.03s
```

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-git worktree`:

```
running 4 tests
test worktree::tests::default_directory_uses_six_chars ... ok
test hg::tests::scope_is_relative_to_the_worktree ... ok
test worktree::tests::slug_shape ... ok
test worktree::tests::allocates_with_suffixes ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 31 filtered out; finished in 0.00s
running 1 test
test creates_lists_and_removes_linked_worktrees ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 26 filtered out; finished in 4.12s
running 2 tests
test git_worktree_strategy_creates_lists_and_removes ... ok
test isolates_snapshot_stores_by_canonical_worktree ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 15 filtered out; finished in 0.09s
```

Also `TMPDIR=/var/tmp/rally-tmp cargo check --workspace` succeeded (only pre-existing
unused-workspace-dependency warnings).

After the main session's review, three follow-ups were applied: the unused `project_id` binding in
`CoreHost::worktree_parent` is now `_project_id`; the claim-refusal message moved into
`subagent_control::claimed_by_message` and `CoreHost::claim_check` calls it, so the test asserts on
the real format; and the team-file test now calls the real
`subagent::write_team_files` / `team_brief` helpers instead of rebuilding their logic inline. The
six `subagent_task` tests were rerun after those changes: 6 passed, 0 failed.

`run_stopped_by_a_signal_cancels_and_exits_at_once` is load-sensitive (a 1.9 s shutdown budget) and
failed twice only while other worktrees ran concurrent suites (3.2 s and 2.19 s measured); it
passed in isolation in 25 s. `goal_plugin` (rally-core) likewise timed out at 85 s under the same
contention. Both are recorded flakes in earlier phase entries, and neither touches Phase D code.
The clean full suite found one real regression: `crates/rally-core/tests/todo.rs` asserted that
`todowrite` sits immediately between `wait_agent` and `webfetch`, which Phase D changes by adding
`claim`/`release`/`claims`. The test now asserts that all control tools precede `todowrite` and
`webfetch` follows it, rather than pinning exact neighbours. Rerun of that test alone: 1 passed.
Final `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` on an otherwise idle machine:
**exit 0; 3,728 passed; 0 failed; 0 ignored; 0 filtered out.**

## For the main session

- `plan/subagent-idea/subagent-teams.md` still describes the original Phase D shape, including
  the `JobRecovery` extension, a committed `.rally/team.md`, and config keys that normalize must
  carry. Update it (and `context.md` if the architecture summary mentions these) to match the
  deviations above before this work is treated as the reference implementation.
- Decide whether `.rally/team.md` should be tracked or ignored; the two requirements in step 9
  cannot both hold. If tracked, move it out of `.git/info/exclude` and commit it on the task
  branch; if ignored, drop the "committed" wording from the plan.
- Decide whether to wire `subagent_claim_enforce` / `subagent_claim_ttl_ms` through normalize in a
  follow-up that owns `crates/rally-config/src/normalize.rs`, replacing the direct config read.
