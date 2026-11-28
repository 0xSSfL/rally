# Phase 72 — Phase C: control tools turn the Lead into a manager

Phase C of `plan/subagent-idea/subagent-teams.md`. Four tools let a Lead see, steer, interrupt and
wait on its own subagent subtree: `list_agents`, `send_message`, `interrupt_agent`, `wait_agent`.

## What landed

- **`list_agents`** — breadth-first walk of `ToolHost::session_children` from the caller, caller
  excluded, with a `seen` set that cannot hang on a cyclic host. Reports `running` (count of
  `subagent_running` answers), `limit` (`experimental.subagent_max_active`, default `8`, the same
  default `subagent` uses), and one `{name, sessionID, agent, model, status, directory}` record per
  descendant. `status` is `running` or `idle`.
- **`send_message`** — resolves `target` by `SessionSummary.name` or raw session id among
  descendants only, then calls `session_prompt(id, text, Some(true))` to steer or resume. Unknown,
  non-descendant and ambiguous targets are refused with a typed `ToolError` naming the target.
  An ambiguous name is refused rather than guessed: Phase B only guarantees name uniqueness among
  siblings, so two branches can legitimately share one.
- **`interrupt_agent`** — same resolution, then `session_interrupt(id)`. The host stops the current
  turn only; the target's inbox is deliberately left alone.
- **`wait_agent`** — subscribes to the host's event bus and waits for a `session.inbox.delivered`
  envelope whose `sessionID` is the **caller's**. Returns `{"status":"delivered","sessionID":…,
  "inboxID":…}`; on timeout returns a **successful** `ToolResult` with `{"status":"timeout"}`,
  not an error, so the model can decide to end its turn. Cancellation via `ctx.cancel` returns
  `ToolError::interrupted()` through the registry's existing select. `timeout_ms` is bounded
  10_000–3_600_000 with a 60_000 default, both in the schema and at runtime. A host without a bus
  returns the benign timeout result rather than a capability error.

All four tools require the caller to be an ancestor of the target at **runtime**, enforced by the
descendant walk. Schemas and advertisement are hints, not security.

## Authority and advertisement

`DefinitionContext` gains `session_is_task_root: bool`; `rally-core::runner::definition_context`
sets it for a root session (`parent_id.is_none()`) or a session whose metadata carries a
`taskOwner` / `taskRoot` / `agentTask` boolean marker. There is **no `task_root` flag in the code
today**, so in practice only depth-0 sessions are leads until a later phase writes one of those
metadata keys. This limitation is intentional and is recorded here rather than hidden. All four
tools advertise only when that flag is true; they are direct tools, so hiding them also keeps the
existing exact tool-list assertion in `crates/rally-tools/src/tests.rs` green without editing it
(the shared test file is owned by another task).

The plan's `advertisedTo: {enum:[lead,member]}` was a design sketch, **not** an upstream schema
field. The existing `advertised()` mechanism (the one `edit` uses) is the implementation; no
`advertisedTo` property was added to any schema.

## Two plan/code mismatches, handled explicitly

1. Phase C said it "depends on A's `Backend` seam for the authority placement". A's
   `subagent_backend::Backend` is a **spawn dispatch** seam, not a control seam. Authority for
   these four tools lives in the tools themselves (the descendant walk); the only new host surface
   is `ToolHost::session_event_subscribe` for `wait_agent`. Nothing was forced into the spawn
   backend, and no second authority implementation was created.
2. The plan's `advertisedTo` JSON property was a sketch. `advertised()` is used instead, as above.

## New host method

`ToolHost::session_event_subscribe()` returns
`Option<tokio::sync::broadcast::Receiver<Arc<rally_schema::event::Envelope>>>`, the same shared
event type the real bus broadcasts. The default is `None` so all existing hosts keep compiling
and behave benignly; `CoreHost` implements it with `self.app.bus.subscribe()`.

## Files changed

- `crates/rally-tools/src/tools/subagent_control.rs` (new) — the four tools, descendant walk, name
  resolution, delivery filter, timeout/cancel paths.
- `crates/rally-tools/schemas/subagent_control_{list_agents,send_message,interrupt_agent,wait_agent}.json`
  (new) — input/output schemas; no `advertisedTo` field.
- `crates/rally-tools/src/tools/mod.rs` — module declaration and registration next to `subagent`.
- `crates/rally-tools/src/host.rs` — `session_event_subscribe` with a default.
- `crates/rally-tools/src/tool.rs` — `DefinitionContext::session_is_task_root`.
- `crates/rally-core/src/host.rs` — real `session_event_subscribe` implementation.
- `crates/rally-core/src/runner.rs` — wire `session_is_task_root` at `definition_context`.
- `crates/rally-tools/tests/subagent_control.rs` (new) — 11 integration tests with a dedicated
  mock host; `crates/rally-tools/src/tests.rs` was not touched.
- `crates/rally-core/tests/todo.rs` — updated the registration-order assertion for `todowrite`'s
  preceding neighbor from `"subagent"` to `"wait_agent"`, reflecting the four control tools now
  registered after `subagent`. Coverage is unchanged: the test still pins the exact position.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools` — **lib 330 passed, 0 failed**; integration
`subagent_control` **11 passed, 0 failed**; doc tests 0 failed (one ignored target). A first lib
run hit a timing-sensitive `shell_tool_stopped_by_the_user` failure (missing one output line before
the interrupt); rerunning it green confirmed a load artifact, not a regression from this branch.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core inbox` — **1 passed, 0 failed** (the one matching
inbox test in the lib target; every other target reported `0 passed, 0 failed` with its tests
filtered out). An initial foreground attempt was killed by a server restart, so the final result
was captured from a detached run writing to `/tmp/rally/core-inbox.log`.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --test todo` — **1 passed, 0 failed**. The
workspace run's other failure (`todowrite_is_absent_unless_experimental_todo_is_enabled`) was this
Phase C's registration-order change; the assertion now names `"wait_agent"` as `todowrite`'s
predecessor instead of `"subagent"`.

Verification covered: a root with three children plus a grandchild sees 4 agents and `limit: 8`;
a grandchild sees none of its parent's siblings; `send_message` and `interrupt_agent` resolve names
to the right session id and refuse non-descendants; `wait_agent` times out successfully, returns a
delivery for the caller while ignoring one for another session, and cancels via `ctx.cancel`; only
a lead advertises the tools but a leaf's direct call is still refused at runtime; the wait schema
declares the bounds and has no `advertisedTo` field.

## Follow-up for the main session

`plan/subagent-idea/subagent-teams.md` still says Phase C depends on A's `Backend` seam for
authority and sketches `advertisedTo`; add a landed-note correcting both. `context.md` should note
the four control tools, the new `ToolHost::session_event_subscribe`, and the fact that "task root"
currently falls back to depth 0 because no metadata marker is written yet.
