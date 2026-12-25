//! A provider definition a driver carries reaches the turn it drives, and nothing else.
//!
//! The peer resolves a session's model against a catalog built from **its own** config. A chat driven
//! from another machine may name a provider the peer has never heard of, so the driver sends the
//! definition too (`chat.turn`) and the peer resolves that turn against an overlay of it. The whole
//! risk is in the word "overlay": the catalog is built once per location and shared with every
//! session there, so a definition folded into it would hand the driver's provider — and its key — to
//! chats the driver is not driving. These tests are about exactly that boundary.

use std::sync::Arc;

use rally_ai::credentials::CredentialValue;
use rally_ai::route::auth::AuthInput;
use rally_config::schema::{Entry, Info, Provider};
use rally_core::models::Models;
use rally_core::plugin_request::Kind;
use rally_schema::types::ModelRef;
use serde_json::json;

const KEY: &str = "/loc";

/// The peer's own config: one provider, `mock`, at its own endpoint.
fn entries() -> Vec<Entry> {
    let info = Info::from_value(&json!({
        "model": "mock/m1",
        "providers": {"mock": {
            "name": "Mock",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": "http://127.0.0.1:9/v1", "apiKey": "on-disk"},
            "models": {"m1": {"name": "Mock One"}}
        }}
    }))
    .expect("config document");
    vec![Entry::document(None, info)]
}

struct Env {
    _home: tempfile::TempDir,
    models: Arc<Models>,
}

async fn setup() -> Env {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: every test in this binary sets the same values before any client reads them.
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", home.path());
        for name in ["GITHUB_TOKEN", "RALLY_API_KEY", "OPENCODE_API_KEY"] {
            std::env::remove_var(name);
        }
    }
    let root = home.path();
    let global = Arc::new(rally_util::Global {
        home: root.to_path_buf(),
        data: root.join("data"),
        cache: root.join("cache"),
        config: root.join("config"),
        state: root.join("state"),
        tmp: root.join("tmp"),
        bin: root.join("cache/bin"),
        log: root.join("data/log"),
        repos: root.join("data/repos"),
    });
    let db = rally_storage::Database::memory().unwrap();
    let bus = rally_core::bus::Bus::new(db.clone());
    let models = Arc::new(Models::new(db.clone(), bus.clone(), "latest", "1.2.3"));
    models.set_plugins(rally_core::plugins::Plugins::new(global, db, bus, "1.2.3"));
    models.integrations_for(Some(KEY));
    Env { _home: home, models }
}

fn model(provider: &str, id: &str) -> ModelRef {
    ModelRef { id: id.into(), provider_id: provider.into(), variant: None }
}

/// One carried definition, decoded the way the responder decodes it.
fn carried(id: &str, base_url: &str) -> Provider {
    let mut section = indexmap::IndexMap::new();
    section.insert(
        id.to_string(),
        json!({
            "name": "Carried",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": base_url, "apiKey": format!("sk-{id}") },
            "models": { "m1": { "name": "Carried One" } }
        }),
    );
    rally_core::turn_config::decode_definitions(&section).expect("a carryable definition").shift_remove(id).unwrap()
}

/// Install an offer for `session` holding `providers` and nothing else.
fn offer(session: &str, providers: Vec<Provider>, id: &str) {
    let mut map = indexmap::IndexMap::new();
    for provider in providers {
        map.insert(id.to_string(), provider);
    }
    rally_core::turn_config::install(
        session,
        indexmap::IndexMap::new(),
        map,
        None,
        rally_core::turn_config::DEFAULT_TTL,
    );
}

/// The `baseURL` the turn's model would actually send to, read off the resolved route rather than the
/// catalog: a catalog entry proves a definition exists, not that the request uses it.
async fn endpoint(env: &Env, catalog: &rally_ai::catalog::Catalog, session: &str, r: &ModelRef) -> String {
    let resolved = env
        .models
        .resolve_for_session(Some(KEY), catalog, session, Some(r), None, Kind::Primary, "build")
        .await
        .expect("the model resolves");
    resolved.language_model.route.endpoint.base_url.clone().unwrap_or_default()
}

/// The `authorization` header the turn's model would send.
async fn authorization(env: &Env, catalog: &rally_ai::catalog::Catalog, session: &str, r: &ModelRef) -> String {
    let resolved = env
        .models
        .resolve_for_session(Some(KEY), catalog, session, Some(r), None, Kind::Primary, "build")
        .await
        .expect("the model resolves");
    let auth = resolved.language_model.route.auth.clone();
    let input = AuthInput {
        method: "POST",
        url: "http://127.0.0.1:9/v1/chat/completions",
        body: "{}",
        headers: Default::default(),
    };
    let headers = rally_ai::route::auth::apply(&*auth, input).await.expect("the key is present");
    headers.get("authorization").cloned().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_the_peer_does_not_have_resolves_from_the_carried_definition() {
    let env = setup().await;
    let session = "ses_carried_absent";
    offer(session, vec![carried("cantrust", "https://api.cantrustai.xyz/v1")], "cantrust");

    let (endpoint_url, header) = {
        let _turn = rally_core::turn_config::begin_turn(session);
        let catalog = env.models.catalog_for_session(&entries(), Some(KEY), session).await.unwrap();
        // The peer's own config knows nothing about it...
        assert!(catalog.provider("cantrust").is_some(), "the turn's catalog holds the carried definition");
        let r = model("cantrust", "m1");
        (endpoint(&env, &catalog, session, &r).await, authorization(&env, &catalog, session, &r).await)
    };

    assert_eq!(endpoint_url, "https://api.cantrustai.xyz/v1", "the turn calls the driver's endpoint");
    assert_eq!(header, "Bearer sk-cantrust", "with the key the definition itself carries");

    // And it is gone from the next turn: `catalog_for_session` builds a fresh overlay each call and
    // the offer was spent, so the machine's own config is the whole catalog again.
    let after = env.models.catalog_for_session(&entries(), Some(KEY), session).await.unwrap();
    assert!(after.provider("cantrust").is_none(), "the definition did not outlive its turn");
    assert!(after.provider("mock").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carried_definition_overrides_the_peers_own_for_one_turn_only() {
    let env = setup().await;
    let session = "ses_carried_override";
    // Both machines have `mock`, with different endpoints and keys: the driver's must win for its
    // turn, which is what "run this chat on my provider" means.
    offer(session, vec![carried("mock", "https://driver.example.com/v1")], "mock");

    let (endpoint_url, header) = {
        let _turn = rally_core::turn_config::begin_turn(session);
        let catalog = env.models.catalog_for_session(&entries(), Some(KEY), session).await.unwrap();
        let r = model("mock", "m1");
        (endpoint(&env, &catalog, session, &r).await, authorization(&env, &catalog, session, &r).await)
    };
    assert_eq!(endpoint_url, "https://driver.example.com/v1");
    assert_eq!(header, "Bearer sk-mock");

    // The peer's own definition is back for the next turn, unchanged.
    let next = {
        let _turn = rally_core::turn_config::begin_turn(session);
        let catalog = env.models.catalog_for_session(&entries(), Some(KEY), session).await.unwrap();
        let r = model("mock", "m1");
        (endpoint(&env, &catalog, session, &r).await, authorization(&env, &catalog, session, &r).await)
    };
    assert_eq!(next.0, "http://127.0.0.1:9/v1");
    assert_eq!(next.1, "Bearer on-disk");
}

/// The no-leak proof. If the overlay were folded into the location's cached catalog instead of a new
/// value, this is the test that fails: the peer's *own* session in the same location would resolve
/// against the driver's provider.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peers_own_session_in_the_same_location_sees_only_its_own_providers() {
    let env = setup().await;
    let config = entries();
    // The location's catalog, built before the driver's turn and handed to its own chats.
    let own = env.models.catalog_at(&config, Some(KEY)).await.unwrap();
    assert!(own.provider("cantrust").is_none());

    let session = "ses_carried_leak";
    offer(session, vec![carried("cantrust", "https://api.cantrustai.xyz/v1")], "cantrust");
    {
        let _turn = rally_core::turn_config::begin_turn(session);
        let driven = env.models.catalog_for_session(&config, Some(KEY), session).await.unwrap();
        assert!(driven.provider("cantrust").is_some(), "the driven turn resolves against it");
        // A new value, not the shared one: the driver's provider never enters the cached catalog.
        assert!(!driven.ptr_eq(&own), "the overlay must be its own catalog, not the shared one");
    }

    // The same location, asked again by anybody else, is byte-for-byte the catalog it was.
    let after = env.models.catalog_at(&config, Some(KEY)).await.unwrap();
    assert!(after.ptr_eq(&own), "the shared catalog was not rebuilt or mutated by the overlay");
    assert!(after.provider("cantrust").is_none(), "the peer's own chats cannot see the driver's provider");

    // And a session nothing was sent for gets exactly that catalog, with no overlay at all.
    let local = env.models.catalog_for_session(&config, Some(KEY), "ses_local_untouched").await.unwrap();
    assert!(local.ptr_eq(&own), "no offer means the shared catalog itself, not a copy");
    assert!(local.provider("cantrust").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_carried_credential_and_definition_are_applied_together() {
    let env = setup().await;
    let session = "ses_carried_both";
    // The provider is the peer's own, but the key is the driver's: the credential half and the
    // definition half of one offer must both land on the same turn.
    let mut credentials = indexmap::IndexMap::new();
    credentials.insert("mock".to_string(), CredentialValue::Key { key: "sk-from-driver".into(), metadata: None });
    let mut providers = indexmap::IndexMap::new();
    providers.insert("mock".to_string(), carried("mock", "https://driver.example.com/v1"));
    rally_core::turn_config::install(session, credentials, providers, None, rally_core::turn_config::DEFAULT_TTL);

    let (endpoint_url, header) = {
        let _turn = rally_core::turn_config::begin_turn(session);
        let catalog = env.models.catalog_for_session(&entries(), Some(KEY), session).await.unwrap();
        let r = model("mock", "m1");
        (endpoint(&env, &catalog, session, &r).await, authorization(&env, &catalog, session, &r).await)
    };
    assert_eq!(endpoint_url, "https://driver.example.com/v1", "the carried definition");
    // The credential is the driver's, not the definition's `apiKey`: the credential is the half that
    // says "sign in as me", and a definition's inline key is only what a peer with neither uses.
    assert_eq!(header, "Bearer sk-from-driver");
}
