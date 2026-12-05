# Phase 98 — Collaborating teams and the factory board

## Status

Local implementation on `feat/team-messaging`, with factory TUI changes
integrated from `wt/factory-board`. Full workspace tests passed on 2026-12-05.
Release build, real-terminal validation, human validation and release remain
pending at this record. No installed/live-service change is claimed.

## What changed

- Explicit durable team generations and admitted members, directed peer/Lead
  messages, trusted onboarding and provenance, finite message/wakeup budgets,
  and Lead-only lifecycle/control authority.
- Atomic admission/enqueue and spawn reservations, queued-message restart
  recovery, failed-spawn cleanup and ownership release on settlement.
- Task dependencies, task-owned claim reservations, scoped file writes held
  under generation write permits, and exclusive fences for ownership-revoking
  changes. Opaque write-capable tools, including shell, are denied to admitted
  workers unless supported by the policy; this is intentionally not unrestricted
  worker shell execution.
- Explicit independent reviewer membership, structured findings and board
  revisions, self-review prevention and a three-correction-cycle limit.
- Factory Lead/child cards, bounded/redacted tool-input previews, selected-child
  controls, detail scrolling, structured progress/delivery states, task ownership,
  dependencies and reviews. Open team boards without task worktrees are visible;
  closed generations are filtered.
- Post-commit `team.board.updated` invalidation and public OpenAPI/SSE contract.

Plans, decisions, sources, scope and acceptance criteria remain under
`plan/team-collaboration/`. The six-capability roadmap is not replaced by this
record; passing unit/integration tests does not establish live-provider
reliability or every integrated acceptance scenario.

## Files changed

- `crates/rally-tools/src/host.rs`, tool registry/capability/file-access guards,
  subagent spawn/control/team tools, file tools and related schemas/tests.
- `crates/rally-core/src/team.rs`, host, inbox, session, coordinator, restart,
  runner, bus, and the scripted-provider
  `tests/team_collaboration_runtime.rs`.
- `crates/rally-storage/src/projector.rs`.
- Factory projection in `crates/rally-backend/src/rally_factory.rs`;
  server wire/SSE contract and `assets/openapi.json`.
- `crates/rally-tui/src/api/types.rs`, `app/factory.rs`,
  `app/factory_tests.rs`, `app/fleet_tests.rs`, `ui/factory_view.rs`.
- Durable design/implementation/roadmap documents in `plan/team-collaboration/`.

## Verification

Command from `wt/team-messaging`, retaining the default target directory:

```sh
CARGO_BUILD_JOBS=2 TMPDIR=/var/tmp/rally-tmp \
  cargo test --workspace --no-fail-fast -- --test-threads=1
```

Result: **230 successful suite summaries, 4,037 passed, 0 failed, 14 ignored**.
No test-name filter or new skip flag was used. The log is
`/var/tmp/rally-tmp/team-integrated-workspace-09.log`.

`workers_consume_peer_messages_to_finish_a_scoped_task` passed. It drives
the real coordinator/tool registry with a scripted provider: a worker asks a
peer, consumes its reply, performs scoped artifact operations, and the Lead
inspects the result. It is not a live-provider measurement. Child creation and
generation setup use core APIs, so this test alone is not spawn-tool,
cancellation or restart end-to-end proof.

Earlier verification attempts failed compilation across tools/core/TUI and
then exposed runtime policy, wire decoding, snapshot and fixture errors.
Owners corrected those failures before the successful full rerun; no failing
target was skipped to obtain this result. Static diff checks also passed.

## Remaining validation boundaries

- Build the validation release binary and record its exact path for the human.
- Exercise the integrated factory UI with a scratch tmux PTY, asserting rendered
  content, scrolling and selected action targets.
- Validate a live collaborating team and the complete review/correction and
  recovery scenarios before claiming production reliability.
- Keep the separate credential-pool scheduler branch/release distinct: this
  team's workspace result does not verify unmerged code from another worktree.
- Follow human validation, commit/PR/merge and main-checkout installation gates.
