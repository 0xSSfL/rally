# Phase 93 — A seeded child points at its parent's turns

Phase A′ of `plan/subagent-idea/subagent-teams.md`. The plan listed it as "optional, only if A's
duplication hurts". Built on the human's instruction, after Phase E.

## What was done

Phase A gave a child its parent's context by **copying** it: `fork` renders the parent's completed
turns into a `<parent-transcript>` block inside the child's first message. The child's message store
then holds a second copy of everything the parent already had, and the provider is billed for it on
every step of the child's turn.

A′ adds `context: "seed"`, which reaches the same turns without copying them:

- The child stores `metadata.seed = { from: <parent session>, seq: <parent's last sequence> }`.
- `history::load` prepends that prefix at read time, so the child's own store holds only what the
  child said itself.
- The prefix is a **snapshot**, not a subscription: a parent turn written after the spawn is not
  inherited, because `seq` is fixed at spawn.

`fork` is unchanged and still available. `seed` is the better choice for a large parent; the schema
says so.

### Three edge cases that decide the shape

1. **Compaction must retire the prefix.** Once the child compacts, its summary already covers the
   seeded turns, so prepending the raw prefix again would send the parent's history twice. `load`
   therefore skips the prefix when the child's own history starts with a `Compaction` — the same way
   a copied checkpoint retires a fork's inherited sequences (`entries_before`, which documents that
   exact interaction for forks).
2. **A broken pointer degrades, it does not fail.** No parent, a pruned parent, a malformed
   `metadata.seed`, a zero sequence — each reads as "no pointer", so the child is simply fresh. A
   child with a shorter context can still do its work from its own brief; failing the turn cannot.
   The spawn side is equally forgiving: if `session_set_seed` fails, the child still exists and the
   failure is logged, never surfaced as a failed spawn.
3. **A self-seed is refused.** `from == session` would make `load` recurse without terminating, so
   `seed_of` drops it.

Two things that are easy to get wrong and are pinned by a test rather than a comment:

- **The pointer is inclusive.** `session_seq` returns the *last used* sequence, not the next free
  one, so `prefix` takes `seq <= pointer`. Writing `<` would silently drop the parent's final turn —
  which is usually the one the child was spawned to act on.
- **The brief does not lie.** `fork` told the model to pass `context` with only two legal values;
  that string now names `seed` as well, and says why a large parent should prefer it. The `subagent`
  description is what the model actually reads, so a schema-only change would not have been enough.

## Files changed

- `crates/rally-core/src/history.rs` — `load` prepends `prefix`; new `prefix`, `seed_of`, `Seed`.
- `crates/rally-tools/src/tools/subagent.rs` — `Context::Seed`, `Plan::Seed`, the `session_set_seed`
  call after the child exists, two tests, `GuardHost.seeds`/`seeds_fail`.
- `crates/rally-tools/src/host.rs` — `session_set_seed` with a default that records nothing.
- `crates/rally-core/src/host.rs` — the `CoreHost` impl: writes `metadata.seed` with the parent's
  current `session_seq`.
- `crates/rally-tools/schemas/subagent.json` — `context` enum gains `"seed"`, with the description
  saying why to prefer it for a large parent.
- `crates/rally-core/tests/history.rs` — four new tests plus `child` / `seed_metadata` helpers.

## Tests

`cargo test -p rally-core --test history` — **18 passed, 0 failed**. The five new ones:

- `a_seeded_child_reads_its_parents_turns_from_the_pointer` — prefix then own turns; a later parent
  turn is not inherited; the child's message table holds exactly one row, so nothing was copied.
- `an_unseeded_child_reads_only_its_own_turns`
- `a_broken_seed_degrades_to_a_fresh_child` — missing parent, `seq: 0`, `{}`, and a non-object.
- `a_self_seed_is_ignored`
- `a_compaction_retires_the_seeded_prefix` — before compaction the child sees prefix + own turn;
  after it, one summary message that mentions neither parent turn.

`cargo test -p rally-tools subagent` — **45 passed, 0 failed**, including:

- `a_seeded_child_records_a_pointer_and_copies_nothing` — `session_set_seed` is called with
  `(child, parent)` and the child's first prompt is byte-identical to a fresh brief.
- `a_seed_pointer_that_cannot_be_written_still_spawns` — the child exists and the spawn is `Ok`.

## What is not done

A seeded child's prefix is read from the parent on **every** load, so a child that runs many steps
re-reads the parent's rows each time. That is a `SELECT` against a local SQLite file, not a provider
call — the expensive duplication A′ removed was the token cost, not this — so it is not worth a
cache until it measures.

A seeded child is never told it is seeded. Its first message is its own brief, exactly as with
`fresh`; the parent's turns simply appear ahead of it. That is deliberate (the brief is the
instruction, the prefix is background), but it does mean a child cannot distinguish inherited
context from its own. Nothing in the code depends on it knowing.
