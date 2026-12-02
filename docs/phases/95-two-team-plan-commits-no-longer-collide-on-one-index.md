# Phase 95 — two team-plan commits no longer collide on one index

A fix for a race in Phase D, found while verifying that the whole subagent plan was finished. It was
not a missing phase: `subagent-task` failed **2 of 13** on one run and passed six reruns afterwards,
which is what a race looks like when it is read carelessly. It is a real defect in production code.

## What was wrong

`PlanFile::commit` commits `.rally/team.md` through a temporary index, so the child's staged work is
neither committed nor disturbed. The index path was:

```rust
rally-plan-{pid}-{now_ms}.index
```

Every commit in one process shares the pid, so two plans committed in the **same millisecond** asked
for the same file. Git creates `<index>.lock` while it writes, so the loser failed with

```
fatal: Unable to create '...rally-plan-<pid>-<ms>.index.lock': File exists
```

and its commit never landed. Reproduced outside the test suite: two `git commit`s sharing an
`GIT_INDEX_FILE` produced `A exit=0`, `B exit=128`, and the branch pair held two commits in total
instead of four.

### Why it was invisible

`write_team_file` treats a commit failure as a warning, not a spawn failure — deliberate, because a
missing team plan must not block a child. So the symptom was never an error the user saw. It was a
task branch that carried **one** commit instead of two: the child was placed correctly, the plan was
on disk, and only the plan commit was absent from history. The case that triggers it is the one the
plan expects — two teammates spawned for one Lead at the same moment.

## What was done

The index name gained a process-wide monotonic counter:

```rust
fn plan_index_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "rally-plan-{}-{}-{}.index",
        std::process::id(),
        crate::util::now_ms(),
        unique_suffix()
    ))
}

fn unique_suffix() -> u64 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
```

A counter rather than randomness: it needs no source, no seeding and no coordination, and it is
unique per call by construction. The name stays `rally-plan-*` so the existing temp-file cleanup
still matches it.

## The test, and the test that was thrown away

The first attempt was an integration test: two threads blocked on a barrier, each calling
`start_team_plan`, then asserting both branches carried two commits. It **passed against the unfixed
code** — so it proved nothing. Measured, the two threads drifted 4–25 ms doing file I/O and spawning
git before the index was even named, so they almost never collided. A barrier before the whole spawn
step cannot reproduce a same-millisecond collision.

It was replaced with two tests against `plan_index_path` itself, which makes the property explicit
instead of hoping for an interleaving:

- `the_plan_index_path_is_unique_per_call` — 1000 consecutive calls, all distinct.
- `the_plan_index_path_is_unique_across_threads_starting_together` — 8 threads released by one
  barrier, all paths distinct.

Both were run against the old `pid + ms` path and **both failed** (`a repeated temporary index path`;
`two threads asked for the same temporary index`), then passed on the fix. That is the evidence the
tests are worth keeping.

## Files changed

- `crates/rally-tools/src/tools/subagent.rs` — `plan_index_path()` and `unique_suffix()` extracted and
  documented; `commit` calls the former; two tests in the existing `mod tests`.

## Tests run

- `cargo test -p rally-tools --lib -- plan_index_path` — **2 passed** on the fix; **2 failed** on the
  pre-fix path (reverted deliberately to prove it).
- `cargo test -p rally-tools` — **353 lib + 37 integration passed, 0 failed**, and the `subagent-task`
  target that had failed was green.
- `cargo test --workspace --no-fail-fast` — **228 targets, 1 failed**, the one failure being
  `e2e::run_stopped_by_a_signal_cancels_and_exits_at_once`. That test asserts a wall-clock bound
  (`elapsed < 1900ms`) on a signalled child while the machine sat at load ~20 from other worktrees;
  it passes in isolation (31.8s of its own runtime, 1 passed) and this change does not touch the
  `rally run` path it exercises. Not re-run to green under load, and not counted as a failure of this
  change.

## What is not done

The counter makes collisions impossible rather than merely unlikely, so there is no retry path and
none is needed. Nothing else about team-plan commits changed: the same temporary index, the same
cleanup of the index and its `.lock`, the same warn-and-continue on a commit failure.
