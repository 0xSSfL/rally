# Phase 67 — the red suite is green, and the plan matches what landed

Two unrelated pieces of work, recorded together because one branch carries both.

The first is the red `turn_offer` test. The second is the correction of `plan/subagent-idea/`
and `context.md` to what Phases D0/A/B actually built, plus three test-harness defects that
had been failing on `main` and had nothing to do with either.

## The red turn-offer test

`the_turn_offer_does_not_carry_an_identity_this_machine_signs_in_with` asserted that a provider
definition carrying `"canonical": "openai"` is not offered. It was written against the legacy
`provider` key, where `canonical` cannot survive: it is a field of the native `Provider`
(`crates/rally-config/src/schema.rs:1693`) with no `ProviderV1` equivalent, and
`legacy::migrate_provider` has no field for it, so it is dropped silently. The test therefore
failed for the wrong reason — the definition travelled because the key had been stripped before
the guard ever saw it, not because the guard was wrong.

The case moved to the native `providers` key, where `canonical` can be expressed. A negative
control pins that the same native definition **without** `canonical` is still offered, so the
test cannot pass vacuously.

Files: `crates/rally/src/commands/mod.rs` (test only; no production change).

## Three harness defects, not code defects

`cargo test --workspace` was red on `main` in `rally-codemode` and once in `rally-tui`. All of
it was in the tests or the fixtures, and none of it was related to the subagent work.

**The libm guard was inverted.** `stdlib_number.rs` and `upstream_replay.rs` both carried

```rust
!cfg!(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")) && …
```

which reads "skip the libm-backed cases *unless* we are on x86_64-linux-gnu" — it trusted glibc
to reproduce the recording's digits. It does not. On glibc 2.43, `Math.acosh(2)` is
`1.3169578969248168`; the recording holds `1.3169578969248166`. A 60-digit reference shows
**ours** is the correctly rounded value and the recording is one ULP low (8.68e-17 against
1.35e-16), and the same holds for `atanh(0.5)`. So the guard failed exactly on the platform it
trusted, and a non-glibc host that happened not to call a libm function skipped nothing anyway.

Replaced by `crates/rally-codemode/tests/common/approx.rs`: `within_ulp` orders doubles by bit
pattern (negative values mirrored around zero, so `-0.0` sits at 0 and the two halves join) and
`json_eq_within` applies a one-ULP tolerance to numbers in a program that calls a libm-backed
`Math` member. Structure, booleans and non-numeric strings stay exact. The dead "skip this libm
case" arm is gone: with a tolerance in place, a libm record that still mismatches is a real
failure and should be reported, not silently skipped.

One subtlety cost a cycle: a program that formats its results as text (`` `${Math.acosh(x)}` ``)
carries the same one-ULP drift *inside a string*, where a numeric tolerance never looks. All 13
remaining diffs in `sampled_formatting_and_math` were that. `json_eq_within` therefore compares
a pair of strings by value as well, but only when a tolerance is in play and both parse as
finite numbers.

**The replay corpus inherited the ambient time zone.** The recordings were made with the host in
`UTC`; `upstream_replay.rs` never pinned it, so on a machine in `Africa/Casablanca` the
`setFullYear`-on-an-invalid-`Date` record returned `[true,0,false]` where the recording has
`[true,0,true]`. The runtime is spec-correct — the same expression returns `true` under
`TZ=UTC` — and `tests/stdlib_date.rs:46` already solves this with `in_zone()` + `set_var`. The
replay harness now pins `TZ=UTC` for the corpus, matching the convention instead of being the
one test that ignored it.

**A liveness guard was too tight to survive a debug build.** `replay` wrapped each record in a
hardcoded 20 s timeout. The `suspend.test.ts 13` record is a two-million-iteration loop that
takes 3.8 s in a release build and 20.25 s unoptimized — `cargo test` builds unoptimized, so the
guard tripped on a program that is perfectly fine. It is a liveness check (it catches a replay
that never finishes), not a speed assertion, so it is now 120 s and reports the budget it used.

Files: `crates/rally-codemode/tests/common/approx.rs` (new),
`crates/rally-codemode/tests/common/mod.rs`,
`crates/rally-codemode/tests/stdlib_number.rs`,
`crates/rally-codemode/tests/upstream_replay.rs`.

## The plan and `context.md` now match the code

Phase A's premise was wrong in the walkthrough. It promised that a forked child "already knows
the handler signature, the module layout and the existing middleware style", and illustrated the
seed with `assistant: [grep api/quote → 3 matches] [read src/routes/quote.rs]`. The seed is prose
only: `subagent_backend::transcript` keeps user text and assistant text and drops
`AssistantContent::Tool` (calls *and* results) and reasoning, and `transcript_keeps_only_assistant_text`
pins that. A child inherits what the parent *said*, not what it *saw*.

The option chosen was to amend the documentation, not the renderer: dropping tool parts is a
merged design decision with a stated rationale (the parent's tool traffic is its private
working), and reversing it is not a documentation fix. The walkthrough now says so and its
sample seed shows prose. The cost is recorded honestly in `subagent-teams.md` Phase A: a handler
signature the Lead only learned from a `read` is not in the seed, so `AGENTS.md`'s "every brief
is self-contained" still holds for file-level detail.

Two placements moved during Phase B, and both are now in the plan rather than only in the phase
record:

- **`spawn_allowed` is a `ToolHost` method.** `rally-core` depends on `rally-tools`, not the
  reverse, so the tool cannot call into `rally-core`; the lineage intersection is
  `ToolHost::subagent_spawn_allowed`, implemented by `CoreHost`.
- **A name is claimed, not reserved.** The session store has no compare-and-set on metadata, so
  `claim_name` reads the caller's children and writes the name after the child exists. Two
  simultaneous spawns with the same explicit name can both take it; the next spawn suffixes. A
  name is a handle, not a lock.

Also corrected: the plan said every phase lands with "one `PHASES.md` entry", and the plan
README described the two-file landing and the index. `PHASES.md` was deleted in Phase 64. The
plan README now carries a status table (D0/A/B landed, C/D/E and A′ not started) and the landing
rule is the current one: one `docs/phases/NN-slug.md`, no index. Phase B step 3 — telling a user
that a team needs `experimental.subagent_depth: 2` — is recorded as still open; it lives in the
plan and the walkthrough, nowhere in user-facing docs.

Files: `plan/subagent-idea/subagent-teams.md`, `plan/subagent-idea/README.md`,
`plan/subagent-idea/example-walkthrough.md`, `context.md`.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — 3607 passed, 0 failed,
0 ignored across 215 test binaries, all green.

Targeted, in order:

- `cargo test -p rally --bin rally the_turn_offer` — 7 passed.
- `cargo test -p rally --bin rally the_turn_offer_does_not_carry` — 2 passed.
- `cargo test -p rally-codemode --test stdlib_number` — 8 passed, including the five new
  `approx` unit tests and `sampled_formatting_and_math`.
- `cargo test -p rally-codemode --test upstream_replay` — 8 passed; all three corpora replay
  (2.2.2, 2.3.0, 2.3.1) in 150 s.
- `cargo test -p rally-tui perf_frame_cost_independent_of_transcript_length` — passes alone
  (21.65 ms); the earlier failure was load on a busy machine, not the code.
