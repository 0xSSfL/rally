//! Provider credentials and definitions a machine driving a session hands over for the turns it
//! drives here.
//!
//! A chat can be driven from a machine other than the one running it (the fleet rail switches the
//! TUI to a peer's `rally serve` over the relay). The peer resolves the model against **its own**
//! config, so a chat on `scraping` could only use the providers `scraping` happens to hold. The
//! driving machine sends the credential for the provider it selected — and, when the peer may not
//! have that provider at all, the provider's definition too. The peer uses both in memory and keeps
//! nothing.
//!
//! Nothing here touches disk or the database, by design: this is not configuration, it is a secret
//! and a definition the caller owns for the time it is driving. A file would outlive the turn and a
//! crash would leave it behind; the whole point of the feature is that the machine being driven
//! holds no trace of it afterwards. Expiry is an [`Instant`] and not a clock reading for the same
//! reason: a wall clock that jumps must not extend a credential's life.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;

use rally_ai::credentials::CredentialValue;
use rally_config::decode::Decode;
use rally_config::schema::{JsonRecord, Provider};
// Re-exported so a crate that carries a model over the wire does not have to depend on
// `rally-schema` just to name the type it already receives from this module.
pub use rally_schema::types::ModelRef;

/// How long a supplied credential waits for the turn that asked for it. The driving machine sends
/// the config immediately before the prompt, so this only has to cover the relay round trip and a
/// turn already running here; a longer life is a secret sitting in memory for no reason.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60);

/// One machine's offer for one session: what it supplies, and when it stops being usable.
pub struct Override {
    pub credentials: IndexMap<String, CredentialValue>,
    /// Full provider definitions, for providers this machine may not have. Used as a turn-local
    /// catalog overlay — never merged into this machine's config and never into the shared catalog.
    pub providers: IndexMap<String, Provider>,
    /// The model the driver picked. It outranks this machine's session row for this turn only: a
    /// remote chat's model choice is not persisted here (Phase 54), so the row holds whatever this
    /// machine last ran rather than what the caller asked for.
    pub model: Option<ModelRef>,
    pub expires: Instant,
}

/// Offers no turn has picked up yet, by session id.
static PENDING: Lazy<Mutex<HashMap<String, Override>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// The turns running here right now, by session id: what each took from [`PENDING`] when its first
/// model was resolved. A turn resolves a model more than once (a router switch reloads the context,
/// a compaction resolves its own), and every one of them has to resolve with the driver's
/// credential and see the driver's providers — so the offer is held for the turn, not spent on the
/// first resolution.
static TURNS: Lazy<Mutex<HashMap<String, Turn>>> = Lazy::new(|| Mutex::new(HashMap::new()));

struct Turn {
    /// Turns open on this session at once: a title resolution runs inside its parent's drain.
    open: u32,
    /// Whether this turn already looked in [`PENDING`]. A turn that found nothing must not take an
    /// offer that arrives mid-turn: it belongs to the next prompt, not to this one.
    looked: bool,
    credentials: IndexMap<String, CredentialValue>,
    providers: IndexMap<String, Provider>,
    model: Option<ModelRef>,
}

impl Turn {
    /// Take this session's pending offer into the turn, once.
    fn look(&mut self, session: &str) {
        if self.looked {
            return;
        }
        if let Some(offer) = take(session) {
            self.credentials = offer.credentials;
            self.providers = offer.providers;
            self.model = offer.model;
        }
        self.looked = true;
    }
}

/// Install an override for `session`, replacing any previous one: the newest offer is the one its
/// caller is about to use.
pub fn install(
    session: &str,
    credentials: IndexMap<String, CredentialValue>,
    providers: IndexMap<String, Provider>,
    model: Option<ModelRef>,
    ttl: Duration,
) {
    let mut pending = PENDING.lock();
    // Offers whose turn never came would otherwise pile up for the life of the process — every
    // session ever driven leaves one behind when its prompt is dropped.
    let now = Instant::now();
    pending.retain(|_, offer| offer.expires > now);
    // `Instant + Duration` panics when the sum is not representable, and `ttl` arrives from the
    // wire: a caller asking for `u64::MAX` seconds must not be able to abort whatever is answering
    // the request. Falling back to the default keeps the offer usable rather than dropping it.
    let expires = now.checked_add(ttl).unwrap_or_else(|| now + DEFAULT_TTL);
    pending.insert(session.to_string(), Override { credentials, providers, model, expires });
}

/// Take the override for `session`, if one is present and unexpired.
///
/// Taking removes it: one offer covers exactly one turn, so a machine never keeps using a
/// credential or a definition its driver supplied once.
pub fn take(session: &str) -> Option<Override> {
    let mut pending = PENDING.lock();
    let live = pending.get(session).is_some_and(|offer| offer.expires > Instant::now());
    let offer = pending.remove(session)?;
    live.then_some(offer)
}

/// Drop whatever is pending for `session`.
///
/// For tests, and for a caller that removes a session. Nothing in production calls it today: the
/// TTL bounds the entry, and `install` prunes the expired ones on the next offer.
pub fn forget(session: &str) {
    PENDING.lock().remove(session);
}

/// Whether an override is waiting for `session`. A bool, never the credential, so it is safe for a
/// caller to ask (a driver confirming its own request landed) and for a test to assert on. The
/// value itself is only ever reachable through [`take`]/[`turn_credentials`]/[`turn_providers`].
pub fn pending(session: &str) -> bool {
    PENDING.lock().get(session).is_some_and(|offer| offer.expires > Instant::now())
}

/// Mark the start of a turn resolving models for `session`. The guard ends the turn's hold on its
/// offer when it drops, so the next turn starts from whatever its own driver supplied.
pub fn begin_turn(session: &str) -> TurnGuard {
    let mut turns = TURNS.lock();
    let turn = turns.entry(session.to_string()).or_insert_with(|| Turn {
        open: 0,
        looked: false,
        credentials: IndexMap::new(),
        providers: IndexMap::new(),
        model: None,
    });
    turn.open += 1;
    TurnGuard { session: session.to_string() }
}

/// The credentials `session`'s current turn resolves its provider with, if its driver supplied any.
///
/// `None` means "this machine's own config decides", which is every locally started turn and every
/// session nothing was sent for. Called from model resolution, so it must never block on I/O.
pub fn turn_credentials(session: &str) -> Option<IndexMap<String, CredentialValue>> {
    let mut turns = TURNS.lock();
    let turn = turns.get_mut(session)?;
    turn.look(session);
    (!turn.credentials.is_empty()).then(|| turn.credentials.clone())
}

/// The provider definitions `session`'s current turn must resolve against, if its driver supplied
/// any.
///
/// This is the turn-local overlay: it is returned to be applied to **this turn's** catalog and
/// nowhere else. `None` (or an empty map) means this machine's own catalog is complete, which is
/// every locally started turn.
pub fn turn_providers(session: &str) -> Option<IndexMap<String, Provider>> {
    let mut turns = TURNS.lock();
    let turn = turns.get_mut(session)?;
    turn.look(session);
    (!turn.providers.is_empty()).then(|| turn.providers.clone())
}

/// The model `session`'s current turn must run, if its driver picked one.
///
/// This is the other half of Phase 54: that phase stopped a remote choice from being persisted on
/// the server's session row, and this carries the choice for the one turn it was made for. `None`
/// means this machine's own row and configured default decide, which is every locally started turn.
///
/// It outranks the session row rather than being filtered by it, so a model this machine cannot
/// resolve fails as `Unavailable` instead of quietly running some other model the caller never
/// picked — the silent substitution is the exact bug this exists to remove.
pub fn turn_model(session: &str) -> Option<ModelRef> {
    let mut turns = TURNS.lock();
    let turn = turns.get_mut(session)?;
    turn.look(session);
    turn.model.clone()
}

/// Ends a turn's hold on its offer (see [`begin_turn`]).
pub struct TurnGuard {
    session: String,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let mut turns = TURNS.lock();
        let Some(turn) = turns.get_mut(&self.session) else { return };
        turn.open = turn.open.saturating_sub(1);
        if turn.open == 0 {
            turns.remove(&self.session);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What may not be carried
// ---------------------------------------------------------------------------------------------

/// Whether a provider definition may travel to the machine being driven, and if not, why.
///
/// Three things are refused, and each for a reason about *meaning*, not about size:
///
/// - `env` names environment variables on whichever machine evaluates them. It is config-schema
///   only: the key path is what `credentials` already carries, and a definition that says "read
///   `HMS1_API_KEY` here" would silently read a different key — or none.
/// - `canonical` makes the provider inherit another provider's catalog definition, and that other
///   provider's identity is the one this machine signs in with. The driver has no business
///   substituting it.
/// - a loopback endpoint (`localhost`, `127.0.0.0/8`, `::1`, `0.0.0.0`) means "this machine".
///   Carrying `ollama` at `127.0.0.1:11434` would make the peer call *itself* and quietly use the
///   wrong runtime — the worst kind of failure, because the turn would succeed with the wrong
///   model.
pub fn refusal_reason(provider: &Provider) -> Option<String> {
    if let Some(env) = provider.env.as_ref().filter(|e| !e.is_empty()) {
        return Some(format!(
            "it authenticates with env {env:?}, which is config-schema only: the key travels as the \
             credential, not as part of a definition"
        ));
    }
    if let Some(canonical) = &provider.canonical {
        return Some(format!(
            "it sets canonical `{canonical}`, which resolves to the identity this machine signs in \
             with; the driver cannot substitute that"
        ));
    }
    for (label, endpoint) in endpoints(provider) {
        if loopback_host(&endpoint).is_some() {
            return Some(format!(
                "its {label} is a loopback endpoint ({endpoint}), which means this machine: carrying \
                 it would make this machine call itself instead of the driver's server"
            ));
        }
    }
    None
}

/// Refuse the whole offer when one of its definitions may not travel.
///
/// One bad entry fails the request rather than being dropped: a driver that is told `provider x
/// cannot be carried: …` can fix its config, while a silently dropped definition turns into a
/// `ProviderNotFound` several steps later with nothing pointing at the cause.
pub fn validate(providers: &IndexMap<String, Provider>) -> Result<(), String> {
    for (id, provider) in providers {
        if let Some(reason) = refusal_reason(provider) {
            return Err(format!("provider `{id}` cannot be carried: {reason}"));
        }
    }
    Ok(())
}

/// Decode and check a `providers` section arriving from another machine.
///
/// The wire carries the section as raw JSON — the config document's own shape — so a driver can
/// send exactly what its `rally.json` holds. Each entry is decoded through the schema's `Decode`,
/// which is the same path a config file takes; anything that would not decode there is refused
/// here by name rather than accepted and quietly ignored. Then [`validate`] applies the rules about
/// what may travel at all.
pub fn decode_definitions(section: &IndexMap<String, Value>) -> Result<IndexMap<String, Provider>, String> {
    let mut out: IndexMap<String, Provider> = IndexMap::new();
    for (id, raw) in section {
        let provider = Provider::decode(raw).ok_or_else(|| {
            format!("provider `{id}` cannot be carried: it is not a valid provider definition")
        })?;
        out.insert(id.clone(), provider);
    }
    validate(&out)?;
    Ok(out)
}

/// Every endpoint a definition would send a request to, with the field it came from.
fn endpoints(provider: &Provider) -> Vec<(String, String)> {
    fn base_url(settings: Option<&JsonRecord>) -> Option<&str> {
        settings?.get("baseURL")?.as_str()
    }
    let mut out = Vec::new();
    if let Some(url) = base_url(provider.settings.as_ref().map(|s| &s.rest)) {
        out.push(("settings.baseURL".to_string(), url.to_string()));
    }
    for (id, model) in provider.models.iter().flatten() {
        if let Some(url) = base_url(model.settings.as_ref().map(|s| &s.rest)) {
            out.push((format!("models.{id}.settings.baseURL"), url.to_string()));
        }
    }
    out
}

/// The host an endpoint addresses, with or without a scheme, a port or a path.
fn host_of(endpoint: &str) -> Option<String> {
    let rest = endpoint.trim();
    let rest = match rest.split_once("://") {
        Some((_, rest)) => rest,
        None => rest,
    };
    // Userinfo (`user:pass@host`) is not the host.
    let rest = rest.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.is_empty() {
        return None;
    }
    // An IPv6 literal is bracketed, and its own colons are not a port separator.
    if let Some(inner) = authority.strip_prefix('[') {
        return inner.split(']').next().map(|host| host.to_string());
    }
    Some(authority.split(':').next().unwrap_or(authority).to_string())
}

/// The loopback host an endpoint names, if it names one.
fn loopback_host(endpoint: &str) -> Option<String> {
    let host = host_of(endpoint)?;
    let lower = host.to_ascii_lowercase();
    let loopback = lower == "localhost"
        || lower.ends_with(".localhost")
        // `::1` and its long form; `::` is the unspecified address, which is every local interface.
        || lower == "::1"
        || lower == "0:0:0:0:0:0:0:1"
        || lower == "::"
        // `0.0.0.0` is a bind address, but as an endpoint it still means "here".
        || lower == "0.0.0.0"
        // The whole of 127.0.0.0/8 is loopback, not only 127.0.0.1.
        || lower.starts_with("127.");
    loopback.then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(key: &str) -> IndexMap<String, CredentialValue> {
        let mut map = IndexMap::new();
        map.insert("hms1".to_string(), CredentialValue::Key { key: key.into(), metadata: None });
        map
    }

    fn no_providers() -> IndexMap<String, Provider> {
        IndexMap::new()
    }

    fn no_credentials() -> IndexMap<String, CredentialValue> {
        IndexMap::new()
    }

    fn provider(settings: Value) -> Provider {
        Provider::decode(&settings).expect("a valid provider definition")
    }

    #[test]
    fn an_installed_override_is_taken_once() {
        let session = "ses_turn_config_once";
        install(session, credential("sk-once"), no_providers(), None, DEFAULT_TTL);

        let taken = take(session).expect("the offer is there");
        assert!(matches!(taken.credentials.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == "sk-once"));
        assert!(take(session).is_none(), "one offer covers one turn, not every turn after it");
        assert!(!pending(session));
    }

    #[test]
    fn an_expired_override_is_not_taken() {
        let session = "ses_turn_config_expired";
        // `Duration::ZERO` expires the offer the instant it is installed, without moving the clock.
        install(session, credential("sk-expired"), no_providers(), None, Duration::ZERO);

        assert!(take(session).is_none(), "a stale credential must never be used");
        assert!(!pending(session), "and it is dropped, not left to expire again");
    }

    #[test]
    fn an_unrepresentable_ttl_falls_back_to_the_default_instead_of_panicking() {
        let session = "ses_turn_config_overflow";
        // `Duration::MAX` is a legal `Duration` but `Instant::now() + Duration::MAX` is not: the add
        // panics, and this runs inside the responder that answers a peer. The offer must survive the
        // bad number as a normal default-length one.
        install(session, credential("sk-overflow"), no_providers(), None, Duration::MAX);

        assert!(pending(session), "an unusable ttl must not silently discard the credential");
        assert!(take(session).is_some());
    }

    #[test]
    fn forget_clears_a_live_override() {
        let session = "ses_turn_config_forget";
        install(session, credential("sk-forget"), no_providers(), None, DEFAULT_TTL);
        assert!(pending(session));

        forget(session);
        assert!(!pending(session));
        assert!(take(session).is_none());
    }

    #[test]
    fn every_resolution_of_one_turn_uses_the_supplied_credential() {
        let session = "ses_turn_config_turn";
        install(session, credential("sk-turn"), no_providers(), None, DEFAULT_TTL);

        {
            let _turn = begin_turn(session);
            let supplied = turn_credentials(session).expect("the driver's credential");
            assert!(matches!(supplied.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == "sk-turn"));
            // A reload within the same turn (the router switching account, a compaction) still
            // resolves with it, which is why the first lookup does not spend it.
            assert!(turn_credentials(session).is_some());
        }

        assert!(!pending(session), "the turn took the offer");
        assert!(turn_credentials(session).is_none(), "and the next turn starts from its own driver");
    }

    #[test]
    fn a_turn_that_never_resolves_leaves_the_offer_for_the_real_prompt() {
        let session = "ses_turn_config_control";
        install(session, credential("sk-control"), no_providers(), None, DEFAULT_TTL);

        // A control-only drain (a session removal, a move) runs no model; it must not eat the offer
        // the prompt behind it is waiting to use.
        drop(begin_turn(session));
        assert!(pending(session));

        let _turn = begin_turn(session);
        assert!(turn_credentials(session).is_some());
    }

    #[test]
    fn an_offer_arriving_mid_turn_belongs_to_the_next_one() {
        let session = "ses_turn_config_late";
        let _turn = begin_turn(session);
        assert!(turn_credentials(session).is_none(), "this turn started with nothing");

        install(session, credential("sk-late"), no_providers(), None, DEFAULT_TTL);
        assert!(
            turn_credentials(session).is_none(),
            "a turn that already looked does not take an offer that arrived after it started"
        );
        assert!(pending(session), "it stays for the prompt that follows");
    }

    #[test]
    fn without_a_turn_nothing_is_consumed() {
        let session = "ses_turn_config_no_turn";
        install(session, credential("sk-idle"), no_providers(), None, DEFAULT_TTL);
        // Resolution outside a turn (`session.generated` text, a title for an idle chat) must not
        // spend the credential the next prompt needs.
        assert!(turn_credentials(session).is_none());
        assert!(pending(session));
    }

    // ---- the driver's model choice -------------------------------------------------------------

    fn picked(provider: &str, id: &str) -> ModelRef {
        ModelRef { id: id.into(), provider_id: provider.into(), variant: None }
    }

    #[test]
    fn the_drivers_model_choice_reaches_the_turn_that_asked_for_it() {
        let session = "ses_turn_config_model";
        install(session, no_credentials(), no_providers(), Some(picked("cantrust", "deepseek")), DEFAULT_TTL);

        {
            let _turn = begin_turn(session);
            assert_eq!(turn_model(session), Some(picked("cantrust", "deepseek")));
            // A turn resolves more than once (a router switch, a compaction), and every one of them
            // has to see the same pick — so the first lookup does not spend it.
            assert_eq!(turn_model(session), Some(picked("cantrust", "deepseek")));
        }

        assert!(!pending(session), "the turn took the offer");
        assert_eq!(turn_model(session), None, "and the next turn runs on this machine's own model");
    }

    #[test]
    fn a_model_alone_is_a_real_offer() {
        let session = "ses_turn_config_model_only";
        // No credential and no definition: a provider this machine already holds still needs the
        // caller's pick, because Phase 54 keeps that pick on the caller's side.
        install(session, no_credentials(), no_providers(), Some(picked("mock", "m1")), DEFAULT_TTL);

        assert!(pending(session), "a model with nothing beside it is not an empty offer");
        let _turn = begin_turn(session);
        assert_eq!(turn_model(session), Some(picked("mock", "m1")));
    }

    #[test]
    fn a_local_turn_has_no_model_choice_of_its_own() {
        let session = "ses_turn_config_model_local";
        // Nothing was sent: the session row and the configured default decide, as always.
        let _turn = begin_turn(session);
        assert_eq!(turn_model(session), None);
    }

    #[test]
    fn a_model_arriving_mid_turn_belongs_to_the_next_one() {
        let session = "ses_turn_config_model_late";
        let _turn = begin_turn(session);
        assert_eq!(turn_model(session), None, "this turn started with nothing");

        install(session, no_credentials(), no_providers(), Some(picked("cantrust", "deepseek")), DEFAULT_TTL);
        assert_eq!(turn_model(session), None, "a turn that already looked does not take a later offer");
        assert!(pending(session), "it stays for the prompt that follows");
    }

    // ---- carried provider definitions ---------------------------------------------------------

    fn carried(id: &str) -> Provider {
        provider(serde_json::json!({
            "name": "Carried",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": format!("https://{id}.example.com/v1") },
            "models": { "m1": { "name": "Carried One" } }
        }))
    }

    fn with_provider(id: &str) -> IndexMap<String, Provider> {
        let mut map = IndexMap::new();
        map.insert(id.to_string(), carried(id));
        map
    }

    #[test]
    fn a_carried_definition_is_held_for_the_turn_and_dropped_after_it() {
        let session = "ses_turn_config_provider_turn";
        install(session, no_credentials(), with_provider("cantrust"), None, DEFAULT_TTL);

        {
            let _turn = begin_turn(session);
            let providers = turn_providers(session).expect("the driver's definition");
            assert_eq!(providers.len(), 1);
            assert!(providers.contains_key("cantrust"));
            // Every resolution of the turn sees it, like the credential.
            assert!(turn_providers(session).is_some());
            // And the credential half is still reachable: one offer, two halves, one latch.
            assert!(turn_credentials(session).is_none(), "this offer carried no credential");
        }

        assert!(!pending(session), "the turn took the offer");
        assert!(turn_providers(session).is_none(), "and the next turn resolves against this machine's own config");
    }

    #[test]
    fn the_credential_and_the_definition_of_one_offer_are_taken_together() {
        let session = "ses_turn_config_both_halves";
        install(session, credential("sk-both"), with_provider("cantrust"), None, DEFAULT_TTL);

        let _turn = begin_turn(session);
        // Whichever half the turn asks for first takes the whole offer, so the other half is not
        // left behind for a later turn.
        assert!(turn_providers(session).is_some());
        assert!(turn_credentials(session).is_some());
    }

    #[test]
    fn a_provider_that_is_plain_http_may_be_carried() {
        let p = provider(serde_json::json!({
            "name": "Remote",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "https://api.cantrustai.xyz/v1", "apiKey": "sk-x" },
            "models": { "m1": {} }
        }));
        assert_eq!(refusal_reason(&p), None);
        let mut map = IndexMap::new();
        map.insert("cantrust".to_string(), p);
        assert!(validate(&map).is_ok());
    }

    #[test]
    fn a_loopback_endpoint_is_refused_and_the_reason_says_loopback() {
        for endpoint in [
            "http://127.0.0.1:11434/v1",
            "http://localhost:11434/v1",
            "http://[::1]:11434/v1",
            "http://0.0.0.0:11434",
            // No scheme and no port: still loopback.
            "127.0.0.1",
            "localhost",
            // A port on its own, with no scheme: `localhost:11434` is not a URL scheme.
            "localhost:11434",
            "http://127.0.0.53:8080",
            // A path after the host must not hide it.
            "https://LOCALHOST/v1",
        ] {
            let p = provider(serde_json::json!({
                "name": "Ollama",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": { "baseURL": endpoint },
                "models": { "llama": {} }
            }));
            let reason = refusal_reason(&p).unwrap_or_else(|| panic!("{endpoint} must be refused"));
            assert!(reason.contains("loopback"), "{endpoint}: {reason}");
            assert!(reason.contains(endpoint), "the reason names the endpoint: {reason}");
        }
    }

    #[test]
    fn a_per_model_loopback_endpoint_is_refused_too() {
        // A definition can put the endpoint on the model instead of the provider; the peer would
        // still call itself, so the same rule has to see it there.
        let p = provider(serde_json::json!({
            "name": "Mixed",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "https://api.example.com/v1" },
            "models": { "local": { "settings": { "baseURL": "http://127.0.0.1:8000/v1" } } }
        }));
        let reason = refusal_reason(&p).expect("the model's endpoint is loopback");
        assert!(reason.contains("models.local.settings.baseURL"), "{reason}");
    }

    #[test]
    fn an_env_provider_is_refused_by_name() {
        let p = provider(serde_json::json!({
            "name": "Env",
            "env": ["HMS1_API_KEY"],
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "https://api.example.com/v1" },
            "models": { "m1": {} }
        }));
        let reason = refusal_reason(&p).expect("env cannot travel");
        assert!(reason.contains("env"), "{reason}");
        assert!(reason.contains("HMS1_API_KEY"), "{reason}");
    }

    #[test]
    fn a_canonical_provider_is_refused_by_name() {
        let p = provider(serde_json::json!({
            "name": "Alias",
            "canonical": "openai",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "https://api.example.com/v1" },
            "models": { "m1": {} }
        }));
        let reason = refusal_reason(&p).expect("canonical cannot travel");
        assert!(reason.contains("canonical"), "{reason}");
        assert!(reason.contains("openai"), "{reason}");
    }

    #[test]
    fn one_unusable_definition_fails_the_whole_offer() {
        let mut map = with_provider("cantrust");
        map.insert(
            "ollama".to_string(),
            provider(serde_json::json!({
                "name": "Ollama",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": { "baseURL": "http://127.0.0.1:11434/v1" },
                "models": { "llama": {} }
            })),
        );
        let err = validate(&map).expect_err("one bad entry refuses the offer");
        assert!(err.contains("ollama"), "the error names the provider: {err}");
        assert!(err.contains("loopback"), "{err}");
    }
}
