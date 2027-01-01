//! `session.account` (`POST /api/session/{sessionID}/account`): a session moves to another saved
//! credential of its provider integration, the session reports the account it runs on, and a
//! credential from another integration is a client error that leaves the binding alone.
//!
//! The runner is not installed here, so the route validates through the credential table and the
//! binding is the one the next runner turn reads.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;

/// [`harness`] over the core session runner, so the provider catalog decides the session's
/// integration (`integrationID ?? providerID`) and the projection resolves through it.
fn harness_with_runner() -> Harness {
    unsafe { std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1") };
    unsafe { std::env::set_var("RALLY_WORKSPACE_TRUST", "1") }; // owner-authored fixtures
    unsafe { std::env::set_var("RALLY_TEST_LOCAL_PROVIDER_ORIGIN", "http://127.0.0.1:9") };
    let root = tempfile::tempdir().unwrap();
    let root_path = rally_util::fs::canonicalize(root.path()).unwrap();
    let cwd = root_path.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let db = rally_storage::Database::memory().unwrap();
    let app = rally_core::app::App::new(global(&root_path), db, "1.2.3");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let runner = rally_core::runner::Engine::new(app.clone(), &services);
    runner.install();
    let engine = rally_backend::Engine::with_runner(runner);
    let opts = rally_server::ServerOptions {
        cwd: Some(cwd.display().to_string()),
        version: "1.2.3".into(),
        ready: true,
        ..Default::default()
    };
    let (router, _handle) = rally_server::router(engine.clone() as Arc<dyn rally_server::Backend>, &opts).unwrap();
    Harness { app, engine, router, root, cwd }
}

struct NoStore;

#[async_trait::async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<serde_json::Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: serde_json::Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}

/// One integration with two saved connections, configured at the location like a real `rally.json`.
fn provider(h: &Harness) {
    std::fs::write(
        h.cwd.join("rally.json"),
        json!({ "providers": {
            "hms": { "name": "Mock", "models": { "m1": { "name": "Mock One" } } },
            // A second connected integration, so a credential from it can be attempted here.
            "other": { "name": "Other", "models": { "m2": { "name": "Other One" } } }
        } })
        .to_string(),
    )
    .unwrap();
}

async fn key(h: &Harness, integration: &str, label: &str, key: &str) -> String {
    let r = h.post(&format!("/api/integration/{integration}/connect/key"), json!({ "key": key, "label": label })).await;
    assert_eq!(r.status, 204, "{}", String::from_utf8_lossy(&r.body));
    h.get("/api/credential").await.json()["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["label"] == json!(label))
        .map(|c| c["id"].as_str().unwrap().to_string())
        .expect("the created credential")
}

#[tokio::test]
async fn a_session_moves_between_accounts_of_its_integration_only() {
    let h = harness_with_runner();
    provider(&h);
    let session = h.session().await;
    let so = key(&h, "hms", "OpenAI So", "key-so").await;
    let kh = key(&h, "hms", "OpenAI KH", "key-kh").await;
    let other = key(&h, "other", "Other Key", "key-other").await;

    // The session's provider names its integration; the model is set over the API, as the TUI's
    // model picker does.
    let r = h.post(&format!("/api/session/{session}/model"), json!({ "model": { "providerID": "hms", "id": "m1" } })).await;
    assert_eq!(r.status, 204, "{}", String::from_utf8_lossy(&r.body));

    // A fresh session is unbound: it spends the integration's active (first) connection.
    assert!(h.get(&format!("/api/session/{session}")).await.json()["data"].get("account").is_none());

    let r = h.post(&format!("/api/session/{session}/account"), json!({ "credentialID": kh })).await;
    assert_eq!(r.status, 204, "{}", String::from_utf8_lossy(&r.body));
    let data = h.get(&format!("/api/session/{session}")).await.json()["data"].clone();
    assert_eq!(data["account"]["integration"], json!("hms"));
    assert_eq!(data["account"]["label"], json!("OpenAI KH"));
    assert_eq!(data["account"]["credentialID"], json!(kh));
    // ... and the binding the next turn reads is the same row.
    let binding = h.engine.models().account_binding_entry(&session, "hms").expect("a persisted binding");
    assert_eq!(binding.id.as_deref(), Some(kh.as_str()));
    assert_eq!(binding.label.as_deref(), Some("OpenAI KH"));

    // The session list carries it too.
    let list = h.get("/api/session").await.json()["data"].clone();
    let row = list.as_array().unwrap().iter().find(|s| s["id"] == json!(session)).expect("listed").clone();
    assert_eq!(row["account"]["credentialID"], json!(kh));

    // A credential from another integration is refused and the binding is untouched.
    let r = h.post(&format!("/api/session/{session}/account"), json!({ "credentialID": other })).await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["_tag"], json!("InvalidRequestError"));
    assert_eq!(h.engine.models().account_binding_entry(&session, "hms").unwrap().id.as_deref(), Some(kh.as_str()));

    // An unknown credential is refused as well; switching back to the first one works.
    assert_eq!(h.post(&format!("/api/session/{session}/account"), json!({ "credentialID": "cred_missing" })).await.status, 400);
    assert_eq!(h.post(&format!("/api/session/{session}/account"), json!({ "credentialID": so })).await.status, 204);
    assert_eq!(h.get(&format!("/api/session/{session}")).await.json()["data"]["account"]["label"], json!("OpenAI So"));
}
