# Phase 102 — Finished workers stop consuming active subagent slots

## What was wrong

On the laptop, opening a team and spawning its first worker failed with:

```
Subagent limit reached (53 active of 24).
```

The pre-spawn ceiling counted **every non-archived descendant session** in the
caller's tree, including workers that finished days ago. The session had
spawned 53 children over its lifetime, so a 24-worker concurrency limit could
never be satisfied again. The number only grew; no constant would have fixed it.

A second failure in the same attempt denied the team Lead `shell` and `execute`
after `team_open`, so it could not look up staffing or run its own verification:

```
TEAM_TOOL_DENIED: TEAM_OPAQUE_WRITE_DENIED: shell is not safely constrained
  for an active team member
```

## What changed

- The active ceiling now counts **currently running workers plus unexpired
  spawn reservations**, not historical children. `running` is decided from the
  coordinator drain state or a running job (the existing liveness signal), so a
  finished but unarchived child costs nothing.
- Core admission walks the same rule: admitted reservations still hold their
  slot until the child starts or aborts, so concurrent spawns cannot overbook
  the cap, and follow-ups to an existing child reserve no new slot.
- The **Lead** of an active generation keeps the orchestration tools it needs
  (`shell`, `execute`, `subagent`, `plugin.execute_hooks`). Workers and
  reviewers keep the opaque-write denial; reviewers remain read-only for
  scoped writes, and worker writes still go through scoped ownership.

The configured ceiling is unchanged. It was never raised or disabled; it now
measures what its name says.

## Files changed

- `crates/rally-tools/src/tools/subagent.rs` — `tree_size` counts running
  workers; GuardHost grows a `running` set for the tests.
- `crates/rally-core/src/host.rs` — liveness-aware spawn reservation accounting;
  role-scoped opaque write for the Lead; four collaboration regression tests.
- `crates/rally-core/src/coordinator.rs` — drain-state accessor used for
  liveness.

## Tests

- `cargo test -p rally-tools subagent::tests` — 40 passed, 0 failed.
- `cargo test -p rally-core collaboration_tests -- --test-threads=1` — 12
  passed, 0 failed, including:
  - `historical_descendants_do_not_consume_spawn_capacity` (53 idle children,
    cap 24, two new workers admitted)
  - `active_worker_counts_against_cap_and_pending_admission_survives_until_start_or_abort`
  - `concurrent_spawn_reservations_cannot_overbook_the_active_cap`
  - `lead_orchestration_tools_are_role_scoped_and_other_opaque_tools_stay_denied`
  - `historical_children_do_not_consume_active_slots` (tools side)
  - `follow_up_to_running_child_is_allowed_at_the_active_cap` (tools side)

The whole-workspace run and release are recorded after this file was written;
this entry is not rewritten to add them.
