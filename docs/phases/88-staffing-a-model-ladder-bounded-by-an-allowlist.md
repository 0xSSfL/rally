# Phase 88 — staffing: a model ladder the Lead chooses from, bounded by an allowlist

## What was done

Phase F1 decided *whether* a task needs a team. F2 decides *who staffs it*. Two gaps closed:

**1. The ladder.** `crates/rally-core/src/ladder.rs` — `ladder(catalog, parent, effort, allowlist,
override_rungs) -> Ladder`, a pure function over the existing catalog (`rally_ai::catalog::ModelInfo`).
It offers at most four rungs, cheapest first, each labelled with the kind of work it suits:

| rung | when | suits |
|---|---|---|
| `Lookup` | input price < 25% of the parent | lookups, mechanical edits, one-file changes |
| `Bounded` | < 60% | a bounded implementation in a few files |
| `Focused` | the rest | work that must reason about the system |

Candidates must be the same provider, the same family (when the parent declares one), enabled and
not deprecated, chat models with `capabilities.tools`, a context window of at least
`min(parent, 200_000)`, a base-tier price, and **strictly cheaper on input and not dearer on
output** than the parent. A parent running at `high`/`max` effort with a `low` variant gets one
extra `parent#low` rung at the parent's own price. An explicit `experimental.subagent_ladders`
entry for a parent wins over the computed list and sets `explicit: true`. An allowlist filters the
result whichever path produced it. An unknown parent yields an empty ladder rather than invented
prices.

The ladder is a **hint**, not an override (decision 13): the Lead still chooses, and pricing comes
from the catalog the `models` tool already exposes.

**2. The allowlist is the bound.** `experimental.subagent_models: Vec<String>` — entries are either
`"providerID/"` (every model of that provider) or an exact `"providerID/modelID"`; the `#variant`
suffix is stripped before matching; empty or unset means any model, i.e. today's behaviour.
`resolve_model` refuses a model outside it with
`MODEL_ROUTE_NOT_ALLOWED: "<model>" is not in experimental.subagent_models. Allowed: <list>.` The
check sits after the model is resolved and before the variant check, so a bound violation is
reported before a variant complaint.

**3. `forceTeam` — the user's override.** The triage guard from F1 would otherwise make a team
impossible on a task it classes `Solo`, including when the human explicitly asked for helpers.
`forceTeam: true` skips the triage guard only; the ceiling (`experimental.subagent_max_active`) and
every permission check still apply. It is deliberately not a general bypass.

**4. Texts.** The `model` field description now says: omit to inherit, set it when the user asked
or when staffing a team from the ladder, respect `experimental.subagent_models`, and state each
child's model and why before spawning. `assets/prompt/subagent/staffing.txt` holds the Lead's rule
in the house voice — cheapest rung that can do the job, never above the parent's price, the
allowlist is hard, the reviewer takes a different provider when the ladder offers one, price comes
from the `models` tool. It is created but not loaded yet, like `triage.txt`.

Also folded: `experimental.subagent_ladders: BTreeMap<String, Vec<String>>` (schema, normalize,
fold) — decodable and folded now so a later round can consume it, not read by any code yet.

## Files changed

- `crates/rally-core/src/ladder.rs` — **new**: `Rung`, `LadderRung`, `Ladder`, `MIN_CONTEXT`,
  `MAX_RUNGS`, `ladder()`, 19 tests.
- `crates/rally-core/src/lib.rs` — one line, `pub mod ladder;` (after `job`).
- `crates/rally-config/src/schema.rs` — `subagent_models`, `subagent_ladders`,
  `pub(crate) fn ladder_map`.
- `crates/rally-config/src/normalize.rs` — decode arms for both keys.
- `crates/rally-config/src/fold.rs` — `fold::subagent_models`, `fold::subagent_ladders`, two tests.
- `crates/rally-tools/src/tool.rs` — `ToolConfig::subagent_models` (default `None`).
- `crates/rally-tools/src/tools/subagent.rs` — `model_allowed`, the allowlist refusal in
  `resolve_model`, `forceTeam`, guard skip, tests. The gate reads
  `if active > 0 && ctx.config.subagent_triage && !input.force_team.unwrap_or(false)`, so the
  ceiling check (which runs first) and every permission check still apply.
- `crates/rally-tools/schemas/subagent.json` — `model` description, `forceTeam` property.
- `assets/prompt/subagent/staffing.txt` — **new**, not yet loaded.

## Design notes worth keeping

- **No generic `Decode` for `BTreeMap` exists** (`decode.rs` has `Vec<T>` and
  `IndexMap<String, T>`). `subagent_ladders` decodes through the `IndexMap` impl and collects into a
  `BTreeMap` in `schema::ladder_map`, so the ordering is stable and no shared decode file moved.
- **The ladder never crosses providers on its own.** Only an explicit `subagent_ladders` entry can
  put another provider on a ladder, which is why the cross-provider allowlist tests go through the
  explicit path.
- **A free parent labels every rung `Focused`.** With no price to rank against, position means
  nothing and there is no cheaper tier to point at.
- **`forceTeam` skips one check, not the system.** It is checked after the ceiling and before the
  triage guard, so limits and permissions are unaffected.

## Tests run and results

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core ladder
```
19 passed; 0 failed (337 filtered out).

```
TMPDIR=/var/tmp/rally-tmp cargo check -p rally-core
```
exit 0.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-config
```
233 passed across `lib` (165), `agent_instructions_decode` (4), `cli` (19), `config` (44),
`instruction_fallback` (1); 0 failed.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools subagent
```
36 passed; 0 failed (306 filtered out) — includes `model_allowed_rules`,
`subagent_models_refuses_a_model_outside_the_list`, `subagent_models_allows_a_model_inside_the_list`,
`subagent_models_unset_or_empty_allows_any_model`.

```
TMPDIR=/var/tmp/rally-tmp cargo check -p rally-tools
```
exit 0.

The full workspace run and the human validation happen with the F1 + F2 branch together.

## Still open (deliberately)

- F3 — the `reviewer` child, its `approve`/`block` verdict fed back into `/goal`, and the
  different-provider model choice.
- Neither `triage.txt` nor `staffing.txt` is loaded by any code path yet; the Lead learns the rules
  when the brief is wired in a later round.
- Nothing consumes `experimental.subagent_ladders` yet; the ladder accepts an override but no caller
  passes one.
- Phase B step 3 remains open: nothing user-facing says a team needs
  `experimental.subagent_depth: 2`.
