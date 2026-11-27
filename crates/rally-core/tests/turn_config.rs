//! `chat.turn` end to end on the machine being driven: a credential a driver supplies is what the
//! turn's model resolves with, it wins over this machine's own credential for that provider, and it
//! stops applying when the turn ends. Every assertion reads a real auth header built by the real
//! resolver — not a field a test could satisfy while the request itself still carried the old key.

use std::sync::Arc;

use rally_config::schema::{Entry, Info};
use rally_core::models::Models;
use rally_core::plugin_request::Kind;
use rally_ai::credentials::CredentialValue;
use rally_ai::route::auth::AuthInput;
use rally_schema::types::ModelRef;
use serde_json::json;

const KEY: &str = "/loc";

/// One mock provider whose configured key is the string a local install would hold.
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
        std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("OPENCODE_TEST_HOME", home.path());
        for name in ["GITHUB_TOKEN", "OPENCODE_API_KEY"] {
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

fn model() -> ModelRef {
    ModelRef { id: "m1".into(), provider_id: "mock".into(), variant: None }
}

/// The `authorization` header the resolved model would send, which is where a credential actually
/// lands. Reading the settings map instead would pass while the request carried something else.
async fn authorization(env: &Env, catalog: &rally_ai::catalog::Catalog, session: &str) -> String {
    let resolved = env
        .models
        .resolve_for_session(Some(KEY), catalog, session, Some(&model()), None, Kind::Primary, "build")
        .await
        .expect("the mock model resolves");
    let auth = resolved.language_model.route.auth.clone();
    let input = AuthInput { method: "POST", url: "http://127.0.0.1:9/v1/chat/completions", body: "{}", headers: Default::default() };
    let headers = rally_ai::route::auth::apply(&*auth, input).await.expect("the key is present");
    headers.get("authorization").cloned().unwrap_or_default()
}

fn supplied(secret: &str) -> indexmap::IndexMap<String, CredentialValue> {
    let mut map = indexmap::IndexMap::new();
    map.insert("mock".to_string(), CredentialValue::Key { key: secret.into(), metadata: None });
    map
}

/// No carried definitions: these tests are about the credential half of an offer.
fn carried() -> indexmap::IndexMap<String, rally_config::schema::Provider> {
    indexmap::IndexMap::new()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_supplied_credential_the_configured_key_is_used() {
    let env = setup().await;
    let catalog = env.models.catalog_at(&entries(), Some(KEY)).await.unwrap();

    assert_eq!(authorization(&env, &catalog, "ses_local").await, "Bearer on-disk");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_supplied_credential_wins_over_the_configured_key() {
    let env = setup().await;
    let catalog = env.models.catalog_at(&entries(), Some(KEY)).await.unwrap();

    let session = "ses_remote_driver";
    rally_core::turn_config::install(session, supplied("sk-from-driver"), carried(), rally_core::turn_config::DEFAULT_TTL);
    let header = {
        let _turn = rally_core::turn_config::begin_turn(session);
        authorization(&env, &catalog, session).await
    };

    assert_eq!(
        header, "Bearer sk-from-driver",
        "the driver's credential must be what the turn's request carries, not this machine's key"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_supplied_credential_stops_applying_after_its_turn() {
    let env = setup().await;
    let catalog = env.models.catalog_at(&entries(), Some(KEY)).await.unwrap();
    let session = "ses_remote_then_local";
    rally_core::turn_config::install(session, supplied("sk-one-turn"), carried(), rally_core::turn_config::DEFAULT_TTL);

    let remote = {
        let _turn = rally_core::turn_config::begin_turn(session);
        authorization(&env, &catalog, session).await
    };
    assert_eq!(remote, "Bearer sk-one-turn");

    // The next turn is this machine's own (its driver sent nothing), so the configured key is back.
    // This is what "one turn only" means in practice: the peer does not keep serving the old key.
    let local = {
        let _turn = rally_core::turn_config::begin_turn(session);
        authorization(&env, &catalog, session).await
    };
    assert_eq!(local, "Bearer on-disk");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_the_driver_did_not_name_keeps_the_configured_key() {
    let env = setup().await;
    let catalog = env.models.catalog_at(&entries(), Some(KEY)).await.unwrap();
    let session = "ses_other_provider";
    // A credential for a provider this turn does not resolve must not be applied to another one:
    // the driver names providers, so "use my anthropic key" cannot become "use it for everything".
    let mut map = indexmap::IndexMap::new();
    map.insert("anthropic".to_string(), CredentialValue::Key { key: "sk-anthropic".into(), metadata: None });
    rally_core::turn_config::install(session, map, carried(), rally_core::turn_config::DEFAULT_TTL);

    let header = {
        let _turn = rally_core::turn_config::begin_turn(session);
        authorization(&env, &catalog, session).await
    };
    assert_eq!(header, "Bearer on-disk");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_offer_falls_back_to_the_configured_key() {
    let env = setup().await;
    let catalog = env.models.catalog_at(&entries(), Some(KEY)).await.unwrap();
    let session = "ses_expired_offer";
    // The driver's machine died before this turn: the offer must not be used, ever.
    rally_core::turn_config::install(session, supplied("sk-stale"), carried(), std::time::Duration::ZERO);

    let header = {
        let _turn = rally_core::turn_config::begin_turn(session);
        authorization(&env, &catalog, session).await
    };
    assert_eq!(header, "Bearer on-disk");
}
