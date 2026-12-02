# Phase 92 — The team gets a shared task board

Phase E of `plan/subagent-idea/subagent-teams.md`. The plan scheduled it last and said "build last,
likely never"; it is now built, on the human's instruction, because the rest of the plan is finished
and this was the only phase left open.

## What was done

`.rally/team.md` (Phase D) is the committed, human-readable picture of a task: written once, merged
once, never edited by two agents. It is not a place two agents can safely update the same row from.
Phase E adds the structured board for the case the plan reserved it for — agents dividing *unknown*
work with no human in the loop — as four tools in `crates/rally-tools/src/tools/team.rs`:

| Tool | What it does |
|---|---|
| `team_task_create` | Adds a row: title, details, `dependsOn`, `writeScopes`. Starts `pending`, unowned, revision 0. |
| `team_task_list` | Lists live rows, oldest first. Deleted rows only when asked for. |
| `team_task_get` | Reads one row, including the revision an update must present. |
| `team_task_update` | The only mutation: rename, re-detail, claim, release, move status, change dependencies. |

The guarantees, in the order they matter:

- **Revision check (CAS).** Every update carries `expectedRevision`. A stale write is refused with
  `TEAM_TASK_STALE_REVISION` rather than silently losing the other agent's change — which is the
  entire reason the phase exists. The check runs first, before any other refusal, because every other
  refusal would be about a version of the row the caller has not seen.
- **Dependencies.** A row is claimable only while `pending`/`in_progress` and every `dependsOn` is
  `complete`. Ownership is checked *before* dependencies, so a row held by someone else does not
  report a dependency problem that is not the real reason.
- **Ownership.** A claim names both the agent (`owner`) and the session (`ownerSession`), so
  ownership survives a rename and can be compared against the caller. Only the holder may release or
  complete a row: otherwise any agent could mark another's work finished and unblock its own
  dependencies on a lie.
- **Cap.** 256 live rows per root, with a typed `TEAM_TASK_LIMIT`. A deleted row frees its slot.
- **A real compare-and-swap.** A keyed mutex (one per board root) means the revision read and the
  write that presents it cannot be interleaved with another update of the same board.
- **Ids are never recycled.** The next id is one past the highest ever used, including deleted rows,
  so a stale reference can never come to mean a different task.
- **Keyed to the task root.** `root_session` is the same walk Phase D's claims use, so every agent in
  one team sees the same board whoever calls, and two teams never share rows.

Storage is rally's own kv store under `team:<rootSessionID>:task:<n>`, exactly as the plan specified
— no schema change and no new event, so the board is rebuildable from logged tool results. The trade
the plan chose (decision 9) was that a `session.team.task` event is only needed if the board must
survive replay *without* tool results; it does not.

**The CAS is a real CAS only because of the lock.** `team_task_update` takes the same keyed mutex
`with_task_lock` that Phase D uses for a task worktree, keyed `team:<root>`. Without it the revision
check would be a read-then-write that two agents can interleave — both read 0, both write 1, one
change lost. `team_task_create` takes it too, because `id = max + 1` has the same race: two
simultaneous creates on an empty board would both pick id 1.

Advertised to **every** session, not only to a task root. This is the one place the board departs
from the Phase C control tools, and it is deliberate: the Lead creates the rows and each teammate
claims its own, so a lead-only board would make `ownerSession`, `TEAM_TASK_OWNED` and the whole
ownership rule unreachable — no child could ever hold a row. The control tools stay lead-only
because they act *on* children; a board row is acted on by its holder. Found by writing the claim
test, not by reading the code.

## Files changed

- `crates/rally-tools/src/tools/team.rs` — new: the four tools, the `Task` row, the CAS/ownership
  rules.
- `crates/rally-tools/src/tools/mod.rs` — `pub mod team;` and `tools.extend(team::tools())`.
- `crates/rally-tools/src/host.rs` — `team_task_get` / `team_task_set` / `team_task_scan` with
  defaults that report an empty board, so a host without kv serves no rows rather than failing.
- `crates/rally-core/src/host.rs` — the `CoreHost` impls over `db.kv_get`/`kv_set`/`kv_scan`, plus
  `team_key`.
- `crates/rally-tools/src/tools/subagent.rs` — `with_task_lock` is now `pub(crate)` and documented as
  the one keyed mutex namespace for team-wide state, since the board reuses it.
- `crates/rally-tools/schemas/team_task_{create,list,get,update}.json` — new.
- `crates/rally-tools/tests/team_board.rs` — new integration target.
- `crates/rally-tools/src/tests.rs` — the registry snapshot lists the four new tools.

## Tests

`cargo test -p rally-tools --test team_board` — **12 passed, 0 failed**. The twelve:

- a created task is pending, unowned, revision 0
- a stale revision is refused so two writers do not lose each other
- a claim is blocked on an incomplete dependency, and succeeds once it completes
- a deleted task leaves the list but stays in history
- the cap is typed and a deleted row frees its slot (ids still never reused)
- only the holder may release or complete a task
- the board is keyed to the task root whoever calls
- unknown ids and bad statuses are typed
- the board reaches a lead and a teammate alike
- a teammate claims its own row, and the Lead cannot take it back
- concurrent creates do not share an id (8 tasks racing)
- each schema is valid JSON with the fields the code decodes

`cargo test -p rally-tools subagent` — 45 passed, 0 failed (no regression in the spawn path).

## What is not done

**`writeScopes` is advisory.** It is stored and returned but nothing enforces it. Making overlap
enforceable needs the Phase D worktree record to name an owner, which is a change to `subagent.rs`
and its claim path — a separate piece of work, not a line in this one.

The board has no pruning of `deleted` rows. A team that deletes 256 tasks keeps those rows in kv
forever, which is bounded but not cleaned. That is deliberate for now: history is the point of
keeping a deleted row, and the cap counts live rows only.
