# Phase 66 — a subagent has a name, a ceiling, and a lineage that can refuse it

Phase B of `plan/subagent-idea/subagent-teams.md`. Three things a Lead needs before it can run a
team rather than fire one child at a time: a **name** to address a child by instead of copying a
`ses_…` id, a **ceiling** so a runaway loop cannot spawn without bound, and **lineage authority** so
a child can never ask for an agent an ancestor was not allowed to spawn.

## Names

`subagent` gains `name`, optional, `^[a-z][a-z0-9_-]{0,31}$`. Omitted, it is derived from
`description`: lowercased, every run of non-`[a-z0-9]` collapsed to a single `-`, trimmed,
truncated, and prefixed with `agent-` when it does not start with a letter (`"!!!"` → `"agent"`).
A collision with a direct sibling suffixes `-2`, `-3`, … up to `-99`.

Three details are worth recording because the obvious implementation is wrong in each:

- **The suffix shortens the stem.** A 32-character base plus `-2` is 34 characters, which fails the
  pattern and produces a name no later control call could address. `unique_name` truncates the stem
  to `32 - suffix.len()` so every suffixed name is still valid.
- **`slug` prefixes before truncating.** Truncating first can yield a 38-character result for a
  digit-leading description; prefixing first guarantees `valid_name(slug(x))` for every input.
- **A follow-up is never renamed and never checked for uniqueness.** The child already holds the
  handle the Lead is using; renaming it would break that handle. `name` is simply ignored.

Storage is `metadata.agentName` on the child, written after the child exists, through a new
`ToolHost::session_set_name`. **A failed write is not fatal**: the child is already created and
running, so aborting would return an error for a spawn that succeeded and leave the caller with no
sessionID. It logs a warning and continues — the name is a handle, not a precondition.

**Known race, deliberately not hidden.** The name is claimed by reading siblings and then writing
after create, so two simultaneous spawns asking for the same explicit name can both pass the check.
The next spawn sees the collision and suffixes. The plan asks for synchronous reservation; this is
not that, and the code says so rather than implying atomicity.

## The ceiling

`experimental.subagent_max_active`, default `8`, counted across the caller's **whole tree** —
`parent_id` up to the root, then breadth-first down, excluding the caller itself. Archived sessions
do not count (`session_children` already filters them). At the cap it rejects with a typed message
naming the limit and the live count. It does not queue.

**Only a new child is checked.** A follow-up reuses a child already in the count, so refusing it at
the cap would strand a team you cannot talk to — the opposite of the intent. Gating on
`existing.is_none()` also matches the acceptance criterion ("9th concurrent child rejected").

`tree_size` carries a `seen` set in both directions, so a host that reports a cycle cannot hang the
walk.

## Lineage authority

A child may spawn agent *X* only if **every** ancestor allows it, not just its immediate caller —
dsh's rule that a parent grant does not imply a child grant. `rally_core::agent::spawn_allowed`
intersects the lineage.

An absent rule is **not** a refusal. `permission::evaluate` answers an unmentioned rule with
`Effect::Ask`, and the convention this codebase already filters by (`runner.rs:801`,
`instructions.rs:488`) is `effect != Deny`: an ask is settled at spawn time by the permission layer,
so it is not `spawn_allowed`'s call to refuse. Only an explicit deny refuses.

The walk includes the **caller itself** as the nearest link. This is load-bearing: `general` carries
`subagent: *` → Deny (`agent.rs:129`), so a `general` child cannot spawn anything — the intended
behaviour, and proof the check is not vacuous.

### The plan's placement was impossible, so the seam moved

The plan proposes `fn spawn_allowed(session, agent_id, agents) -> Effect` in `rally-core`, called
from `subagent.rs`. **`rally-core` depends on `rally-tools`, not the reverse**, so the tool cannot
call back up. Two alternatives were rejected: putting `permissions` on `AgentSummary` would force
every host (including `MockHost` and the codemode test hosts) to implement permission evaluation,
and duplicating wildcard matching in `rally-tools` would give a security-relevant matcher two
implementations that will drift.

So the policy stays in `rally-core` behind `ToolHost::subagent_spawn_allowed`, whose default answers
`Ok(true)` — a host with no lineage information defers to the per-call check. All nine `ToolHost`
impls keep compiling. Behaviour is exactly the plan's; only the call direction changed.

`.unwrap_or(true)` at the call site is deliberate for the same reason: a host that cannot answer
must not turn a working spawn into a hard failure.

## Files changed

- `crates/rally-tools/src/tools/subagent.rs` — `Input.name`, `valid_name`, `slug`, `unique_name`,
  `claim_name`, `tree_size`, the ceiling check, and the lineage check before the existing
  `super::assert` (which stays: it enforces at this position, the lineage check adds the
  intersection).
- `crates/rally-tools/schemas/subagent.json` — `name`, optional, not in `required`.
- `crates/rally-tools/src/host.rs` — `SessionSummary.name`; `session_children`;
  `session_set_name`; `subagent_spawn_allowed`. Three new methods, each with a default.
- `crates/rally-tools/src/tool.rs` — `ToolConfig::subagent_max_active`.
- `crates/rally-tools/src/tests.rs` — `MockHost` records names, children, and the lineage answer;
  six end-to-end tests.
- `crates/rally-tools/src/tools/image_generate.rs` — `name: None` at its `SessionSummary` literal.
- `crates/rally-config/src/schema.rs`, `fold.rs`, `normalize.rs` — the setting, its fold, and the
  `normalize_experimental` branch. **The last one is not optional:** that filter drops keys it does
  not know, so without it the setting would parse and then be silently discarded.
- `crates/rally-core/src/session.rs` — `SessionStore::children`, `ORDER BY time_created, id`
  (the `remove` query it was modelled on has no ordering).
- `crates/rally-core/src/host.rs` — `session_children` (maps `metadata.agentName`, filters
  archived), `session_set_name` (preserves existing metadata keys), `subagent_spawn_allowed` (the
  lineage walk).
- `crates/rally-core/src/agent.rs` — `spawn_allowed` plus five unit tests.
- `crates/rally-core/src/runner.rs` — wire `subagent_max_active` into `ToolConfig`; it is built in
  two places (lines ~924 and ~1716), not one.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools --lib` — **326 passed, 0 failed** (316 before,
+10: 4 pure-function, 6 end-to-end).

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core agent` — **39 passed, 0 failed** (34 before,
+5 for `spawn_allowed`).

`cargo test -p rally-config` — 158 / 19 / 44 / 1 / 0 across its five targets, all passing.

Pure functions, in `subagent.rs`: `names_match_the_pattern`, `names_slugify_the_description`,
`names_suffix_on_collision`, `schema_declares_name`.

End to end, in `tests.rs`: `subagent_names_a_new_child_from_its_description`,
`subagent_rejects_an_invalid_name`, `subagent_rejects_a_duplicate_sibling_name`,
`subagent_rejects_past_the_ceiling`, `subagent_refuses_an_agent_the_lineage_denies`,
`subagent_follow_up_keeps_its_name`.

In `agent.rs`: `no_ancestors_allows_anything`, `one_ancestor_denying_refuses`,
`one_denying_ancestor_is_enough` (the intersection), `every_ancestor_allowing_allows`,
`a_rule_naming_another_agent_does_not_refuse_this_one`.

## The workspace suite is red, and was before this branch

`cargo test --workspace --no-fail-fast` exits `101`. None of the failures is in a crate this branch
touched (`git diff --name-only main..HEAD` lists no `rally-codemode`, `rally-tui` or `crates/rally`):

- `rally-codemode` `stdlib_number`: 2 of 51 cases differ by one float ULP in `acosh`/`atanh`
  (`1.3169578969248166` vs `…168`). A platform libm difference, not logic.
- `rally-codemode` upstream replay: `upstream_2_3_0_executions_replay`,
  `upstream_2_3_1_executions_replay`, `upstream_executions_replay_exactly`.
- `rally` (bin): `the_turn_offer_does_not_carry_a_definition_the_peer_must_refuse` panics at
  `crates/rally/src/commands/mod.rs:1446` with "this one must not be offered". **Verified to fail on
  clean `main` (`05f528f`) with the same assertion**, so it arrived with Phase 63, not here.

The last one is worth a follow-up of its own: a red test in `crates/rally` on `main` means the suite
has been failing for at least one landing, and it is the kind of test (a definition a peer must
refuse) that describes a trust boundary rather than a cosmetic detail.

## Deliberate gap

The acceptance criterion "a child whose ancestor denies `subagent:review` cannot spawn `review`" is
proven at two levels — `spawn_allowed` is unit-tested for the intersection, and
`subagent_refuses_an_agent_the_lineage_denies` proves the tool honours the host's answer — but the
`CoreHost` lineage **walk** itself (session chain → agents → `spawn_allowed`) has no test, because
it needs a real store and plugin set. The walk is ~15 lines and returns `Ok(true)` on every error
path, so a bug in it fails open rather than closed; that is the safer direction, but it is untested.
