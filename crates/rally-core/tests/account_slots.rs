//! The per-credential slot pool end to end: a provider that allows five concurrent requests per key
//! answers the sixth with a `429`. With `router.account_scheduler` armed, the sixth request must
//! *wait* for a slot instead of being sent — and every request must still complete.
//!
//! This is the part that cannot be proven by the unit tests: they show the semaphore works, not that
//! the runner takes the permit around the provider call. Seven concurrent turns on one credential are
//! started against a mock that measures its own concurrency.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::{body::Body, http::Response, routing::post, Json, Router};
use serde_json::{json, Value};

use rally_ai::credentials::store::CreateCredential;
use rally_ai::credentials::CredentialValue;
use rally_core::app::App;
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

/// A quota source that always has headroom: this test is about slots, not quota.
struct Plenty;

#[async_trait]
impl CredentialQuotaSource for Plenty {
    async fn probe(&self, _probe: &QuotaProbe) -> Option<CredentialQuota> {
        Some(CredentialQuota { remaining: 480_000_000.0, limit: Some(500_000_000.0), resets_at: None, source: "test".into() })
    }
}

#[derive(Default)]
struct Load {
    in_flight: AtomicUsize,
    peak: AtomicUsize,
    served: AtomicUsize,
}

#[tokio::test(flavor = "multi_thread")]
async fn no_credential_ever_has_more_than_five_requests_in_flight() {
    let root = std::env::temp_dir().join(format!("rally-account-slots-{}", std::process::id()));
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

    let load = Arc::new(Load::default());
    let l = load.clone();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |body: Json<Value>| {
            let l = l.clone();
            async move {
                // The title generator asks a different question; answer it without counting, or it
                // would hold a slot for a request this test is not about.
                if body.0.to_string().contains("You name conversations") {
                    return text("Title");
                }
                let now = l.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                l.peak.fetch_max(now, Ordering::SeqCst);
                // Long enough that all seven turns overlap: without the pool the peak would be seven.
                tokio::time::sleep(Duration::from_millis(2000)).await;
                l.in_flight.fetch_sub(1, Ordering::SeqCst);
                l.served.fetch_add(1, Ordering::SeqCst);
                text("answered")
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    std::fs::write(
        project.join("opencode.json"),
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
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(
        root.join("config/rally/cli.json"),
        json!({"router": {"enabled": false, "account_scheduler": true}}).to_string(),
    )
    .unwrap();

    let global = Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.3.1");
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

    // One credential: the schedule has nothing to choose between, but the slot pool still applies.
    let store = engine.models.integrations_for(None).store().clone();
    let mut input = CreateCredential::new("hms", CredentialValue::key("key-1"));
    input.label = Some("Key 01".into());
    input.activate = Some(true);
    store.create(input).await.unwrap();

    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let mut sessions = Vec::new();
    for i in 0..7 {
        let session = app
            .sessions
            .create(CreateInput { location: Some(location.clone()), title: Some(format!("slot {i}")), ..Default::default() })
            .await
            .unwrap();
        app.sessions.prompt(&session.id, PromptInput { text: "hello".into(), ..Default::default() }).await.unwrap();
        sessions.push(session.id);
    }
    for id in &sessions {
        app.coordinator().wake(id, Scope::Input);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while load.served.load(Ordering::SeqCst) < 7 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for id in &sessions {
        await_settled(&app, id).await;
    }

    assert_eq!(load.served.load(Ordering::SeqCst), 7, "every request was eventually served, none failed");
    let peak = load.peak.load(Ordering::SeqCst);
    assert!(peak <= 5, "the credential never had more than five requests in flight, saw {peak}");
    assert!(peak >= 2, "the seven turns did overlap, so the cap was actually exercised: {peak}");

    std::fs::remove_dir_all(&root).ok();
}

async fn await_settled(app: &App, session_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if app.sessions.get(session_id).map(|s| s.outcome.is_some()).unwrap_or(true) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "session {session_id} never settled");
        tokio::time::sleep(Duration::from_millis(100)).await;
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
