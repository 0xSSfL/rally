# Phase 55 — a driver's credential reaches the chat it drives, in memory, for one turn

**Done.** The relay already let a TUI drive a peer's chats (`chat.fleet`, `chat.read`, `chat.reply`), but the
model for those turns resolved against **the peer's** providers. Clicking a model on the laptop and sending a
prompt to `scraping` produced a turn `scraping` could not run unless it happened to hold the same key. This
phase carries the credential to the machine that runs the turn, which uses it in memory and keeps nothing.

A1 of the control plane (`plan/control-plane/`), and the store is deliberately not configuration: it has no
path, no database row, and no serialization. `turn_config` is a `HashMap` behind a `parking_lot::Mutex` with an
`Instant` expiry, reached from model resolution, so a crash cannot leave a secret behind and a clock jump
cannot extend its life.

- **A new wire op, reusing the existing credential type.** `ChatOp::TurnConfig` (`"chat.turn"`) carries
  `session`, `credentials: IndexMap<String, CredentialValue>` and an optional `ttl_secs`. `CredentialValue` is
  the type the store and the catalog already use, so there is no second shape of a secret to keep in sync;
  `Eq` was added to its derive so it can sit in `ChatOp`, which already derives it. `credentials` is keyed by
  **provider id**, not integration id: the peer resolves providers, and a driver naming `anthropic` must not
  silently apply to something else.
- **The peer's config is the gate, and it defaults to refusal.** A new `fleet` block in `rally.json`:
  ```json
  { "fleet": { "accept_turn_config": true, "trusted_devices": ["dev_abc123"] } }
  ```
  `fold::fleet` reads each field from the latest document independently, so a later document naming only
  devices does not turn acceptance back off. `trusted_devices` is `Option<Vec<String>>` rather than a
  `Vec`: **unset** means the account's relay group (the boundary the fleet rail already uses), while an
  explicit `[]` means "trust nobody". The two are different, and collapsing them would turn an operator's
  deliberate restriction into "everybody". A refused request names the setting to change, because the person
  reading the error is the one who can change it on the peer.
- **One turn, not the session.** The offer is keyed by session and `take`s once. But a turn resolves a model
  more than once — the step, a router switch's reload, a compaction — so consuming it on the first resolution
  would leave the step that follows with the wrong key. `begin_turn`/`TurnGuard` bracket `drain_turn` and hold
  what the turn took; `turn_credentials` is consulted inside `resolve_selected`. A drain that resolves nothing
  (a control-only wake, a removal) leaves the offer for the prompt behind it, and an offer arriving mid-turn
  belongs to the next one. That distinction is why the guard is in `drain_turn` and not in `load`.
- **The credential wins only for the provider the driver named.** `resolve_selected` checks the supplied map
  first and falls back to `self.credential(...)` — the local store — otherwise. Every locally started turn
  and every unnamed provider behaves exactly as before.
- **The insertion point was one expression.** `resolve_for_session` delegates to `resolve_selected`, so
  threading the override required **no signature change** to either, no change in `load_for`, and no signature
  change for the other production callers `title` and `compaction`. `generate` resolves through `resolve_model`
  directly, so it is untouched — and deliberately does not pick up a turn credential.
- **The driver sends it, and the send is ordered before the prompt.** The TUI has no `rally-connect`
  dependency at all (`crates/rally-tui/Cargo.toml` links `rally-util`, `rally-codemode`, `rally-core`) —
  `fleet.rs:6-7` documents that as a decision, because the relay transport would drag X25519/AES into the TUI.
  So the op is sent through a new `TurnHook`, injected by the `rally` crate exactly as `SwitchHook` resolves an
  endpoint: `crates/rally/src/commands/mod.rs::turn_hook()` reads this machine's own `settings.apiKey` and sends
  the frame. That placement also settles where the key comes from — the TUI cannot supply it (`Client::credentials`
  asks whichever server the client points at, and `apply_switch` has already moved that client to the peer), while
  the binary holds the local config.
- **Ordering is the load-bearing part.** The prompt travels over the HTTP proxy and the offer over the relay:
  two transports with no mutual ordering. If the peer admits the turn first it resolves against its own config
  and the feature silently does nothing — the worst failure, because it looks like it worked. The hook is
  therefore awaited to completion immediately before `c.prompt(...)`, and the test proves it by holding the
  offer's future open and asserting the mock server received **no** request in that window, not merely that the
  hook was called.
- **A failure is ignored, and a local turn is untouched.** A peer that has not opted in must not block a prompt,
  and the whole path is gated on `health_remote()` plus an installed hook plus a known provider, so a local turn
  is byte-for-byte what it was.
- **No secret in a log or an error.** Nothing `Debug`-formats a `CredentialValue`, and the response carries only
  `{ session, expires_in }` — the driver learns its request landed, not what it sent.

Files changed:

- `crates/rally-core/src/turn_config.rs` (new) — `Override`, `DEFAULT_TTL` (60 s), `install`/`take`/`forget`/
  `pending`, `begin_turn`/`TurnGuard`/`turn_credentials`, plus seven unit tests:
  `an_installed_override_is_taken_once`, `an_expired_override_is_not_taken`, `forget_clears_a_live_override`,
  `every_resolution_of_one_turn_uses_the_supplied_credential`,
  `a_turn_that_never_resolves_leaves_the_offer_for_the_real_prompt`,
  `an_offer_arriving_mid_turn_belongs_to_the_next_one`, `without_a_turn_nothing_is_consumed`.
- `crates/rally-core/src/lib.rs` — registers the module.
- `crates/rally-core/src/models.rs` — the supplied credential in `resolve_selected`.
- `crates/rally-core/src/runner.rs` — the `begin_turn` guard at the top of `drain_turn`.
- `crates/rally-core/tests/turn_config.rs` (new) — end to end through the real resolver, asserting the
  `authorization` header the request would carry: `without_a_supplied_credential_the_configured_key_is_used`,
  `a_supplied_credential_wins_over_the_configured_key`,
  `the_supplied_credential_stops_applying_after_its_turn`,
  `a_provider_the_driver_did_not_name_keeps_the_configured_key`,
  `an_expired_offer_falls_back_to_the_configured_key`. Asserting the header rather than a settings field is
  what makes these mean something: a test could satisfy a settings check while the request carried the old key.
- `crates/rally-ai/src/credentials/mod.rs` — `Eq` on `CredentialValue` (needed by `ChatOp`).
- `crates/rally-connect/src/chat.rs` — `ChatOp::TurnConfig`, `TurnPolicy` with `admit`, the handler (existence
  check mirroring `Read`, empty map = no-op not clear, the responder's TTL ceiling), the policy threaded through
  `answer`/`answer_as`/`respond`, a manual `Debug` that redacts the credential map, and the transport refusing a
  name as the target for `TurnConfig`; twelve tests:
  `turn_config_has_a_frozen_wire_shape`, `an_accepted_turn_config_is_waiting_for_the_next_turn`,
  `a_turn_config_is_refused_when_the_machine_has_not_opted_in`,
  `a_policy_without_the_requesting_device_refuses_it`, `an_explicitly_empty_trust_list_refuses_everyone`,
  `a_turn_config_for_an_unknown_session_is_not_stored`, `an_empty_turn_config_is_a_no_op_not_a_clear`,
  `the_answer_never_echoes_the_credential_back`, `an_accepted_credential_never_reaches_disk`,
  `a_turn_config_is_refused_by_name_even_when_every_name_matches`,
  `debug_output_of_a_turn_config_never_shows_the_secret`, `debug_output_of_other_ops_keeps_its_fields`. Each
  uses its own session id because the store is process-global; sharing `ses_1` let one test see another's offer
  (caught here).
- `crates/rally-connect/src/presence.rs` — the policy reaches `handle_frame` → `chat::respond`.
- `crates/rally-connect/Cargo.toml` — direct `rally-ai`, `rally-core` and `indexmap` deps.
- `crates/rally-config/src/schema.rs` — `Fleet { accept_turn_config, trusted_devices }`, the `Info` field and
  its `Decode` arm (an unknown key inside the block is ignored; a wrong *type* on a known key rejects the whole
  document).
- `crates/rally-config/src/fold.rs` — `fold::fleet`.
- `crates/rally-config/src/normalize.rs` — `fleet` added to the `native_atomic` table (13 → 14 entries), so the
  block survives normalization.
- `crates/rally-config/tests/config.rs` — `fleet_config_is_opt_in_per_field` (silence refuses, wrong type
  rejects, per-field overlay, explicit `[]` ≠ unset, round-trips).
- `crates/rally/src/serve.rs` — `turn_policy` reads the block once from the global config directory (a project's
  checked-out config must not be able to turn this on) and hands it to `presence::spawn`.
- `docs/USAGE.md` — a new subsection under "Your other machines": the config block, why it is off by default,
  what "unset" versus `[]` means, and the three limits (the peer must already hold the provider; it applies to
  the turn, not the session; a subagent runs under its own session id and so does not inherit the key), plus the
  honest note that the offer is consumed by whichever turn resolves that session first, and that
  `trusted_devices` is a convenience filter rather than a security boundary.
- `crates/rally-tui/src/app/fleet.rs` — `TurnHook` beside `SwitchHook`, and `turn_offer()`: the gate is
  `health_remote()` + an installed hook + a known provider, so nothing is offered on a local turn;
  `driven_machine()` returns only a machine with a resolved relay id, never one made from a name.
- `crates/rally-tui/src/app/input.rs` — the offer awaited immediately before the prompt.
- `crates/rally-tui/src/app/mod.rs`, `lib.rs` — `TuiOptions::turn` and the export.
- `crates/rally/src/commands/mod.rs` — `turn_hook()`, `provider_key()` and `is_credential()`, and the injection
  beside `switch_env_hook()`.
- `crates/rally-tui/src/app/turn_tests.rs` (new) — eight tests:
  `a_remote_prompt_offers_the_drivers_key_once`, `a_local_prompt_never_offers_a_key`,
  `a_remote_prompt_without_a_hook_is_unchanged`, `the_offer_is_awaited_before_the_prompt_is_sent`,
  `a_failed_offer_does_not_block_the_prompt`, and the three the security review added:
  `a_machine_without_a_relay_id_offers_nothing`, `a_recorded_id_addresses_a_machine_the_snapshot_never_listed`,
  `a_snapshot_entry_supplies_the_id_when_none_was_recorded` (the normal path must keep working after the name
  fallback went). The binary side adds `the_turn_offer_reads_the_local_providers_api_key`,
  `the_turn_offer_sends_nothing_for_a_provider_without_a_key`, `the_turn_offer_ignores_an_empty_key`, and
  `the_turn_offer_ignores_an_unexpanded_placeholder`.

Tests run:

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-connect -p rally-config -p rally-tui` — all green:
  rally-config 156 + 19 + 36 + 1, rally-connect 86, rally-core 256 + every integration test, rally-tui 710
  + 5 ignored, including the 5 new `turn_config` tests, the 12 new `chat` tests and the 8 new `turn_tests`.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — every target green except the two
  pre-existing `rally-codemode` targets below. `rally-tools` 298, `rally` 117 plus its integration binaries.
- `cargo check --workspace --all-targets` — clean.
- **Pre-existing, not from this phase:** `rally-codemode`'s `stdlib_number` (`math`,
  `sampled_formatting_and_math`) and `upstream_replay` (all three) fail on this machine. Both reproduce on an
  untouched `main` checkout, and this phase does not touch `rally-codemode` — confirmed by
  `git diff edc2d78 --stat -- crates/rally-codemode` printing nothing. The cause is environmental: those cases
  compare float formatting and the `libm_dependent` gate only skips them off `x86_64-linux-gnu`, so on this
  platform they are compared and differ.

- **End to end, on two real devices, through the live relay.** Not a unit test: a mock
  OpenAI-compatible provider recorded the `Authorization` header it actually received, and two signed-in
  devices (`e2e-peer` holding `PEER-OWN-KEY-ON-DISK`, `e2e-driver` holding `DRIVER-KEY-FROM-THIS-PC`) drove
  real turns. Results:

  | case | key the provider received |
  |---|---|
  | prompt with no offer (control) | `PEER-OWN-KEY-ON-DISK` |
  | `chat.turn` then prompt | **`DRIVER-KEY-FROM-THIS-PC`** |
  | a second prompt, no new offer | `PEER-OWN-KEY-ON-DISK` (single use) |
  | offer, wait past the 60 s TTL, then prompt | `PEER-OWN-KEY-ON-DISK` (expired) |
  | peer without `accept_turn_config` | refused, error names the setting |
  | peer whose `trusted_devices` excludes the driver | refused, error names `trusted_devices` |
  | peer trusting that device id | accepted (`expires_in: 60`) |

  After every accepted offer, the driver's key appeared **nowhere** on the peer's disk — not in its config,
  not in `opencode.db`, not in the `-wal` or `-shm`. `grep -rl` and `strings` on each returned nothing.

  This run predates the review fixes below and addressed the peer by relay **id**, so it exercises the shape the
  fixes kept rather than the one they removed. Each fix is pinned separately by a unit test: the TTL ceiling by
  `a_turn_config_may_shorten_its_ttl_but_never_extend_it`, the name refusal by
  `a_turn_config_is_refused_by_name_even_when_every_name_matches`, the redaction by
  `debug_output_of_a_turn_config_never_shows_the_secret`, and the id requirement by the three
  `turn_tests`. The end-to-end path is worth re-running against a real peer when A2 changes the wire again.

- **A config bug this phase would have shipped, found only by testing it.** `normalize()` rebuilds every
  document from a whitelist of known keys, and `fleet` was not in it, so the block was dropped before
  `Info::decode` ever ran: `rally serve` read `accept=false` no matter what the file said, and the feature
  could not be turned on at all. The original test missed it because it built its fixture with
  `Info::from_value` — which is just `Info::decode`, skipping normalization — so it asserted the decoder
  understood `fleet` while never loading a *file*. Fixed by adding `fleet` to `normalize.rs`'s
  `native_atomic` table, and pinned by `a_fleet_block_survives_the_real_load_path`, which goes through
  `parse_info` (the exact function `load_file` calls). Confirmed the new test fails without the fix.
- **An `env`-declared provider still receives a carried key.** `100milionseek` on a peer names its key as
  `"env": ["HMS_API_KEY"]` with nothing set. `env` is config-schema only — the runtime `ProviderInfo` has no
  such field, and the credential is folded in *ahead* of the environment
  (`route::auth::key_credential` → `Credential::optional(api_key, ..).or_else(Credential::env(name))`), so a
  supplied key wins and the variable is only a fallback. Verified directly: resolving that provider shape with
  a supplied credential and applying its auth yields `{"authorization": "Bearer CARRIED-KEY"}` where the same
  provider without one yields `{}`.

**What two independent reviews changed before this landed.** The feature worked, and the reviews still found
three ways it could have hurt someone. Recorded because each one is a shape the next feature will meet again.

- **The key could be sealed to the wrong machine.** `driven_machine()` ended with
  `id.or_else(|| name.clone())`, so a peer the fleet never resolved (`--server`, a restored workspace) was
  addressed by its *name*. The peer resolves a target with `id == target || name == target` across **every**
  account group, and a device name is whatever the registering device chose, so it is neither unique nor
  authenticated: an id made from a name can deliver the key to a different machine that shares it, and the
  driver sees `Ok` while its real peer never gets an offer. The name fallback is gone from both
  `driven_machine()` and `turn_hook()`, and `chat::request` now refuses a name for `TurnConfig` outright — the
  transport enforces it too, so it cannot come back through another caller. A peer with no resolved id gets no
  offer, which is the existing silent skip: the prompt still runs, on the peer's own key.
- **A caller-controlled TTL could panic the heartbeat or hold the key for years.** `ttl_secs` arrives from the
  wire as a bare `u64`; `Instant + Duration` **panics** when the sum is not representable, and that panic lands
  in the Connect heartbeat task, which takes Connect down until restart. A merely huge value left the key in
  the process-global map indefinitely, contradicting "in memory for exactly one turn". The responder now owns
  the ceiling (a peer may ask for a shorter window, never a longer one) and `install` uses `checked_add` with
  the default as fallback, so a bad duration cannot panic even if a future caller forgets to clamp.
- **`ChatOp` derived `Debug` while carrying the raw key.** Nothing formatted an op, so there was no live leak —
  but the first `tracing::debug!(?op, …)` would have printed a provider key into the log and looked harmless in
  review. `Debug` is now manual and prints the provider names with `<redacted>` for the values: no prefix, no
  length, no hash.

Two smaller ones: `provider_key` treated an unexpanded placeholder as a key, so `"${HMS1_API_KEY}"` (shell
syntax rally never expands — its own form is `{env:VAR}`) would travel as a literal nine-character credential
and fail at the far end with an opaque 401; a placeholder is now "no key", and the offer is skipped. And the
offer's timeout dropped from 8 s to 2 s, because it sits on the critical path of *every* prompt and a peer with
a dead relay but a live HTTP proxy made each one wait the full window.

Not done, and why:

- The peer must already know the provider. `chat.turn` supplies the secret for a provider its catalog lists; it
  does not carry a provider definition. That is phase A2 of the control plane: a provider the peer genuinely
  lacks still needs its `baseURL`/`package`/`models` carried, and the same in-memory, turn-scoped
  rule must apply. Stated in `docs/USAGE.md` as a current limit rather than a surprise.
- **A `127.0.0.1` provider must never be carried.** `ollama`'s `baseURL` is `http://127.0.0.1:11434/v1`, which
  means "the machine I am running on". Shipping that definition to a peer would point the peer at its *own*
  localhost. A2 must refuse loopback endpoints explicitly rather than carry whatever it is handed.
- **`trusted_devices` is not a security boundary, because the relay does not authenticate a poster.** This is a
  pre-existing relay design issue, not something this phase introduced, and fixing it is out of scope here.
  `relay.rs::register()` (`crates/rally-connect/src/relay.rs:42-51`) accepts `POST /v1/register` with
  `{account, device}` and no authentication at all: the `public_key` comes straight from the request body, and
  `list.retain(|d| d.id != req.device.id); list.push(device)` silently **replaces** an existing device id, so
  anyone who can reach the relay can claim any id with their own key. `relay.rs::frame()`
  (`crates/rally-connect/src/relay.rs:67-78`) never checks a token and never checks that `frame.from` is the
  poster. `TurnPolicy::admit` matches on `frame.from`, so it filters a claim rather than a verified identity: a
  device that registers the trusted id passes. What would fix it is the relay binding `from` to an authenticated
  poster, and refusing to re-register an existing device id without proof of the old key. `docs/USAGE.md` says
  plainly that the setting is a convenience filter, not a boundary, rather than promising protection it cannot
  give.
- The model picker and the remote model choice are phases 53 and 54, which landed on `main` while this was
  being built; this phase does not re-do them.
