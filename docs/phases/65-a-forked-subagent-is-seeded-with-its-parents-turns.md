# Phase 65 — a forked subagent is seeded with its parent's completed turns

Phase A of `plan/subagent-idea/subagent-teams.md`. A child session started with nothing, so the
Lead re-typed context on every dispatch — and the `AGENTS.md` rule "every brief is
self-contained" exists only to compensate for that. `subagent` now takes
`context: "fresh" | "fork"`; `fork` copies this session's **completed** turns into the child's
first message.

The phase also introduces the delegation **seam** the plan asks for, so a later out-of-process
backend (Codex, Claude Code) is one trait impl rather than a second hardcoded branch.

## What was built

**The seam.** `crates/rally-tools/src/tools/subagent_backend.rs` (new) holds the three roles the
plan calls a seam — a definition, providers, a consumer:

- `trait Backend { fn name(&self) -> &str; async fn dispatch(&self, ctx, req: Dispatch<'_>) -> Result<Child, ToolError> }`
- `InProcess` (`"in-process"`) and `InProcessFork` (`"in-process-fork"`), as two statics. No
  registry, no config table, no plugin loader — the plan is explicit that two `match` arms are
  enough until there is a third backend.
- `Dispatch` carries exactly the arguments today's inline code built for `session_create` and
  `session_prompt`: parent session id, description, agent, resolved model, `existing`, prompt,
  `resume`, `seed`. `agent` is the **raw** `input.agent`, not the resolved id, because that is
  what `session_create` has always received; mirroring it is what makes `InProcess` byte-for-byte
  today's behaviour.

**The seed.** `Seed::Fresh` is the old one-line prefix; `Seed::Fork { transcript }` wraps the
rendered turns in `<parent-transcript>…</parent-transcript>` followed by
`You are a subagent. Continue from the transcript above and do the task below.` and
`<task>…</task>`. An empty transcript falls back to the fresh prefix rather than sending an empty
`<parent-transcript></parent-transcript>` block.

**The boundary, and why the boundary alone was not enough.** `history::load` does **not** exclude
the in-flight turn: during a parent turn the stored window already holds the current user message,
any completed tool-call steps (`finish: ToolCalls`) and a partial assistant (`finish: None`). So
the renderer cuts explicitly at the **last assistant message with a terminal `finish`**
(`Stop`, `Length`, `ContentFilter`, `Error`, `Unknown` — `ToolCalls` ends a step, not a turn),
which drops the in-flight turn's own user message and partial steps with it. With no completed
turn at all, only leading non-turn context is kept (a compaction checkpoint).

`CoreHost::session_transcript` reads with `Boundary::Model(&parent.model)`, falling back to
`Boundary::Local` when the parent has no model. `Model` is what the parent's own runner reads with
(`runner::history_for_runner`, `runner.rs:1594`), so a native compaction only replays on the model
that produced it and the child inherits exactly the view the parent would send. `Local` keeps
local summaries and never replays a native window nobody can verify, rather than failing the fork.

**The follow-up rule.** `plan(context, existing)` is a pure function: an existing child is
`FollowUp` whatever `context` says, because it already holds its own history. It is tested as a
pure function rather than through a host.

## Known gaps, recorded deliberately

**A native compaction is seeded as its summary, not its window.** `lower.rs:377-395` returns the
verbatim `native.messages` window for the parent; the seed always renders `summary`. The seed
becomes the child's first *user message text*, and a provider-signed window cannot be injected as
text. Pinned by `native_compaction_still_renders_its_summary`, so the gap is visible rather than
accidental.

**`docs/spec/04-tools.md:835` and `docs/spec/03-session-agent-loop.md:1039` still quote the old
`DESCRIPTION`.** Those files are verbatim quotes of upstream opencode's own text (the header of
`04-tools.md` says so), so they should keep upstream's wording and are left alone on purpose.

## Files changed

- `crates/rally-tools/src/tools/subagent_backend.rs` (new, 223 lines) — the `Backend` seam, the two
  in-process impls, and the pure renderers `fresh` / `fork_text` / `seed_text` / `render` /
  `transcript`, plus the `completed` cut.
- `crates/rally-tools/src/tools/subagent.rs` — `Context`, `Input.context`, `Plan` and `plan()`, and
  the `execute` block between `running` and `JobRecovery` replaced by
  `plan → optional transcript → Dispatch → backend.dispatch`. The depth check, `agent_resolve`,
  the primary-mode refusal, `super::assert`, model resolution, the agent/model switch and the
  `JobRecovery` ordering are untouched: the seam wraps the two session calls, it does not replace
  the authority checks. `DESCRIPTION` changed on one clause only, because it would otherwise be
  untrue.
- `crates/rally-tools/schemas/subagent.json` — `context`, optional, `enum ["fresh","fork"]`,
  `default "fresh"`; `required` unchanged.
- `crates/rally-tools/src/tools/mod.rs` — register the module.
- `crates/rally-tools/src/host.rs` — `session_transcript`, **with a default impl**
  (`Err(unsupported("transcripts"))`), so every other `ToolHost` impl keeps compiling.
- `crates/rally-core/src/host.rs` — the `CoreHost` impl: boundary choice, `history::load`,
  `transcript`.
- `crates/rally-tools/src/tests.rs` — `MockHost` gains `session_get`, `session_create`,
  `session_prompt`, `session_transcript` and `agent_resolve`, recording the calls each test
  asserts on, plus the four end-to-end tests above.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools subagent` — **18 passed, 0 failed**
(13 in `tools::subagent::tests`, the 4 new end-to-end tests in `tests.rs`, plus the pre-existing
`tests::subagent_model_failures`).

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools --lib` — **312 passed, 0 failed**.

The arithmetic, measured rather than assumed: this branch is cut from `main` at `053676a`, which
has 298 tests in this lib target. Phase A replaces 3 tests in `tools::subagent::tests` with 13 and
adds 4 end-to-end tests in `tests.rs`, so 298 + 14 = 312.

`main` has since moved to `c017f3e` (59–63 landed). The only change it made under
`crates/rally-tools/` is Phase 59's 4 `write` lock tests appended at the **end** of `tests.rs`
(line 942 onward), while Phase A's additions end around line 466 — disjoint regions, so the rebase
merges cleanly. After rebasing, the expected count is **316** (312 + Phase 59's 4).

New, in `subagent.rs`:

- `fork_renders_transcript_and_task` — the wrapper, both delimiters and the `<task>` block; and
  `render` from messages equals `transcript` then `fork_text`.
- `fresh_keeps_todays_prefix` — `context` omitted and `"fresh"` both produce the old string
  **byte for byte**, and an empty or whitespace transcript falls back to it.
- `empty_transcript_falls_back_to_fresh` — no completed turns, including an in-flight turn alone,
  never yields an empty `<parent-transcript>` block.
- `transcript_keeps_only_assistant_text` — reasoning and tool parts are dropped.
- `transcript_drops_the_in_flight_turn` — a parent mid-turn: the in-flight user message, its tool
  step and its partial assistant are all excluded, the completed turn before it is kept.
- `transcript_renders_a_compaction_checkpoint` — a window starting at a checkpoint keeps what the
  parent compacted away, and a first-turn parent keeps only the checkpoint.
- `native_compaction_still_renders_its_summary` — pins the deliberate gap above.
- `follow_up_never_reseeds` — `plan(Fork, existing = true) == FollowUp`, and the renderer agrees.
- `context_parses_from_input` — omitted, `"fresh"`, `"fork"`, and an invalid value rejected.
- `schema_declares_context` — the enum, the default, and that `required` did not change.

End to end, in `tests.rs`, against a `MockHost` that now records `session_create`, `session_prompt`
and `session_transcript` calls (it previously inherited the `unsupported(...)` defaults, so no
subagent test could run at all):

- `subagent_fork_seeds_the_parent_transcript` — `context: "fork"` prompts the child exactly once,
  with a text that contains the parent transcript, both `<parent-transcript>` delimiters and the
  task; and the parent's transcript is read exactly once, from the parent session.
- `subagent_without_context_keeps_the_fresh_prefix` — no `context` key produces
  `fresh(prompt)` byte for byte, and never reads a transcript.
- `subagent_follow_up_never_reseeds` — `sessionID` plus `context: "fork"` prompts with the bare
  task, creates no session, and reads no transcript.
- `subagent_hands_the_backend_the_old_arguments` — the regression guard the plan asks for:
  `session_create` receives the parent id, the description as title, the **raw** input agent (not
  the resolved id) and `None` for the model; `session_prompt` receives the fresh prefix and
  `Some(false)`, i.e. admitted without waking.

`cargo check -p rally-tools -p rally-core --all-targets` — no errors; only pre-existing warnings
(unused workspace deps, and an unused `rally_core::runner::Engine` import in `tests/failover.rs`),
none in a file this phase touched.

Nothing committed, pushed or PR'd — pending human validation.
