# Phase 59 — `write` takes the transaction lock

`edit` and `patch` have always serialized their read-modify-write against every other mutation of the
same path (`file_mutation::with_lock`). `write` did not: it read the file, built a diff, asked for
permission, then wrote — with no lock held across any of it. Two writers to one path could therefore
interleave, and the one that lost the race reported `Created` for a file the other had just made.

That is the whole change: one lock acquisition at the top of `WriteTool::execute`, covering the read,
the permission prompt and the write.

## What was wrong

The read is what decides the message the model sees:

```rust
let current = match file_mutation::read_text(&target.absolute) {
    Ok(text) => Some(text),
    Err(FileError::NotFound) => None,
```

`current.is_some()` picks `Wrote` versus `Created`, and the diff in the permission preview is built from
it. So an unserialized `write` does not merely risk a torn file — it can tell the model it created a file
that already existed, and show the human a preview of a diff that does not match what lands on disk.
Because `edit` and `patch` *do* lock, `write` was also the one tool that could walk in between another
tool's read and its write, which is the case the lock exists to prevent.

The `authorize_external` call stays **before** the lock. It can await a human answer to an out-of-project
prompt, and holding a path lock across that would block every other tool touching the same file for as
long as someone takes to answer.

## What changed

- `crates/rally-tools/src/tools/write.rs` — after authorization, take `file_mutation::with_lock` on the
  target and hold it for the read, the preview, the permission prompt, the write, the BOM re-read and
  the formatter pass. The guard is dropped when `execute` returns, on the error paths too.
- `crates/rally-tools/src/tests.rs` — four tests. The key is the one `edit` derives
  (`file_access::resolve_path`) and it is the same key `write` now takes, so a `write` and an `edit` on
  one path serialize against each other and not merely against another `write`.

The lock key is `target.absolute`, which `fs_resolve` normalizes and canonicalizes; `edit` derives its
key the same way, so the two agree even for a file that does not exist yet.

## Tests

`cargo test -p rally-tools --lib` — **302 passed, 0 failed**, including the four new ones:

- `write_waits_for_the_transaction_lock` — with the lock held elsewhere, the write does not run and does
  not create the file; once released it completes. **Fails without the fix**
  (`write ran while the path's transaction lock was held`).
- `write_locks_the_same_key_edit_does` — a path that does not exist yet is locked under the key `edit`
  would use, so `write` and `edit` serialize. **Fails without the fix.**
- `concurrent_writes_to_one_file_are_serialized` — two concurrent writes give exactly one `Created` and
  one `Wrote`, and the file holds one intact payload. **Passes without the fix**: the race is
  timing-dependent, so this one documents the intended outcome rather than proving the bug. The two
  above are the ones that pin it.
- `a_failed_write_releases_the_lock` — a write denied by permission releases the guard, so the next write
  to that path goes through instead of deadlocking.

Each of the first two was checked by reverting the guard and watching it fail, then restoring it.

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — **3419 passed, 7 failed, 14
ignored**. Nothing in `rally-tools` failed, which is the crate this phase changes. The seven:

- `rally-codemode` `stdlib_number` (2) and `upstream_replay` (3) — the known-broken ones.
- `rally-codemode` `upstream_2_2` `long_built_in_work_still_times_out` — a 100 ms execution budget.
- `rally-tui` `perf_frame_cost_independent_of_transcript_length` — a 40 ms frame budget.

The last two are **timing** assertions, and this run competed with four concurrent `cargo` builds, so
they are load artifacts rather than regressions: the perf test passes alone on an idle machine (31 ms
against the 40 ms budget), and `long_built_in_work_still_times_out` is a 100 ms timeout in a crate this
branch does not touch. `git diff --name-only main..HEAD` is `PHASES.md`, the two `rally-tools` files and
this entry — no `rally-codemode`, no `rally-tui`. A clean-machine rerun is worth doing before merge.

## Files changed

- `crates/rally-tools/src/tools/write.rs` — the guard.
- `crates/rally-tools/src/tests.rs` — the four tests.
