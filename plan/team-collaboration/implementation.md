# Collaborating teams — implementation and verification plan

Status: planned; no peer-messaging implementation or test pass claimed.
Design: [README.md](README.md).

## 1. Resolve the lifecycle contract

- [ ] Trace existing inbox delivery, `session_prompt`, active-run detection,
  parent completion reports, cancellation, and session resumption.
- [ ] Choose an explicit team membership/generation and closure contract.
  Document it in the design before implementation.
- [ ] Choose finite message/wakeup budgets and explain their reset/exhaustion
  behavior. Do not silently recycle the budget when an agent goes idle.
- [ ] Confirm whether this needs a host/backend seam and assign file ownership
  before touching files owned by another task.

Likely entry points: `crates/rally-tools/src/tools/subagent_control.rs`, its
schemas and tests, `ToolHost` session methods, and team/subagent prompts.
Exact files beyond those require tracing, not assumption.

## 2. Implement the smallest authorized messaging path

- [ ] Discover only authorized team members, with unambiguous names/session IDs.
- [ ] Support worker-to-worker and worker-to-Lead directed messages.
- [ ] Preserve existing Lead descendant controls without granting peers control.
- [ ] Attach trusted provenance and correlation needed for replies.
- [ ] Make busy delivery and idle continuation explicit, race-safe and bounded.
- [ ] Reject self-loop, foreign-team, stale-generation, closed/cancelled and
  exhausted-budget deliveries with actionable errors.
- [ ] Preserve independent review and permission boundaries.
- [ ] Update prompts and tool descriptions; remove misleading claims about
  capabilities that are not yet implemented.

## 3. Deterministic acceptance tests

- [ ] Lead assigns two workers bounded, distinct responsibilities.
- [ ] Worker A asks worker B for information A was not given.
- [ ] B receives A's message and replies to A.
- [ ] A consumes the reply and produces the correct deliverable.
- [ ] Lead receives completion and reports the verified task outcome.
- [ ] Assert actual message provenance and receipt, not just final shared files
  or the model claiming that it sent a message.
- [ ] Prove outsiders cannot discover or address this team.
- [ ] Prove message text cannot spoof identity, approval or control authority.
- [ ] Cover duplicate names, busy/idle delivery races, multiple simultaneous
  sends, archived sessions, cancellation, budget exhaustion and restart.
- [ ] Verify no endless peer wakeups after task/team closure.

## 4. Verification and live probe

- [ ] Run relevant tools/core tests with preserved exit codes.
- [ ] Orchestrator reviews the diff and runs the full workspace suite.
- [ ] Test the built feature in a scratch tmux PTY outside the home directory.
  Assert on messages delivered and completed artifacts, not key presses alone.
- [ ] Run a small task requiring a peer answer and at least one correction.
  Record elapsed time, correctness, requests/tokens when available, and whether
  the team actually improved on a solo baseline.
- [ ] Clean up only the exact probe sessions/artifacts using supported APIs;
  preserve real user sessions and credentials.

Do not equate successful delivery with task success. Do not equate a synthetic
test with reliability on a live provider.

## 5. Documentation, validation and release

- [ ] Update this plan's status honestly as implementation and verification land.
- [ ] Update `context.md` if the architecture changes and user-facing docs if
  new behavior/settings need explanation.
- [ ] Write one new `docs/phases/NN-slug.md` record after verification; never
  rewrite historical phase entries or resurrect a phase index.
- [ ] Build and hand the exact validation binary path to the human.
- [ ] Commit/push/open PR/merge only after this feature's required approval.
- [ ] After merge, build from updated main and atomically install the correct
  binary. Verify version and warn before any disruptive service restart.

## Work allocation

- Parent: conversation, scope decisions, this plan, review, whole-workspace
  verification, phase record and release.
- Implementation agent: bounded messaging/lifecycle code and regression tests
  after the lifecycle design is resolved.
- Scheduler owner: separate worktree and files. Do not mix its credential pool
  changes into this branch or start competing builds.
