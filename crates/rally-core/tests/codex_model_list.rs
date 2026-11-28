//! The Codex model list at runtime (`packages/core/test/plugin/provider-openai.test.ts`): the account's
//! `/models` answer is fetched from the Codex backend with its required `client_version`, decoded and
//! offered as the catalog allow-list instead of the version heuristic. The request goes to a local mock.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use parking_lot::Mutex;
use rally_ai::credentials::store::CreateCredential;
use rally_ai::credentials::CredentialValue;
use rally_core::models::Models;
use rally_core::plugins::Plugins;
use rally_core::openai::{CODEX_MODELS_FETCH, CODEX_MODELS_URL_OVERRIDE};
use serde_json::{Value, json};

const KEY: &str = "/loc";
const FAR: u64 = 4_102_444_800_000;

/// The two request URLs are process-wide environment, so these tests must not overlap.
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Default)]
struct Api {
    /// `(query, authorization, account)` of every request.
    requests: Mutex<Vec<(String, Option<String>, Option<String>)>>,
    status: Mutex<u16>,
    body: Mutex<Value>,
}

async fn serve(api: Arc<Api>) -> String {
    async fn models(
        State(api): State<Arc<Api>>,
        headers: HeaderMap,
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> (StatusCode, Json<Value>) {
        let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(String::from);
        let account = headers.get("chatgpt-account-id").and_then(|v| v.to_str().ok()).map(String::from);
        api.requests.lock().push((query.unwrap_or_default(), auth, account));
        (StatusCode::from_u16(*api.status.lock()).unwrap(), Json(api.body.lock().clone()))
    }
    let app: Router = Router::new().route("/models", get(models)).with_state(api);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn setup() -> (Arc<Models>, Arc<Plugins>) {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: every test of this binary sets the same values before reading them.
    unsafe {
        std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("OPENCODE_TEST_HOME", home.path());
        for name in ["OPENAI_API_KEY", "OPENCODE_API_KEY", "GITHUB_TOKEN"] {
            std::env::remove_var(name);
        }
    }
    let root = home.path().to_path_buf();
    let global = Arc::new(rally_util::Global {
        home: root.clone(),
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
    let plugins = Plugins::new(global, db, bus, "1.2.3");
    models.set_plugins(plugins.clone());
    (models, plugins)
}

fn catalog_body() -> Value {
    json!({"models": [
        {"slug": "gpt-9-sol", "display_name": "GPT-9 Sol", "visibility": "list", "supported_in_api": true, "priority": 2, "context_window": 900_000,
         "additional_speed_tiers": ["fast"], "effective_context_window_percent": 90},
        {"slug": "gpt-9-luna", "display_name": "GPT-9 Luna", "visibility": "list", "supported_in_api": true, "priority": 1, "context_window": 200_000},
        {"slug": "gpt-9-review", "display_name": "GPT-9 Review", "visibility": "hide", "supported_in_api": true, "priority": 3, "context_window": 200_000},
    ]})
}

#[tokio::test]
async fn fetches_the_account_model_list_and_filters_the_catalog_by_it() {
    let _env = ENV.lock().unwrap();
    let api = Arc::new(Api { status: Mutex::new(200), body: Mutex::new(catalog_body()), ..Default::default() });
    let base = serve(api.clone()).await;
    // SAFETY: every test of this binary sets the same values, before any client reads them.
    unsafe {
        std::env::set_var(CODEX_MODELS_URL_OVERRIDE, &base);
        std::env::set_var(CODEX_MODELS_FETCH, "1");
    }
    let (models, plugins) = setup();
    let store = models.integrations.store();
    store
        .create(CreateCredential {
            id: None,
            integration_id: "openai".into(),
            value: CredentialValue::Oauth {
                method_id: "chatgpt-browser".into(),
                refresh: "fake-refresh".into(),
                access: "fake-access".into(),
                expires: FAR,
                metadata: Some(json!({"accountID": "acct_123"}).as_object().unwrap().clone()),
            },
            label: None,
            activate: Some(true),
        })
        .await
        .unwrap();
    let entries = vec![rally_config::schema::Entry::document(
        None,
        rally_config::schema::Info::from_value(&json!({})).unwrap(),
    )];
    let catalog = models.catalog_at(&entries, Some(KEY)).await.unwrap();
    assert_eq!(plugins.openai.get(KEY), rally_ai::catalog::openai::SignIn::Codex { account_id: Some("acct_123".into()) });
    let fetched = plugins.openai.catalog(KEY).expect("the first build waited for the /models fetch");

    // The request Codex sends: client_version is mandatory, and it authenticates with the token and
    // the account id.
    let requests = api.requests.lock();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].0.starts_with("client_version="), "{}", requests[0].0);
    let version = requests[0].0.trim_start_matches("client_version=");
    assert_eq!(version, rally_util::version::VERSION);
    assert_eq!(requests[0].1.as_deref(), Some("Bearer fake-access"));
    assert_eq!(requests[0].2.as_deref(), Some("acct_123"));
    drop(requests);

    // Priority order, visibility, and the catalog's own window arithmetic.
    let visible: Vec<&str> = fetched.visible().map(|m| m.slug.as_str()).collect();
    assert_eq!(visible, ["gpt-9-luna", "gpt-9-sol"]);
    assert_eq!(fetched.default_model().map(|m| m.slug.as_str()), Some("gpt-9-luna"));

    let luna = catalog.model("openai", "gpt-9-luna").unwrap();
    assert!(luna.enabled);
    assert_eq!(luna.name, "GPT-9 Luna");
    assert_eq!(luna.limit.context, 200_000);
    assert_eq!(luna.limit.input, Some(190_000)); // default 95%
    let sol = catalog.model("openai", "gpt-9-sol").unwrap();
    assert_eq!(sol.limit.input, Some(810_000)); // 900000 * 90 / 100
    assert!(sol.cost.is_empty());
    // A visible slug models.dev does not have is added and offered; a hidden one is not.
    assert!(catalog.model("openai", "gpt-9-review").is_none());
    // Bundled-only slugs are gone: the fetched list is the allow-list.
    for id in ["gpt-6.2-sol", "gpt-6.1-sol", "gpt-5.6-sol"] {
        assert!(catalog.model("openai", id).is_none_or(|m| !m.enabled), "{id}");
    }

    unsafe {
        std::env::remove_var(CODEX_MODELS_URL_OVERRIDE);
        std::env::remove_var(CODEX_MODELS_FETCH);
    }
}

#[tokio::test]
async fn a_failed_fetch_falls_back_to_the_bundled_list() {
    let _env = ENV.lock().unwrap();
    let api = Arc::new(Api { status: Mutex::new(500), body: Mutex::new(json!({})), ..Default::default() });
    let base = serve(api.clone()).await;
    // SAFETY: every test of this binary sets the same values, before any client reads them.
    unsafe {
        std::env::set_var(CODEX_MODELS_URL_OVERRIDE, &base);
        std::env::set_var(CODEX_MODELS_FETCH, "1");
    }
    let (models, _plugins) = setup();
    models
        .integrations
        .store()
        .create(CreateCredential {
            id: None,
            integration_id: "openai".into(),
            value: CredentialValue::Oauth {
                method_id: "chatgpt-headless".into(),
                refresh: "fake-refresh".into(),
                access: "fake-access".into(),
                expires: FAR,
                metadata: None,
            },
            label: None,
            activate: Some(true),
        })
        .await
        .unwrap();
    let entries = vec![rally_config::schema::Entry::document(
        None,
        rally_config::schema::Info::from_value(&json!({})).unwrap(),
    )];
    let catalog = models.catalog_at(&entries, Some(KEY)).await.unwrap();
    assert!(catalog.model("openai", "gpt-6.2-sol").unwrap().enabled);
    assert_eq!(catalog.model("openai", "gpt-6.2-sol").unwrap().limit.context, 500_000);
    // A 500 is transient and retried (1 + 3), then the bundled list stands in.
    assert_eq!(api.requests.lock().len(), 4);
    unsafe {
        std::env::remove_var(CODEX_MODELS_URL_OVERRIDE);
        std::env::remove_var(CODEX_MODELS_FETCH);
    }
}
