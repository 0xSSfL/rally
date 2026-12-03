//! The account scheduler end to end: with `router.enabled: false` and `router.account_scheduler: true`,
//! a turn that 429s on one credential of an integration must move to another credential of the *same*
//! model — not to another model, and not fail. The move itself must happen; it is deliberately not
//! narrated in the transcript (see the note at the end of the test).
//!
//! The quota source is injected, so the test never touches the network for a quota reading. The HTTP
//! shape of the real probe (`GET {baseURL}/models`, `User-Agent: curl/8.5.0`) is covered by the unit
//! test in `rally_core::scheduler`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use axum::{body::Body, http::Response, routing::post, Json, Router};
use parking_lot::Mutex;
use serde_json::{json, Value};

use rally_ai::credentials::store::CreateCredential;
use rally_ai::credentials::CredentialValue;
use rally_core::app::App;
use rally_core::health;
use rally_core::inbox::Scope;
use rally_core::scheduler::{CredentialQuota, CredentialQuotaSource, QuotaProbe};
use rally_core::session::{CreateInput, PromptInput};
use rally_schema::types::LocationRef;
use rally_util::Global;

fn text(t: &str) -> Response<Body> {
    let mut body = String::new();
    for chunk in [
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":t}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ] {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

#[derive(Default)]
struct Hits {
    /// The credential key each chat request carried, in order.
    keys: Mutex<Vec<String>>,
    total: AtomicUsize,
}

/// A fixed quota source: every credential has plenty of headroom, so the choice is made on health
/// and slots alone — the sticky-then-failover path this test is about.
struct Plenty;

#[async_trait]
impl CredentialQuotaSource for Plenty {
    async fn probe(&self, _probe: &QuotaProbe) -> Option<CredentialQuota> {
        Some(CredentialQuota { remaining: 480_000_000.0, limit: Some(500_000_000.0), resets_at: None, source: "test".into() })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_429_on_one_key_moves_the_turn_to_another_key_of_the_same_model() {
    let root = std::env::temp_dir().join(format!("rally-account-scheduler-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("OPENCODE_TEST_HOME", root.join("home"));
    }

    let hits = Arc::new(Hits::default());
    let h = hits.clone();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, body: Json<Value>| {
            let h = h.clone();
            async move {
                // The title generator asks a different question; answer it without counting.
                if body.0.to_string().contains("You name conversations") {
                    return text("Title");
                }
                let key = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .trim_start_matches("Bearer ")
                    .to_string();
                h.keys.lock().push(key.clone());
                h.total.fetch_add(1, Ordering::SeqCst);
                if key == "key-1" {
                    // The first credential is out of quota for the day: a non-retryable provider
                    // failure, which is the `StepError::Failed` path the router exists for.
                    Response::builder()
                        .status(429)
                        .header("content-type", "application/json")
                        .header("retry-after", "3600")
                        .body(Body::from(r#"{"error":{"message":"daily quota reached","type":"quota"}}"#))
                        .unwrap()
                } else {
                    text("answered by the second key")
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    std::fs::write(
        project.join("rally.json"),
        json!({
            "model": "hms/m1",
            "providers": {"hms": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1")},
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    // Failover is OFF and only the account scheduler is on: the key move must not depend on it.
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(
        root.join("config/rally/cli.json"),
        json!({"router": {"enabled": false, "account_scheduler": true}}).to_string(),
    )
    .unwrap();

    let global = Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.3.1");
    // No network for the quota probe: the scheduler's source is injected.
    app.scheduler.set_source(Arc::new(Plenty));
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = rally_core::runner::Engine::new(app.clone(), &services);
    engine.install();

    // Two credentials of one integration, the first selected.
    let store = engine.models.integrations_for(None).store().clone();
    for (label, key) in [("Key 01", "key-1"), ("Key 02", "key-2")] {
        let mut input = CreateCredential::new("hms", CredentialValue::key(key));
        input.label = Some(label.into());
        input.activate = Some(label == "Key 01");
        store.create(input).await.unwrap();
    }

    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let session = app
        .sessions
        .create(CreateInput { location: Some(location), title: Some("scheduler".into()), ..Default::default() })
        .await
        .unwrap();
    app.sessions.prompt(&session.id, PromptInput { text: "hello".into(), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&session.id, Scope::Input);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while hits.total.load(Ordering::SeqCst) < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    await_settled(&app, &session.id).await;

    let keys = hits.keys.lock().clone();
    assert_eq!(keys.first().map(String::as_str), Some("key-1"), "the selected key served first: {keys:?}");
    assert!(
        keys.iter().any(|k| k == "key-2"),
        "the turn moved to the integration's other credential instead of failing: {keys:?}"
    );
    let outcome = app.sessions.get(&session.id).map(|s| s.outcome.clone());
    assert!(
        matches!(outcome, Ok(Some(rally_schema::types::Outcome::Succeeded))),
        "the turn completed on the second key: {outcome:?}"
    );

    // The store's selection follows the move, so the next turn starts on the key that worked.
    let rows = store.all().await.unwrap();
    let active = rows.iter().find(|c| c.active == Some(true)).map(|c| c.label.clone());
    assert_eq!(active.as_deref(), Some("Key 02"), "the working key is now selected");

    // The failure is charged to the key that failed, on this model — not to the integration.
    let registry = health::Health::load(&app.global);
    let failed = health::Key::new("hms".to_string(), Some("Key 01".into()), "m1".to_string());
    assert!(registry.get(&failed).is_some(), "Key 01's failure was recorded: {:?}", registry.records().collect::<Vec<_>>());
    let healthy = health::Key::new("hms".to_string(), Some("Key 02".into()), "m1".to_string());
    assert!(
        registry.get(&healthy).is_none_or(|r| r.state == health::State::Ok),
        "the key that answered was not marked broken: {:?}",
        registry.get(&healthy)
    );

    // The switch is deliberately silent in the transcript: with ~35 rotating credentials a move
    // happens on nearly every turn, and one synthetic row per move buried the conversation. The
    // mechanism is still proven by the assertions above — the active key moved and the failure was
    // charged to the key that failed. What must not exist any more is the narration.
    let notices: Vec<(Option<String>, String, Value)> = app
        .db
        .session_messages(&session.id)
        .unwrap()
        .into_iter()
        .filter_map(|(_, m)| match m {
            rally_schema::Message::Synthetic { description, text, metadata, .. } => {
                Some((description, text, json!(metadata)))
            }
            _ => None,
        })
        .collect();
    assert!(
        notices.iter().all(|(description, _, _)| description.as_deref() != Some("account scheduler")),
        "the account move is no longer announced in the transcript: {notices:?}"
    );
    assert!(
        notices.iter().all(|(description, _, _)| description.as_deref() != Some("provider router")),
        "no model failover happened, and a switch is not narrated either: {notices:?}"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// Wait until a session has an outcome, i.e. its drain returned.
async fn await_settled(app: &App, session_id: &str) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        if app.sessions.get(session_id).map(|s| s.outcome.is_some()).unwrap_or(true) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "session {session_id} never settled");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

struct NoStore;

#[async_trait::async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}
