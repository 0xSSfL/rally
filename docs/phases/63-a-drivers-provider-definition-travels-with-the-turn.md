# Phase 63 — a driver's provider definition travels with the turn

Phase A2 of `plan/control-plane/README.md`. Phase A1 carried a provider's **key**, which solved the
eighteen providers both machines already have. It could not help a provider the peer has never heard of:
`cantrust` exists only on the work PC, so a chat on a peer resolves it as `ProviderNotFound` no matter
which key the driver supplies.

This phase carries the **definition** too — baseURL, package, models, settings — applied as a turn-local
overlay so the peer can resolve a provider it does not have, for the one turn the driver asked for.

## The overlay must not touch the shared catalog

The trap: `build_catalog_at` caches a catalog per location and hands that same catalog to the peer's
**own** chats. Injecting the driver's providers there would leak them into every local session in that
directory.

So `Catalog::with_config_providers` takes `&self` and returns a **new** `Catalog`: it runs the same
`ConfigProviders` fold a real config file does (so a carried provider behaves exactly like a configured
one), over a cloned `records`, and never mutates the cached value. `begin_turn` gates it, exactly like
the credential override, so it exists for one turn and is gone.

The no-leak test asserts this by **pointer**, which is what makes it meaningful:

```rust
assert!(!driven.ptr_eq(&own), "the overlay must be its own catalog, not the shared one");
let after = env.models.catalog_at(&config, Some(KEY)).await.unwrap();
assert!(after.ptr_eq(&own), "the shared catalog was not rebuilt or mutated by the overlay");
assert!(after.provider("cantrust").is_none(), "the peer's own chats cannot see the driver's provider");
```

A session nothing was sent for gets the shared catalog itself, not a copy.

## Three definitions the peer must refuse

Refused with a specific reason, never silently dropped:

- **`env` auth** — config-schema only; the key is what A1 carries, and a definition whose auth is an
  `env` name says nothing about which key to use.
- **`canonical`** — resolves to the identity *this* machine signs in with. A driver has no business
  substituting that.
- **Any loopback endpoint** (`localhost`, `127.0.0.0/8`, `::1`, `0.0.0.0`). Loopback means "this
  machine". Carrying `ollama` at `127.0.0.1:11434` to a peer would make the peer call **itself** and
  silently use the wrong runtime — the failure would look like a working turn with wrong answers. This
  is the one refusal that exists because of a real provider on the user's own machine, and it is why
  `ollama` can never be carried.

A definition that only holds a key (`{"settings": {"apiKey": …}}`) is not a definition and is not
offered: both `package`/`models`/`baseURL` must be absent for that to be true.

## Security properties kept from A1

The carried definition never reaches the peer's config, database or logs (`an_accepted_definition_never_reaches_disk`),
`Debug` still redacts (`settings.apiKey` and headers live inside a definition), the responder still owns
the TTL ceiling, and routing still requires an exact device id rather than a name. Empty `providers` is a
no-op, not a clear.

## Tests

- `cargo test -p rally-core --lib` — **264 passed**.
- `cargo test -p rally-connect` — **93 passed** (up from 86).
- `cargo test -p rally-core --test carried_providers` — **4 passed**:
  `a_provider_the_peer_does_not_have_resolves_from_the_carried_definition`,
  `a_carried_definition_overrides_the_peers_own_for_one_turn_only`,
  `a_carried_credential_and_definition_are_applied_together`,
  `a_peers_own_session_in_the_same_location_sees_only_its_own_providers` (the pointer proof above).
- Refusals in `chat.rs`: `a_loopback_definition_is_refused_and_the_error_says_loopback`,
  `an_env_or_canonical_definition_is_refused_by_name`,
  `a_definition_that_is_not_a_provider_is_refused_rather_than_ignored`,
  plus `a_carried_provider_has_a_frozen_wire_shape`,
  `a_carried_definition_is_waiting_for_the_next_turn`, `an_accepted_definition_never_reaches_disk`.

## Files changed

- `crates/rally-ai/src/catalog/registry.rs` — `Catalog::with_config_providers`, and `Access` carried on
  `CatalogData` so an overlaid provider's availability is decided exactly as a rebuild would.
- `crates/rally-core/src/turn_config.rs` — `providers` on the override, `refusal_reason`, `loopback_host`,
  `endpoints`.
- `crates/rally-core/src/models.rs` — the turn's definition used in resolution.
- `crates/rally-core/src/runner.rs`, `compaction.rs`, `title.rs` — the catalog the turn resolves against.
- `crates/rally-connect/src/chat.rs` — `providers` on `ChatOp::TurnConfig`, the handler, refusals,
  redaction.
- `crates/rally/src/commands/mod.rs` — `provider_definition`, and the offer carrying it beside the key.
- `crates/rally-core/tests/carried_providers.rs` (new) — the four integration tests.

## Documentation

`docs/USAGE.md` gained the carried definition: that a provider the peer lacks travels with the turn, the
three definitions that are refused and why, and a corrected limit. Phase A1's section had said "the peer
must already hold the provider", which A2 makes false for everything except `env`, `canonical` and
loopback; that line is now the honest version.
