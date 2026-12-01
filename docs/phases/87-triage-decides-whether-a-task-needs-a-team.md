# Phase 87 — triage decides whether a task needs a team

## What was done

Phases A–D made a subagent team *possible*; nothing decided whether a task should have one. The
Lead could spawn five children for a one-line typo, and `subagent`'s schema still told the model to
never pick a model. Phase F1 (the first of three F phases) adds the missing decision and enforces
it.

**A pure triage function.** `crates/rally-core/src/triage.rs` — `triage(&str) -> Triage`, with
`TaskKind { Lookup, Mechanical, Review, Implementation, Architecture }`,
`Shape { Solo, Team }`, `reason: String` and `signals: Vec<Signal>`. No model call, no I/O: the
verdict is a pure function of the task text, so it is reproducible, free, and testable. Rules run
cheapest-first (mechanical → lookup → review → implementation → architecture) and the default when
nothing matches, or two rules conflict, is **`Solo`** — the expensive path is never the default. A
matching task records every keyword it matched, so the transcript can say *why*.

**The guard, and it is not advice.** `ToolHost::subagent_team_allowed(&self, session_id, active)`
with a default `Ok(())` (decision 8: new trait methods always get default impls, so all eight
existing test hosts keep compiling). `CoreHost` implements it: it reads
`experimental.subagent_triage`, walks to the root session, takes the last real user message
(skipping harness-injected `<subagent` / `<task` / `<system-reminder` text and messages that
carried files or agents), triages it, and refuses a `Solo` verdict with
`TEAM_NOT_JUSTIFIED: <reason>`.

The guard is a **team** guard, not a delegation guard: `subagent` calls it only when `active > 0`,
so a first child is always allowed. Every failure path inside `CoreHost` — no location, no config,
no messages, a DB error — answers `Ok(())`, because this guard may only add a refusal; it must
never break a spawn that used to work.

**Prompt text.** `assets/prompt/subagent/triage.txt` states the rule for the Lead in the house
voice. It is created but deliberately not loaded yet — a later phase wires it into the brief, so
the behaviour does not change until the text has been reviewed in place.

The plan was extended at the same time: `plan/subagent-idea/subagent-teams.md` gained Phase F
(F1 triage, F2 staffing, F3 reviewer), decision 13 ("the ladder is a hint; the allowlist is the
bound; the human reads the bill"), the order table rows, and the resolution of open question 9.
`plan/subagent-idea/README.md` was corrected: Phases C and D are landed, not "not started".
`plan/control-plane/README.md` was marked landed, with Phase E recorded as the only unbuilt part.

## Files changed

- `crates/rally-core/src/triage.rs` — **new**: `TaskKind`, `Shape`, `Signal`, `Triage`, `triage()`.
- `crates/rally-core/src/lib.rs` — one line, `pub mod triage;`.
- `crates/rally-core/src/host.rs` — `CoreHost::subagent_team_allowed`, `triage_enabled`,
  `last_user_task`, `team_verdict`, plus their tests.
- `crates/rally-tools/src/host.rs` — `ToolHost::subagent_team_allowed` with a default `Ok(())`.
- `crates/rally-tools/src/tool.rs` — `ToolConfig::subagent_triage` (default `true`).
- `crates/rally-tools/src/tools/subagent.rs` — the guard call after the ceiling check, plus tests
  with a small `GuardHost`.
- `crates/rally-config/src/schema.rs` — `Experimental::subagent_triage`.
- `crates/rally-config/src/normalize.rs` — the `experimental.subagent_triage` decode arm.
- `crates/rally-config/src/fold.rs` — `fold::subagent_triage`, default `true`, and a fold test.
- `assets/prompt/subagent/triage.txt` — **new**, not yet loaded.
- `plan/subagent-idea/subagent-teams.md`, `plan/subagent-idea/README.md`,
  `plan/control-plane/README.md` — Phase F, decision 13, order rows, status corrections.

## Design notes worth keeping

- **The tool does not call `triage()` itself.** It asks the host, which keeps the rule one place
  and lets a later backend inherit it. `CoreHost` also reads the same config flag the tool does, so
  `subagent_triage: false` disables the guard on both sides without the tool special-casing it.
- **The refusal is a string, not an event.** The model sees `TEAM_NOT_JUSTIFIED: <reason>` as a tool
  error and can spawn solo or rephrase. Nothing new is persisted, so no schema, `assets/openapi.json`
  or `generated.rs` change (decision 9).
- **`last_user_task` takes the last *real* request, not the last message.** Injecting a subagent
  notice as the newest "user" message would otherwise make triage read a completion report as if it
  were the human's ask, which would flip a team task to `Solo` mid-run.

## Tests run and results

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --lib triage
```
14 passed; 0 failed (319 filtered out) — mechanical, lookup, review, implementation, architecture,
the `Solo` default, `signals` collection, repeatability, and unicode safety.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --lib host
```
6 passed; 0 failed — `solo_verdict_refuses_with_reason`, `team_verdict_allows`,
`unclear_verdict_refuses`, `last_user_task_skips_injected_and_unreadable_messages`.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-config
```
163 + 4 + 19 + 44 + 1 + 0 passed; 0 failed — includes
`subagent_triage_defaults_on_and_folds_per_field`.

```
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tools subagent
```
32 passed; 0 failed (306 filtered out) — first child never calls the guard; a second child gets the
host's `TEAM_NOT_JUSTIFIED` verbatim and creates nothing; a guard that allows still spawns;
`subagent_triage: false` never calls it.

```
TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast
```
Exit 101, 3 targets failed / 4 test failures under parallel load, all unrelated to triage and not
re-run clean because builds were stopped:
- `rally --test e2e :: run_stopped_by_a_signal_cancels_and_exits_at_once` — 2.67s vs 1.9s shutdown deadline.
- `rally-core --test permission_always :: always_reply_saves_rule_for_session_project` — passed in isolation on this branch and on pristine `HEAD`.
- `rally-tui --lib :: app::perf::perf_flood_keys_responsive`,
  `app::perf::perf_frame_cost_independent_of_transcript_length` — perf-budget tests sensitive to suite load.

A clean all-green workspace run is still required before merge.

## Still open (deliberately)

- F2 — the model ladder (`crates/rally-core/src/ladder.rs`), the `experimental.subagent_models`
  allowlist, the schema text replacement, and `staffing.txt`.
- F3 — the `reviewer` child and its verdict fed back into `/goal`.
- `assets/prompt/subagent/triage.txt` is not loaded by any code path yet.
- Phase B step 3 remains open: nothing user-facing says a team needs
  `experimental.subagent_depth: 2`.
