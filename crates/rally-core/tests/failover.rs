//! Provider failover end to end: a 429 on the session's model must (a) be remembered in the health
//! registry, (b) switch the turn to the chain's next model, and (c) be skipped by the *next* turn
//! before it spends a request — the part that only exists because the registry outlives the turn.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;

use axum::{body::Body, http::Response, routing::post, Json, Router};
use serde_json::{json, Value};

use rally_core::app::App;
use rally_core::health;
use rally_core::inbox::Scope;
use rally_core::runner::Engine;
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

/// Every request the mock saw, per model id, plus a counter so a test can wait for progress.
#[derive(Default)]
struct Hits {
    by_model: Mutex<HashMap<String, usize>>,
    total: AtomicUsize,
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limited_model_is_remembered_and_skipped_next_turn() {
    scenario("slow down").await;
    // Quota-worded 429s classify non-retryable (`provider.quota`); they must still record
    // health and switch — regression for the step Defect path that bypassed the router.
    // Sequential: both scenarios set process-global XDG env vars.
    scenario("free usage limit reached").await;
    wait_for_reset_scenario().await;
}

async fn wait_for_reset_scenario() {
    let root = std::env::temp_dir().join(format!("rally-free-limit-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }
    let hits = Arc::new(Hits::default());
    let h = hits.clone();
    let mock = Router::new().route("/v1/chat/completions", post(move |body: Json<Value>| {
        let h = h.clone();
        async move {
            if body.0.to_string().contains("You name conversations") { return text("Title"); }
            let model = body.0.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
            let count = { let mut by = h.by_model.lock(); let entry = by.entry(model.clone()).or_default(); *entry += 1; *entry };
            h.total.fetch_add(1, Ordering::SeqCst);
            if model == "m1" && count == 1 {
                Response::builder().status(429).header("content-type", "application/json").header("retry-after", "1")
                    .body(Body::from(r#"{"error":{"message":"free usage limit reached","type":"rate_limit"}}"#)).unwrap()
            } else { text("continued after reset") }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    std::fs::write(project.join("rally.json"), json!({
        "model": "mock/m1",
        "providers": {"mock": {"name": "Mock", "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
            "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}},
                       "m2": {"name": "Unknown Price", "limit": {"context": 100000, "output": 4096}}}}}
    }).to_string()).unwrap();
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(root.join("config/rally/cli.json"), json!({"router": {
        "enabled": true, "policy": "free_first", "allowed_providers": ["mock"],
        "free_only": true, "wait_for_reset": true, "max_wait_ms": 5000, "on": ["rate_limit"]
    }}).to_string()).unwrap();
    let global = Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = Engine::new(app.clone(), &services);
    engine.install();
    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let session = app.sessions.create(CreateInput { location: Some(location), title: Some("wait".into()), ..Default::default() }).await.unwrap();
    let started = tokio::time::Instant::now();
    app.sessions.prompt(&session.id, PromptInput { text: "hello once".into(), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&session.id, Scope::Input);
    await_settled(&app, &session.id).await;
    assert!(started.elapsed() >= std::time::Duration::from_millis(900), "queued until reset: {:?}", started.elapsed());
    let seen = hits.by_model.lock().clone();
    assert_eq!(seen.get("m1"), Some(&2), "same approved model continued after reset: {seen:?}");
    assert_eq!(seen.get("m2"), None, "unknown-pricing fallback must not be used: {seen:?}");
    let users = app.db.session_messages(&session.id).unwrap().into_iter()
        .filter(|(_, m)| matches!(m, rally_schema::Message::User { .. })).count();
    assert_eq!(users, 1, "auto-continue must not duplicate the user prompt");
    std::fs::remove_dir_all(&root).ok();
}

async fn scenario(failure_message: &str) {
    let slug = failure_message.replace(' ', "-");
    let root = std::env::temp_dir().join(format!("rally-failover-{}-{slug}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }

    let hits = Arc::new(Hits::default());
    let h = hits.clone();
    let failure_message = failure_message.to_string();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, body: Json<Value>| {
            let h = h.clone();
            let failure_message = failure_message.clone();
            async move {
                let model = body.0.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
                // The title generator asks a different question; answer it without counting.
                if body.0.to_string().contains("You name conversations") {
                    return text("Title");
                }
                *h.by_model.lock().entry(model.clone()).or_default() += 1;
                h.total.fetch_add(1, Ordering::SeqCst);
                let _ = headers;
                if model == "m1" {
                    // The primary model's account is out of quota: a non-retryable provider failure,
                    // which is the `StepError::Failed` path the router exists for.
                    Response::builder()
                        .status(429)
                        .header("content-type", "application/json")
                        .header("retry-after", "120")
                        .body(Body::from(format!(r#"{{"error":{{"message":"{failure_message}","type":"rate_limit"}}}}"#)))
                        .unwrap()
                } else {
                    text("fallback answered")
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
            "model": "mock/m1",
            "providers": {"mock": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
                "models": {
                    "m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}},
                    "m2": {"name": "Mock Two", "limit": {"context": 100000, "output": 4096}}
                }
            }}
        })
        .to_string(),
    )
    .unwrap();
    // Arm the router with a chain: m1 is the session's model, m2 the fallback.
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(
        root.join("config/rally/cli.json"),
        json!({"router": {"enabled": true, "chain": ["mock/m2"], "on": ["rate_limit"]}}).to_string(),
    )
    .unwrap();

    let global = Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = rally_core::runner::Engine::new(app.clone(), &services);
    engine.install();
    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let session = app
        .sessions
        .create(CreateInput { location: Some(location.clone()), title: Some("failover".into()), ..Default::default() })
        .await
        .unwrap();

    // Turn 1: m1 is rate limited, so the turn must end on m2.
    app.sessions.prompt(&session.id, PromptInput { text: "hello".into(), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&session.id, Scope::Input);
    // Wait for the mock to have been asked twice (m1 then m2), with diagnostics instead of a bare hang.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while hits.total.load(Ordering::SeqCst) < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let seen = hits.by_model.lock().clone();
    assert_eq!(seen.get("m1"), Some(&1), "the primary model was tried once: {seen:?}");
    assert_eq!(seen.get("m2"), Some(&1), "the turn switched to the fallback: {seen:?}");
    await_settled(&app, &session.id).await;

    // The failure is in the global registry, so any session — not just this one — will skip m1.
    let registry = health::Health::load(&app.global);
    let key = health::Key::new("mock".to_string(), None, "m1".to_string());
    let record = registry.get(&key).expect("the failure was recorded");
    assert!(record.retry_at > health::now_ms(), "m1 is cooling down: {record:?}");
    assert!(!registry.available(&key, health::now_ms()));
    // Nothing may have marked the fallback unhealthy while serving turn 1.
    for r in registry.records() {
        assert!(r.state == health::State::Ok || r.model == "m1", "unexpected health after turn 1: {r:?}");
    }
    // Phase 1a visibility: the switch is a structured registry event plus exactly one collapsed
    // transcript notice (excluded from model context by `lower`).
    let event = registry.last_failover().expect("last failover recorded");
    assert_eq!(event.from_model, "m1");
    assert_eq!(event.to_model, "m2");
    assert_eq!(event.reason, "rate_limit");
    assert!(event.retry_at > health::now_ms());
    let notices: Vec<_> = app
        .db
        .session_messages(&session.id)
        .unwrap()
        .into_iter()
        .filter(|(_, m)| {
            matches!(
                m,
                rally_schema::Message::Synthetic { metadata, .. }
                    if metadata.as_ref().and_then(|meta| meta.get("notice")).is_some_and(|n| n == "provider-failover")
            )
        })
        .collect();
    assert_eq!(notices.len(), 1, "exactly one failover notice in the transcript");

    // Turn 2 in a *new* session: preflight must skip m1 without spending a request on it.
    let second = app
        .sessions
        .create(CreateInput { location: Some(location), title: Some("second".into()), ..Default::default() })
        .await
        .unwrap();
    app.sessions.prompt(&second.id, PromptInput { text: "again".into(), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&second.id, Scope::Input);
    await_settled(&app, &second.id).await;

    let seen = hits.by_model.lock().clone();
    let outcome = format!("{:?}", app.sessions.get(&second.id).map(|s| s.outcome));
    assert_eq!(seen.get("m1"), Some(&1), "the cooling-down model was not called again: {seen:?} {outcome}");
    assert_eq!(seen.get("m2"), Some(&2), "the second turn ran on the fallback: {seen:?} {outcome}");

    // The fallback answered both turns, so it must not be left looking broken — and m1's failure
    // count must still be 1, not reset by the switch that followed it.
    let registry = health::Health::load(&app.global);
    let fallback = health::Key::new("mock".to_string(), None, "m2".to_string());
    assert!(
        registry.get(&fallback).is_none_or(|r| r.state == health::State::Ok),
        "a model that answered must not stay unhealthy: {:?}",
        registry.get(&fallback)
    );
    assert_eq!(registry.get(&key).map(|r| r.failures), Some(1), "the original failure was not cleared by the switch");

    std::fs::remove_dir_all(&root).ok();
}

/// Wait until a session has an outcome, i.e. its drain returned. Polls instead of `await_idle`,
/// which races when the turn has already settled before the wait starts.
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
