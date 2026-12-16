//! `session.account` at the HTTP boundary: the session reports the account it runs on in `session.get`
//! / `session.list`, and a stale binding is still reported (with its stored label and no id).
//!
//! The move itself — a credential of the session's integration accepted, another integration's
//! rejected — is covered without a runner in `crates/rally-backend/tests/session_account.rs` and with
//! the real runner in `crates/rally-core/tests/account_binding.rs`.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;

/// [`harness`] over a core runner: `account` is projected by the runner, which needs the session's
/// location to map its provider to the credential integration.
fn harness_with_runner() -> Harness {
    unsafe { std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1") };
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

#[tokio::test]
async fn the_session_reports_the_account_its_binding_names() {
    let h = harness_with_runner();
    // A provider is configured at the location, so the session's model maps to its integration.
    std::fs::write(
        h.cwd.join("rally.json"),
        json!({ "providers": { "openai": { "name": "OpenAI", "models": { "gpt-5": { "name": "GPT-5" } } } } }).to_string(),
    )
    .unwrap();
    let session = h.session().await;
    // A fresh session is unbound: no `account` key at all.
    let data = h.get(&format!("/api/session/{session}")).await.json()["data"].clone();
    assert!(data.get("account").is_none(), "unbound sessions carry no account: {data}");

    // Put the session on a provider, as the TUI's model picker does.
    let r = h.post(&format!("/api/session/{session}/model"), json!({ "model": { "providerID": "openai", "id": "gpt-5" } })).await;
    assert_eq!(r.status, 204, "{}", String::from_utf8_lossy(&r.body));
    // A projection reads the binding at request time, so a bound row shows up immediately.
    h.engine.models().bind_account_id(&session, "openai", "cred_kh", "OpenAI KH").unwrap();
    let data = h.get(&format!("/api/session/{session}")).await.json()["data"].clone();
    assert_eq!(data["account"]["integration"], json!("openai"));
    assert_eq!(data["account"]["label"], json!("OpenAI KH"));
    // The credential is not stored here, so the binding is stale: the stored label stays, no id is invented,
    // and the account is reported as missing rather than connected.
    assert_eq!(data["account"]["credentialID"], serde_json::Value::Null);
    assert_eq!(data["account"]["missing"], json!(true));

    // The list carries the same projection.
    let list = h.get("/api/session").await.json()["data"].clone();
    let row = list.as_array().unwrap().iter().find(|s| s["id"] == json!(session)).unwrap().clone();
    assert_eq!(row["account"]["label"], json!("OpenAI KH"));
}
