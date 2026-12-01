# Phase 89 — the reviewer closes the loop

## What was done

F1 decided *whether* a team is warranted, F2 decided *who staffs it*. F3 makes the team check its
own work, without sibling chat (decision 3) and without a second loop engine (decision 11).

**1. The ladder reaches the Lead.** `ToolHost::subagent_ladder(session_id, model)` with a default
`Ok(vec![])` returns ready-formatted lines, so `rally-tools` needs no dependency on
`rally-core::ladder`. `CoreHost` builds them from the session's model, the location catalog, the
folded `subagent_models` allowlist and any `subagent_ladders` override, and formats each rung as
`"<model> — $<in>/$<out> per M tok — <lookup|bounded|focused>"`. A new child's brief gains:

```
Legal cheaper models for a helper (cheapest first; a hint, not a rule — choose the cheapest that
can do the job, never above your own model's price):
- <rung>
- <rung>
```

Every failure — no location, no catalog, no rung, a host error — yields an empty ladder, and an
empty ladder leaves the prompt byte-for-byte unchanged. Follow-up children never get one. The hint
can therefore cost a spawn nothing.

**2. The verdict is machine-readable.** `crates/rally-core/src/reviewer.rs` exports
`Verdict::{Approve, Block { blocking }}`, `Blocking { path, line, issue }`, `parse(&str)` and
`blocking_lines(&[Blocking])`. `parse` takes the outermost `{`…`}` slice, so a reviewer that wraps
its answer in prose or a code fence still parses, and returns `None` for anything it cannot read:
guessing here would silently approve work. A `block` with no usable finding is `None` for the same
reason — a block must say what blocks.

**3. It surfaces on the completion notice.** When a settling child's agent is `reviewer` and the
outcome is `Completed`, `Settlement::commit` reuses the existing `last_assistant_after` query and
passes the text through `with_verdict`, which appends either `REVIEWER_APPROVED` or

```
REVIEWER_BLOCKED:
- src/x.rs:40 — <issue>
- src/y.rs — <issue>
```

to the notice body. Every other child, and every unparseable reply, keeps today's body exactly.
No new event, no `JobRecovery` change, no `goal.rs` change, no OpenAPI regeneration.

**4. `send_message` starts a finished child.** While wiring the resume path the agent found a real
bug: `send_message` passed `Some(true)` (resume/start) for **every** target, without ever asking
whether the child was running — so a steer into a live child could wake it a second time, and the
caller could not tell which had happened. It now asks `host.subagent_running` first:
running → `session_prompt(target, text, None)` and `"delivery": "steered"`;
finished → `session_prompt(target, text, Some(true))` and `"delivery": "resumed"`. The schema and
the tool description state the field.

This is what makes a blocked round possible: the Lead takes the `REVIEWER_BLOCKED` paths, addresses
the owning child by name, and that child starts again in its own session with its own context —
no new spawn, no sibling chat.

**5. Texts.** `assets/prompt/subagent/reviewer.txt` is the reviewer's operating brief: read the
diff and the files around it, report only blocking issues with path, line and one sentence, finish
with exactly one JSON object, block when the tests fail or the evidence is missing. The `subagent`
description gains one line stating that a reviewer is staffed from a different provider when one is
available.

## Files changed

- `crates/rally-tools/src/host.rs` — `ToolHost::subagent_ladder` (default `Ok(vec![])`).
- `crates/rally-core/src/host.rs` — `CoreHost::subagent_ladder`, `ladder_lines`, `price`, one test.
- `crates/rally-tools/src/tools/subagent.rs` — `LADDER_BRIEF_INTRO`, `ladder_note`, the new-child
  lookup in `execute`, four tests; the reviewer staffing line in `description`.
- `crates/rally-core/src/reviewer.rs` — **new**: `Verdict`, `Blocking`, `parse`, `blocking_lines`,
  13 tests.
- `crates/rally-core/src/lib.rs` — one line, `pub mod reviewer;`.
- `crates/rally-core/src/subagent_report.rs` — `with_verdict`, wired into `commit`'s body, one test.
- `crates/rally-tools/src/tools/subagent_control.rs` — `send_message` asks `subagent_running`,
  `delivery` field, resume fix, one test.
- `crates/rally-tools/schemas/subagent_control_send_message.json` — `delivery`, resumable wording.
- `crates/rally-tools/tests/subagent_control.rs` — updated for the new result shape.
- `assets/prompt/subagent/reviewer.txt` — **new**, not yet loaded.

## Design notes worth keeping

- **`Vec<String>`, not ladder types, across the seam.** The tool crate formats nothing and knows
  nothing about rungs; `rally-core` owns the shape. If the ladder is ever reworked, the brief text
  is the only contract.
- **An unparseable verdict is not an approval.** Silence leaves the body untouched, so the Lead sees
  the reviewer's prose and has to read it — which is the safe failure.
- **The verdict rides the notice, not a new event.** Adding an event would have meant schema,
  `assets/openapi.json` and `generated.rs` (decision 9); the notice already reaches the Lead.

## Tests run and results

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core reviewer
```
13 passed; 0 failed (357 filtered out).

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core host
```
7 passed; 0 failed (363 filtered out) — includes `ladder_lines_are_priced_and_lowercased`.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core subagent
```
`subagent_report` 4 passed, plus the other subagent targets; 0 failed.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools subagent
```
43 passed; 0 failed (306 filtered out) — includes `a_new_child_is_briefed_with_the_model_ladder`,
`an_empty_ladder_leaves_the_brief_unchanged`, `a_failing_ladder_never_blocks_a_spawn`,
`ladder_note_renders_one_bullet_per_rung`.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools --test subagent_control
```
12 passed; 0 failed — includes `send_message_resumes_a_finished_child_and_steers_a_running_one`.

```
TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast -- --test-threads=4
```
228 test targets: one failure, `rally --test e2e :: run_stopped_by_a_signal_cancels_and_exits_at_once`,
where the `BG_SHELL` case took **2.04s** against its 1.9s shutdown budget. The machine was carrying
three unrelated cargo jobs at load average 19+, so the run was repeated in isolation once the
contention eased:

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally --test e2e -- --exact run_stopped_by_a_signal_cancels_and_exits_at_once
```
4 runs, 4 passes, none of them reporting a "took" line (i.e. each finished inside the 1.9s budget).
The test spawns the `rally` binary and signals it; it exercises no code this phase touches, and it
had failed the same way on the first suite run before F2 and F3 existed. It is a wall-clock SLO
that is sensitive to host load, not a regression.

```
TMPDIR=/var/tmp/rally-tmp cargo check -p rally-core -p rally-tools
```
exit 0; only pre-existing unused-dependency warnings.

The workspace run for F1 + F2 + F3 together is recorded with this branch's PR.

## Still open (deliberately)

- **No prompt asset is loaded yet.** `triage.txt`, `staffing.txt` and `reviewer.txt` exist and
  nothing reads them; the lead model currently learns these rules only from the tool descriptions.
- **No consumer passes `subagent_ladders`** into anything except `CoreHost::subagent_ladder`, which
  does read it — so the override works, but no test drives it through config end to end.
- **No code picks the reviewer's model.** The description states the rule; the choice is the Lead's
  via the `model` field and the ladder.
- **The loop has never been driven end to end**, through a real blocked round and a re-review.
- Phase B step 3 remains open: nothing user-facing says a team needs
  `experimental.subagent_depth: 2`.
