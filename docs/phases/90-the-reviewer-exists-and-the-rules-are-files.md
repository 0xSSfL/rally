# Phase 90 — the reviewer exists, and the rules are files

Phase F (PR #70) shipped triage, the staffing ladder and the reviewer's verdict plumbing. It shipped
three prompt assets that nothing read, and it never registered the `reviewer` agent those assets
describe. This entry closes both gaps, so F now behaves as designed instead of as a stub.

## What was done

**1. The `reviewer` agent exists.** `runner::select` resolves a child's `agent` with
`agents.select(...).ok_or_else(agent_not_found)`, so a Lead that spawned `agent: "reviewer"` was
refused outright — F3's verdict plumbing was unreachable on any project that did not define its own
reviewer. `Agents::builtin()` now registers one:

- `mode: Subagent`, so it is staffed, never picked as the chat's agent;
- `system: PROMPT_REVIEWER` — the brief that ends on the JSON verdict `crate::reviewer` parses;
- evidence, not repair: `*` denied first, then `read` / `grep` / `glob` / `shell` allowed, and
  `edit` / `write` / `patch` denied explicitly. `shell` is allowed because the reviewer has to run
  the task's stop condition; `subagent` is denied so a reviewer cannot recurse into a second opinion;
- `.env` reads ask, matching every other agent — a deny here would have been a silent difference.

**2. Two of the three assets are loaded.** `subagent.rs` now `include_str!`s
`assets/prompt/subagent/triage.txt` and `staffing.txt` as `PROMPT_TRIAGE` / `PROMPT_STAFFING`, the
same convention `agent.rs` and `prompt.rs` use. `description()` is restructured so:

- the triage rule is **always** present — whether a team is warranted does not depend on which
  agents happen to be spawnable;
- the staffing rule rides with the `Available subagents:` list, because staffing is only a decision
  when there is something to staff from;
- the reviewer line moved into `REVIEWER_RULE` so the tests and the text cannot drift apart.

Editing an asset now changes what the Lead reads. Before this, the same rules were prose in a Rust
string, so a change to the `.txt` did nothing.

## Files changed

- `crates/rally-core/src/agent.rs` — `PROMPT_REVIEWER`, the `reviewer` builtin, two tests.
- `crates/rally-tools/src/tools/subagent.rs` — `PROMPT_TRIAGE`, `PROMPT_STAFFING`, `REVIEWER_RULE`,
  the restructured `description()`, a rewritten `hook_description` test.

## Design notes worth keeping

- **The reviewer is a normal builtin agent, not a special case in the spawn path.** Everything F3
  needs — an independent model, a read-mostly tool set, a brief that ends in JSON — is expressible
  in the `Agent` struct. A special case in `subagent.rs` would have been a second source of truth
  about what a reviewer is.
- **`*` deny first, allow after.** `permission::evaluate` scans rules in reverse and takes the first
  match, so listing the general deny first and the specific allows after is how "nothing by default"
  is spelled here. A tool added to rally later is refused for the reviewer until someone lists it.
- **The triage text is unconditional.** Gating it on a non-empty subagent list would have meant the
  rule disappears exactly when the model is deciding whether it needs one — the case where it
  matters most.
- **Tests assert shape and order, not one exact literal.** The old `hook_description` compared the
  whole string; adding an asset would have broken it for no reason. It now asserts containment and
  that the staffing block follows the list it staffs.

## Tests run and results

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools subagent
```
43 passed; 0 failed (306 filtered out) — `hook_description` rewritten, still green.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core agent
```
Result recorded with the branch's PR; `the_reviewer_agent_exists_and_cannot_edit` and
`reviewer_brief_is_not_empty` are the two new tests.

## Still open

- The end-to-end loop (a team → reviewer blocks → the owning child resumes → reviewer approves →
  `/goal` settles `done`) has not been driven on a live provider. Every part is unit-tested; the
  wiring between them is not.
- `staffing.txt` tells the Lead the ladder comes "in the brief". It does, for a **new** child with a
  resolved model (`CoreHost::subagent_ladder`); a spawn with no model gets no block, by design.
