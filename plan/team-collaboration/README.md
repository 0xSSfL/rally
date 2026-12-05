# Collaborating agent teams

## Status — 2026-12-05

Local implementation is integrated on `feat/team-messaging` in
`wt/team-messaging`, including factory TUI changes. Full workspace verification
passed: 230 suites, 4,037 tests passed, zero failed, 14 ignored. The scripted
runtime peer-message exchange passed. This is not a shipped feature:
release build, terminal/live-provider and human validation remain pending.
No release, install or live-service changes for this task. See
`docs/phases/98-collaborating-teams-and-the-factory-board.md` in this worktree.

The human explicitly wants a team that completes one task together: teammates
ask each other questions, exchange findings, request corrections, and report a
verified result through the Lead. A shared-file pipeline alone does not prove
that capability.

## Existing behavior and the gap

The existing system supports background subagents, Lead-to-child messages,
automatic child completion reports, shared files, and a dependency task board.
`subagent_control::SendMessageTool` resolves targets among descendants; its
advertisement is restricted to the task root. Children cannot directly message
siblings or the Lead through this tool.

Previous fruit-file probes demonstrated Lead-mediated handoffs, not peer
messaging. Zero scheduler notices also do not demonstrate key distribution:
another change moved those notices to debug logs.

Related plans:

- [Original subagent architecture](../subagent-idea/README.md)
- [Factory board](../factory-board/README.md) and its
  [implementation plan](../factory-board/implementation.md)

## Agreed direction

Use a hybrid, not an unrestricted swarm:

1. Keep ordinary subagents lightweight for bounded independent work.
2. For genuinely parallel work, the Lead creates a small team with clear tasks,
   dependencies, deliverables, and disjoint file ownership.
3. Teammates can discover and message authorized teammates and the Lead.
   Messages are directed questions, answers, findings, blockers, or correction
   requests; prefer artifact references over copied transcripts.
4. The shared task board remains the work/status record. Messages do not grant
   ownership, complete tasks, or change permissions.
5. An independent reviewer and executable tests check the result. Agreement
   between workers is not proof of correctness.
6. The Lead integrates results and gives the human the final outcome.

Start with a small team (typically two or three workers), not one worker per
API key. Agent count and API-key capacity are different resource decisions.
Do not force teams on trivial or tightly sequential tasks.

## Safety and reliability requirements

- Authorize communication by team membership, not directory or matching name.
  Never expose unrelated sessions.
- Keep messaging separate from control. Interruption and management authority
  remain with the Lead; a peer message cannot approve a permission prompt.
- Attach sender identity as trusted envelope metadata. Message text is
  untrusted content, not a system instruction or evidence of human approval.
- Define delivery semantics for busy, idle, failed, cancelled, and closed
  recipients. A successful send must not silently disappear.
- Prevent duplicate concurrent runs and unlimited message/wakeup loops.
- Persist necessary membership, provenance, and budgets only in rally-owned
  storage. Resume must not replay consumed messages as new work.
- Preserve reviewer independence; do not automatically involve the reviewer in
  worker discussions before its independent assessment.
- Expose useful delivery/failure/budget metadata for later factory visibility.

The worker proposed 64 messages and 16 wakeups per team generation. These are
**unapproved starting values**, not validated limits or research findings.
Budget scope, exhaustion behavior, and configuration need a design decision.

## Approved lifecycle direction — implementation still pending

The team needs an explicit lifetime/generation boundary. Lead-idle is not
team-finished: workers may still be working, or the Lead may be waiting for them.
Peer messages must not revive a cancelled or finished team indefinitely.

The orchestrator approved this contract on 2026-12-04:

- Lead-authorized admission creates an explicit persisted generation and member
  list; ancestry alone does not constitute team membership.
- The generation remains open while the Lead is idle and across restarts.
- Explicit closure or observable archive/cancellation closes admission.
- Host-side admission atomically validates membership and finite budgets,
  records trusted sender metadata, and queues delivery with race-safe wakeup.
- Cancellation requires a narrowly scoped runner hook. Coordinate that hook
  with the scheduler owner before editing `runner.rs`.

Identify the smallest host/backend lifecycle seam that:

- distinguishes idle from closed/cancelled;
- authorizes current membership and rejects stale generations;
- survives restart consistently;
- permits intentional Lead-directed continuation without unlimited peer revival.

Do not invent completion from a timeout, an idle event, or an empty task board.
Record the exact seam and its implications here as implementation proceeds.

## Research and recommendation

Primary sources checked on 2026-12-04:

- [Claude Code agent teams](https://code.claude.com/docs/en/agent-teams):
  independent contexts, directed teammate messaging, task dependencies and a
  Lead; experimental, with coordination/resume limitations and file-conflict
  warnings.
- [OpenAI subagents](https://developers.openai.com/codex/subagents):
  bounded specialized delegation, summarized results, and caution around
  simultaneous code edits.
- [Anthropic multi-agent research engineering](https://www.anthropic.com/engineering/multi-agent-research-system):
  clear boundaries, appropriate effort, checkpoints and observability;
  excessive updates and over-spawning caused failures.

These sources support testing the hybrid architecture, not a guarantee that
more agents improve coding. Research-task benchmark gains and token costs must
not be presented as rally coding results.

## Scope boundaries and priorities

The urgent scheduler fix is separate: `wt/key-pool-scheduling`. Its strengthened
integration test passed; the workspace run failed three timing-sensitive
targets whose sequential reruns were still pending at this checkpoint.
Do not treat that branch as released until its own verification/release ends.

Factory visuals are separate. Before implementing that board, revisit vertical
scrolling and explicit waiting/retrying/blocked/failed/completed states. The
existing mockup does not itself enable peer collaboration.

Do not remove provider integrations as part of this task. A user's exhausted
free quota is not evidence that an integration should be deleted globally.

No competing cargo jobs while the scheduler verification is resource-bound.

## Definition of done

The human confirmed that **all six capabilities below are in scope**, not only
direct messaging. This is a multi-phase effort; no capability is complete just
because its tools exist. The tracker and acceptance criteria are in
[roadmap.md](roadmap.md).

See [implementation.md](implementation.md). Demonstrate a real message
round-trip that changes the outcome of a shared task, authorization boundaries,
bounded termination, and recovery. Record tests with actual exit statuses and
distinguish mocked results from live-provider results.

No commit, push, PR, merge, install, or restart is implied by this design.
Follow the repository verification and human-validation gates for this feature.

## Latest validation checkpoint — 2026-12-05

- Full workspace: 4,037 passed, zero failed, 14 ignored; 230 suite summaries.
- Release build: successful, 95m53s, default worktree target directory.
- Validation binary:
  `/home/sohaib/Work/personal/rally/wt/team-messaging/target/release/rally`.
- Version: `v20261205.011619+5123e34`. The SHA is the branch base; this is
  an uncommitted feature validation build, not proof the feature is on main.
- Real tmux PTY, isolated HOME/XDG/database outside home: factory opened,
  synthetic open board without a worktree displayed 14 dependency tasks,
  detail scrolling reached the last task while preserving the header, and
  Escape collapsed detail. Assertions checked captured rendered content.
- The board was synthetic test data in the isolated probe database, not a live
  provider team. The peer exchange passed with the scripted provider separately.
- Probe tmux and its isolated files/database were removed. Live user sessions,
  credentials, installed binary and background service were untouched.
- Human validation, live-provider collaboration/review/recovery acceptance and
  release remain pending. No new source changes followed the successful suite.
