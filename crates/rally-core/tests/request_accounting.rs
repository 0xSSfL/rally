//! HO-37: a scripted step writes one `RequestAccounting` record per request with the estimate,
//! hook counts, measured tokens and cost -- and `telemetry.request_accounting: false` writes none.
//! Against a scripted OpenAI-compatible mock, like `output_limit.rs`.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use axum::{Router, body::Body, response::Response, routing::post};
use parking_lot::Mutex;
use rally_core::{
    app::App,
    inbox::Scope,
    publisher::{Measurement, PricingSource, RequestPurpose, RequestStatus},
    runner::Engine,
    session::{CreateInput, PromptInput},
};
use rally_schema::types::LocationRef;
use serde_json::{Value, json};

fn sse(chunks: &[Value]) -> Response {
    let mut body = String::new();
    for c in chunks {
        body.push_str(&format!("data: {c}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

fn text(t: &str) -> Vec<Value> {
    vec![
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":t}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],
               "usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ]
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

struct Harness {
    app: Arc<App>,
    _engine: Arc<Engine>,
    session: String,
    script: Arc<Mutex<VecDeque<Vec<Value>>>>,
    /// Every HTTP request the mock served, title requests included.
    served: Arc<std::sync::atomic::AtomicUsize>,
}

impl Harness {
    /// `accounting`: the value of `telemetry.request_accounting`; `None` leaves it unset (default on).
    /// `switch`: the mock fails the first request with a 429, so the router has to fail over.
    /// `name` keeps each scenario's XDG root separate (env vars are process-global).
    async fn new(name: &str, accounting: Option<bool>, switch: bool) -> Harness {
        let root = std::env::temp_dir().join(format!("rally-request-accounting-{}-{name}", std::process::id()));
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
        let script: Arc<Mutex<VecDeque<Vec<Value>>>> = Arc::default();
        let s2 = script.clone();
        let served = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let served2 = served.clone();
        let fail_first = Arc::new(std::sync::atomic::AtomicBool::new(switch));
        let f2 = fail_first.clone();
        let mock = Router::new().route(
            "/v1/chat/completions",
            post(move |body: axum::Json<Value>| {
                served2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let response = if body.0.to_string().contains("You name conversations") {
                    sse(&text("Title"))
                } else if f2.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    // A pre-output provider failure the router can switch away from.
                    Response::builder()
                        .status(429)
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"error":{"message":"rate limited"}}"#))
                        .unwrap()
                } else {
                    sse(&s2.lock().pop_front().unwrap_or_else(|| text("unscripted")))
                };
                async move { response }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut config = json!({
            "model": "mock/m1",
            "small_model": "mock/m1",
            "providers": {"mock": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
                "models": {
                    "m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}},
                    "m2": {"name": "Mock Two", "limit": {"context": 100000, "output": 4096}}
                }
            }}
        });
        if let Some(accounting) = accounting {
            config["telemetry"] = json!({ "request_accounting": accounting });
        }
        std::fs::write(project.join("rally.json"), config.to_string()).unwrap();
        let global = rally_util::Global::acquire().unwrap();
        let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
        let app = App::new(global, db, "2.3.0");
        let services = rally_tools::tools::Services {
            formatter: Arc::new(rally_tools::formatter::Formatter::new()),
            ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
            shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
            websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
            http: reqwest::Client::new(),
        };
        let engine = Engine::new(app.clone(), &services);
        engine.install();
        let s = app
            .sessions
            .create(CreateInput {
                location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
                ..Default::default()
            })
            .await
            .unwrap();
        Harness { app, _engine: engine, session: s.id, script, served }
    }

    fn push(&self, responses: Vec<Vec<Value>>) {
        self.script.lock().extend(responses);
    }

    async fn prompt(&self, text: &str) {
        self.app
            .sessions
            .prompt(&self.session, PromptInput { text: text.into(), ..Default::default() })
            .await
            .unwrap();
        self.app.coordinator().wake(&self.session, Scope::Input);
        tokio::time::timeout(Duration::from_secs(30), self.app.coordinator().await_idle(&self.session))
            .await
            .unwrap();
    }

    fn records(&self) -> Vec<rally_core::publisher::RequestAccounting> {
        rally_core::publisher::request_accounting_records(&self.app.db, None, None).unwrap()
    }

    fn served(&self) -> usize {
        self.served.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn records_requests_and_honours_the_flag() {
    // Default (on): the primary request has estimate, hooks, measured tokens and cost.
    let h = Harness::new("on", None, false).await;
    h.push(vec![text("hello")]);
    h.prompt("say hello").await;
    // The title request is spawned after the turn; wait for it within a bound.
    let mut records = h.records();
    for _ in 0..50 {
        if records.iter().any(|r| r.purpose == RequestPurpose::Title) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        records = h.records();
    }
    let primary: Vec<_> = records.iter().filter(|r| r.purpose == RequestPurpose::Primary).collect();
    assert_eq!(primary.len(), 1, "{records:#?}");
    let r = primary[0];
    assert_eq!(r.status, RequestStatus::Completed);
    assert_eq!(r.provider, "mock");
    assert_eq!(r.model, "m1");
    assert!(matches!(r.estimate.prompt, Measurement::Estimated(v) if v > 0));
    assert!(matches!(r.estimate.output_limit, Measurement::Estimated(v) if v > 0));
    assert_eq!(r.estimate.context_limit, Measurement::Reported(100_000));
    assert!(matches!(r.estimate.measured_prompt, Measurement::Reported(v) if v > 0));
    // Hand-computed from the mock's usage (`prompt_tokens: 10`, `completion_tokens: 5`, no cache
    // fields): prompt = input + cache read + write = 10; output 5; reasoning and cache are zero.
    assert_eq!(r.tokens.uncached_input, Measurement::Reported(10));
    assert_eq!(r.tokens.output, Measurement::Reported(5));
    assert_eq!(r.tokens.reasoning, Measurement::Reported(0));
    assert_eq!(r.tokens.cached_input, Measurement::Reported(0));
    assert_eq!(r.tokens.cache_creation, Measurement::Reported(0));
    assert_eq!(r.estimate.measured_prompt, Measurement::Reported(10));
    // One physical send, one record; the title request is a second send.
    assert_eq!(r.coverage.sends, 1);
    assert!(r.coverage.per_send);
    assert!(matches!(r.cost, Measurement::Reported(v) if v == 0.0));
    // The mock model has no catalog price, so the cost's origin cannot be told.
    assert_eq!(r.pricing, PricingSource::Unknown);
    assert!(r.hooks.messages_after > 0 && r.hooks.tools_after > 0);
    assert_eq!(r.hooks.tools_before, r.hooks.tools_after);
    assert_eq!(r.retry.attempt, 1);
    assert!(r.completed.is_some() && r.duration_ms.is_some());
    // Title requests are recorded with their own purpose (HO-38 review item 2).
    assert!(records.iter().any(|r| r.purpose == RequestPurpose::Title), "{records:#?}");
    // Every physical request the mock served has exactly one terminal record (start rows are
    // upserted away by request id).
    assert_eq!(records.len(), h.served(), "{records:#?}");
    drop(h);

    // Off: neither the step nor the title writes a record.
    let h = Harness::new("off", Some(false), false).await;
    h.push(vec![text("hello")]);
    h.prompt("say hello").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(h.records().is_empty(), "{:#?}", h.records());
    drop(h);

    // A router switch that reuses the assistant message: the failed attempt and the fallback are
    // two model requests and must stay two records with distinct ids (regression for HO-37).
    unsafe {
        std::env::set_var(
            "RALLY_CLI_CONFIG_CONTENT",
            json!({"router": {"enabled": true, "chain": ["mock/m2"]}}).to_string(),
        )
    };
    let h = Harness::new("switch", None, true).await;
    h.push(vec![text("recovered")]);
    h.prompt("say hello").await;
    let records = h.records();
    let primary: Vec<_> = records.iter().filter(|r| r.purpose == RequestPurpose::Primary).collect();
    assert_eq!(primary.len(), 2, "{records:#?}");
    let ids: std::collections::HashSet<&str> = primary.iter().map(|r| r.request_id.as_str()).collect();
    assert_eq!(ids.len(), 2, "the fallback overwrote the failed attempt: {records:#?}");
    // The failed attempt is preserved and the fallback says what it fell back from.
    assert!(primary.iter().any(|r| r.status == RequestStatus::Failed));
    assert!(primary.iter().any(|r| r.retry.router_switch && r.retry.fallback_from.is_some()));
    unsafe { std::env::remove_var("RALLY_CLI_CONFIG_CONTENT") };
}
