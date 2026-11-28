# Phase 67 — a driver's model choice reaches the chat it drives

**Done.** Phase 54 stopped a remote chat's model pick from being written to the peer's session row, and
Phase 55/63 let the driver hand over a credential and a provider definition. Neither carried the *model*.
So a prompt sent to `scraping` ran whatever model `scraping`'s row held: the picker showed the model you
chose, the turn ran a different one, and nothing said so. This phase adds the third field to the same
offer, so the peer runs the model the caller picked.

The gap was real and measured before writing code: `ChatOp::TurnConfig` had no `model` field and
`turn_config` had no accessor for one, so the wire could not say it and the resolver could not read it.

- **The model rides the existing op.** `ChatOp::TurnConfig` gains `model: Option<ModelRef>`, defaulted and
  skipped when absent, so an older driver's frame stays byte-for-byte what it was and an older peer ignores
  the field. It uses `rally_schema::types::ModelRef` — the same shape the HTTP API and the session row
  already use, `providerID` and all — rather than a parallel wire type. `ModelRef` gained `Eq` (all three
  fields already were) because `ChatOp` derives it.
- **It is a real offer on its own.** The responder's empty-offer guard is now
  `credentials.is_empty() && providers.is_empty() && model.is_none()`. A model with no credential and no
  definition is the common case, not an odd one: the peer usually *does* hold the provider and still needs
  the pick, which is exactly what Phase 54 moved out of the session row.
- **The sender always sends it.** `turn_hook()` used to skip the whole offer when it had neither a key nor a
  definition for the provider. That early return is gone: the model is always sent, because there is now
  something to say even when the config has nothing to hand over. `TurnHook` takes `&ModelRef` instead of a
  provider string (`turn_offer()` returns the `ModelRef` `current_model()` already resolved), and
  `rally_tui::ModelRef` is re-exported so the binary does not reach into `api::types`.
- **The carried model outranks the session row, and is not filtered like a config default.**
  `resolve_for_session` picks `turn_model(session_id)` first, ahead of the row and the configured default.
  It is deliberately *not* run through the `enabled && has_package()` filter the configured default goes
  through: that filter exists so a stale config falls back instead of failing a step, and falling back here
  would run a model the caller never picked. A carried model this machine cannot resolve is
  `ModelError::Unavailable`, which is the honest answer. The catalog the resolver is given already has the
  driver's definitions overlaid when it carried any (`catalog_for_session`), so the one existence check
  covers both halves of the offer and no exemption was needed.
- **One turn, like the rest of the offer.** The model lives in the same `Override`/`Turn` pair as the
  credential, so it is taken by `look()` on the first resolution of a turn, held for every later resolution
  in that turn (a router switch, a compaction), and gone when the `TurnGuard` drops. `turn_model()` mirrors
  `turn_credentials()`/`turn_providers()` exactly, including the "a turn that already looked does not take a
  later offer" rule.

Files changed:

- `crates/rally-core/src/turn_config.rs` — `Override.model` and `Turn.model`, `install(..., model, ttl)`,
  `Turn::look` copying it, `begin_turn` initialising it, the new `turn_model(session)` accessor, and the
  `pub use rally_schema::types::ModelRef` re-export (so `rally-connect` names the type without depending on
  `rally-schema` for it). Four new unit tests: `the_drivers_model_choice_reaches_the_turn_that_asked_for_it`,
  `a_model_alone_is_a_real_offer`, `a_local_turn_has_no_model_choice_of_its_own`,
  `a_model_arriving_mid_turn_belongs_to_the_next_one`.
- `crates/rally-core/src/models.rs` — `resolve_for_session` prefers `turn_model(session_id)` over the row and
  the configured default, with the comment that says why it is not filtered like a default.
- `crates/rally-core/tests/turn_config.rs` — a second model (`m2`) in the fixture, and two end-to-end tests
  through the real resolver: `the_carried_model_outranks_the_session_row_for_that_turn_only` (the pick runs,
  and the row is back on the next turn), `a_carried_model_this_machine_cannot_resolve_is_refused_not_substituted`
  (asserts the error names `cantrust`, the pick, not the model that would have run).
- `crates/rally-core/tests/carried_providers.rs` — `install` call sites take the new `None`.
- `crates/rally-schema/src/types.rs` — `Eq` on `ModelRef`.
- `crates/rally-connect/src/chat.rs` — the `model` field on the wire variant and its `Debug` entry, the
  `answer_as` arm destructuring it, the widened empty-offer guard, `install` receiving it, and the four test
  constructors plus two new tests: `a_model_alone_is_accepted_and_waiting`,
  `a_carried_model_has_a_frozen_wire_shape` (the `providerID` shape, and an absent model staying absent).
- `crates/rally-tui/src/app/fleet.rs` — `TurnHook` takes `&ModelRef`, `turn_offer()` returns the resolved
  `ModelRef` instead of a provider string.
- `crates/rally-tui/src/app/input.rs` — passes the model to `hook.offer`.
- `crates/rally-tui/src/lib.rs` — `pub use api::types::ModelRef`.
- `crates/rally/src/commands/mod.rs` — `turn_hook()` converts the TUI's `ModelRef` to the wire one and always
  sends the offer; the `key.is_none() && definition.is_none()` early return is gone.
- `crates/rally-tui/src/app/turn_tests.rs`, `crates/rally-tui/src/app/local_models_tests.rs` — the recorded
  offer is now `provider/id`, so the assertions pin *which model* was carried rather than which provider. A new
  `the_offer_carries_the_variant_the_driver_picked` pins the other half of the choice: the picker's variant
  reaches `turn_offer()`'s `ModelRef`, and the `default` sentinel becomes `None` rather than travelling as a
  variant name. It fails if `model.variant = self.current_variant();` is removed.
- `crates/rally/src/commands/mod.rs` (test only) — two corrections in existing tests.
  `the_turn_offer_does_not_carry_a_definition_the_peer_must_refuse` built its fixture under the legacy
  `provider` key, whose migration has no `canonical` field and drops it, so the `canonical` case passed for the
  wrong reason and the assertion failed once it was reached. The fixture now uses the native `providers` key,
  which is the shape a user actually writes `canonical` in. Pre-existing on `main`, found by the full suite here.
  And `the_turn_offer_sends_nothing_for_a_provider_without_a_key` became
  `a_provider_without_a_key_has_no_credential_to_offer`: it only ever tested `provider_key`, and the old name
  now claims something false — the offer does go out for a keyless provider, carrying the model.
- `docs/USAGE.md` — a paragraph under "Driving a chat on another machine": the model always travels, and an
  unresolvable pick is a refusal, not a substitution.
- `context.md` — the "Connect" section gains a "control plane" subsection: what the offer carries (credential,
  definition, model with its variant), that it is single-use and expiring, why an unresolvable pick is refused
  rather than substituted, and which peer-side settings gate it.
- `scripts/README.md` — the four helpers the live test needed, documented where the other smoke-test helpers
  are: `send-turn.py`, `mock_recorder.py`, `connect-reregister.py`, `build-for-scraping.sh`.

Tests run:

- `cargo check --workspace --all-targets` — clean.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core --test turn_config` — 7 passed, including the 2 new.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-connect --lib` — 95 passed, including the 2 new.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-tui --lib` — rally-core 277 passed; rally-tui
  718 passed, 5 ignored. Two `turn_tests` assertions still expected the provider string after the hook changed
  and were caught here, then fixed.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — 4 targets failed, all accounted for:
  - `rally-codemode --test stdlib_number` and `--test upstream_replay` fail **on untouched `main` too** (verified
    by running both in the `main` checkout at `f89cb75`): they compare float formatting and a `Date` coercion
    against the host runtime, and the `libm_dependent` gate only skips them off `x86_64-linux-gnu`. Environmental.
  - `rally-core --test e2e` (`prompt_runs_tool_then_answers`) and `--test e2e_codemode`
    (`prompt_runs_codemode_execute`) timed out at 20 s **because a second `cargo test` was running at the same
    time** — mine, for `-p rally --bin rally`. Re-run alone they both pass (7.5 s and 6.9 s). Not a code finding.
  - Everything else green, including `-p rally --bin rally` (124 passed) and `-p rally-tui --lib` (721 passed,
    5 ignored).
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib turn_tests` — 9 passed, including the new
  variant test. It was checked against a deleted `model.variant = self.current_variant();`: it fails
  (`left: None, right: Some("high")`), and `fleet.rs` was restored byte-identical.

**Live test on two real machines — passed** (`plan/control-plane/live-test-phase-67.md`). Built for the peer's
glibc with `scripts/build-for-scraping.sh` (Ubuntu 24.04 container; the host builds against 2.43 and `scraping`
runs 2.39, and has no toolchain), deployed as `~/.local/bin/rally`, and driven through the real relay with
`scripts/send-turn.py` — a real sealed `chat.request`, because `chat.turn` has no CLI. With the peer configured
`mock`/`PEER-KEY`/`m1` and the driver `mock`/`DRIVER-KEY`/`m1`,`m2`, the mock provider's log showed:

| case | mock received |
|---|---|
| carried `mock/m2` + `DRIVER-KEY` | `model: m2`, `auth: Bearer DRIVER-KEY` |
| next prompt, no offer | `model: m1`, `auth: Bearer PEER-KEY` |
| carried `mock/m9` (nowhere) | no request; `Model unavailable: mock/m9` |

Two findings from the run, both recorded in the plan document: the relay keeps tokens in memory and nothing
re-registers on a 401 (`scripts/connect-reregister.py` re-registers with the existing identity), and `scraping`
supervises `rally serve --service`, so a binary swap must land before the restart.

Not done, and why:

- No live two-device run of the *provider definition* half — that is Phase 63, already landed, and this phase
  only adds the model to the same offer. The live run above carried a credential and a model together.
- The peer's config was left exactly as found: the test's `mock` provider and model override were removed
  afterwards, with `.bak-precleanup-*` copies kept on the machine.
