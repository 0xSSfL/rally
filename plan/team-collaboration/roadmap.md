# Complete collaborating teams — six-capability roadmap

Scope confirmed by the human on 2026-12-04. This is the continuation tracker,
not a statement that the features are shipped.

## Delivery update — one coordinated implementation pass

The human subsequently requested all six capabilities be implementation-ready
before the feature's integrated test/build and hands-on validation, rather than
stopping after messaging. This does not waive verification or mean completion
is guaranteed. Keep every unmet acceptance criterion visible as a blocker.

Current ownership:

- Core agent (GPT-6-Luna, high): durable team admission/delivery/lifecycle,
  small-team runtime limits, independent review/correction orchestration and
  core recovery fixtures.
- Tools agent (GPT-6-Luna, high): messaging/discovery tools, host contracts,
  task dependencies and enforceable ownership, tool-level regression fixtures.
- Factory agent (GPT-6-Luna, high): board rendering, scrolling, truthful state
  visibility and TUI fixtures, in `wt/factory-board`.
- Parent: plans/documentation, cross-owner interface decisions, integration,
  verification and release.

No new feature builds/tests until implementation owners are ready, per the
human's instruction. Already-running scheduler verification is separate.
Integrate the factory branch with messaging and the verified scheduler changes
before claiming combined verification. Run tests and fix failures, then hand
over one exact validation binary path. Do not claim that advisory ownership,
mock delivery, idle status or worker consensus satisfies stronger guarantees.

## Priority and delivery order

1. Finish the separate credential-pool scheduler verification and release.
2. Implement team admission, lifecycle and bounded directed messaging.
3. Enforce ownership/dependencies and resource-aware small-team admission.
4. Prove the independent review/correction loop and restart/cancel recovery.
5. Implement the factory view against the actual lifecycle/status contract.
6. Run an end-to-end acceptance task exercising all six capabilities together.

Individual phases may be reviewed independently. Do not run competing cold
builds on the constrained development machine or mix scheduler code into the
messaging branch. Each shipped phase needs its own phase record.

## Capability tracker and release criteria

### 1. Small teams

Current: spawning and triage guidance exist; policy effectiveness is unverified.

- [ ] Keep trivial tasks solo and select teams for genuinely parallel work.
- [ ] Default to a small team; propose two or three workers, with configurable
  upper bounds and explicit human override rather than a universal hard cap.
- [ ] Bound active workers, nested spawning and total effort; define behavior
  when provider, memory, or build resources are saturated.
- [ ] Regression tests demonstrate solo/team decisions and admission limits.

More credentials do not justify more workers. A model can recommend a team,
but runtime admission must enforce the configured limits.

### 2. Ownership and dependencies

Current: board dependencies and advisory path claims exist.

- [ ] Define enforceable write scopes, including unclaimed files, overlapping
  directories, path normalization, symlinks, and claim expiry/renewal.
- [ ] Cover every supported write path, including shell/plugin tools, or
  explicitly document limitations instead of claiming complete enforcement.
- [ ] Enforce dependent-task eligibility and exclusive task ownership.
- [ ] Provide an intentional ownership-transfer/conflict-resolution path.
- [ ] Test simultaneous claims and conflicting writes; no silent overwrite.

Do not confuse task claiming with filesystem write isolation. Choose
worktree isolation, sandbox enforcement, or a defensible combination before
advertising that conflicting edits are prevented.

### 3. Useful direct messages

Current: Lead controls work; peer messaging implementation assigned but not
verified.

- [ ] Same-team member discovery, directed peer and Lead replies.
- [ ] Trusted provenance, correlation, clear delivery errors, bounded wakeups.
- [ ] Demonstrate A asks B, B replies, A uses the information and completes work.
- [ ] Reject unrelated teams, stale memberships, self-loops and privilege claims.
- [ ] Keep status chatter and transcript copying out of the normal protocol.

Detailed implementation: [implementation.md](implementation.md).

### 4. Independent verification

Current: reviewer support and tests exist; full live correction loop unverified.

- [ ] Give the reviewer the actual diff/artifacts, constraints and test evidence.
- [ ] Keep initial review independent of worker consensus and promotional claims.
- [ ] Route actionable findings to the responsible owner; reviewer does not
  silently repair the implementation it is judging.
- [ ] Bound repair rounds and escalate unresolved findings to the human.
- [ ] Require integration tests and final verification before reporting done.
- [ ] Live test includes an intentionally detectable defect, a reviewer finding,
  owner correction, rerun and final verdict. Document failures, not only PASS.

### 5. Bounded operation and recovery

Current: cancellation and durable task state exist; whole-team guarantees
remain incomplete.

- [ ] Persist generation, membership, task state, message provenance/delivery
  state and finite budgets in rally-owned storage.
- [ ] Distinguish Lead idle, waiting, cancelled and team closed.
- [ ] Cancellation stops eligible work and prevents peer resurrection.
- [ ] Restart restores valid state without duplicate drains or replaying
  consumed work; specify crash-during-delivery semantics.
- [ ] Handle crashed workers, expired claims, blocked tasks and exhausted
  budgets with visible recovery/escalation paths.
- [ ] Test shutdown/restart, concurrent delivery, exhausted budgets and
  partial failures; do not infer recovery from persistence alone.

### 6. Visible factory progress

Current: basic views exist; replacement board is designed, not implemented.

- [ ] Lead card and child cards show current work and selected message target.
- [ ] Distinguish running, waiting, retrying/rate-limited, blocked, failed,
  cancelled and completed using real lifecycle data.
- [ ] Show dependencies, ownership conflicts, review findings and relevant
  message delivery status without dumping full conversations.
- [ ] Provide scrolling/selection visibility for teams larger than the screen.
- [ ] Handle no agents, missing data, reconnect/stale data and narrow terminals.
- [ ] Preserve existing controls and validate with rendering tests and a real
  tmux PTY probe; key presses alone are not evidence.

Build from [the factory design](../factory-board/README.md), revising its
explicit no-scroll scope and any missing status requirements before coding.
Do not invent statuses from prose or introduce polling where existing events
suffice.

## Integrated completion gate

### Static-audit blockers — implementation not ready

The core owner found these gaps after the initial interface-alignment round.
No test/build was authorized by this audit. Owners must close them before
claiming the six capabilities complete:

- [ ] Actual agent-consumed A→B→A conversation, not manual inbox promotion.
- [ ] Roll back/retire members and reservations when initial spawn/admission
  or prompt fails.
- [ ] Recover committed-but-not-woken queued team messages after restart.
- [ ] Release owned tasks on failed settlement as well as user cancellation.
- [ ] Atomically reserve spawn/member capacity and reconcile retired counts.
- [ ] Fence authorization through the actual filesystem mutation against
  concurrent release/transfer; a pre-write DB check alone has a TOCTOU race.
- [ ] Persist structured reviewer findings and bounded repair rounds; reconcile
  reviewer admission rules across tools and core.
- [ ] Project teams without a task worktree, distinguish generations, and expose
  real team claims so factory invalidation changes the visible snapshot.

Core owns lifecycle/storage/backend/review recovery; tools owns guarded file
execution and tool admission contracts, coordinated with core. Factory owns
rendering compatible projections. These are not waived by the desired
single-pass delivery or by static `git diff --check`.

- [ ] One realistic task uses bounded team selection and disjoint owners.
- [ ] A dependency blocks correctly and later unblocks.
- [ ] Teammates exchange useful direct messages and consume the answers.
- [ ] An independent reviewer finds an issue and the owner fixes it.
- [ ] Cancellation/restart scenario demonstrates the specified recovery.
- [ ] Factory accurately displays transitions and permits human steering.
- [ ] Artifact correctness, tests, elapsed time and available cost/request
  measures are recorded; compare with a solo baseline where practical.
- [ ] Whole workspace passes, phase records are written, human validates,
  and release provenance is verified after merge/build/install.

Until these gates pass, report per-capability status honestly: proposed,
implemented, tested in isolation, live-tested, or released. Do not label the
whole team system complete based on a single successful message exchange.
