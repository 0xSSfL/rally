//! Dependency-aware tool scheduling, wired into `step::attempt`: a batch like
//! `edit(a) + read(a) + read(b) + shell + read(a)` must serialize the
//! conflicting pairs in provider call order while the independent read keeps
//! running in parallel, and cancelling while a call waits for its
//! prerequisite must end the step without starting the dependent call.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::{body::Body, response::Response, routing::post, Router};
use rally_core::step::{self, Progress, StepError, ToolCall, ToolRun, ToolRunner};
use rally_core::{app::App, runner::Engine, session::CreateInput};
use rally_schema::types::LocationRef;
use parking_lot::Mutex;
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn sse(chunks: &[serde_json::Value]) -> Response {
    let mut body = String::new();
    for c in chunks {
        body.push_str(&format!("data: {c}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

fn text(t: &str) -> Response {
    sse(&[
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":t}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ])
}

fn calls(calls: &[(&str, &str, serde_json::Value)]) -> Response {
    let mut chunks: Vec<serde_json::Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, args))| {
            json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":index,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]}}]})
        })
        .collect();
    chunks.push(json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}));
    sse(&chunks)
}

/// Records start/end instants per call id; `edit` and `shell` take 600 ms so
/// ordering (or its absence) is observable, reads are instant.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<(String, &'static str, tokio::time::Instant)>>,
    block_edit: bool,
}

#[async_trait]
impl ToolRunner for Recorder {
    async fn run(&self, call: ToolCall, _progress: Progress, cancel: CancellationToken, _stop: rally_tools::Stop) -> ToolRun {
        self.events.lock().push((call.id.clone(), "start", tokio::time::Instant::now()));
        if self.block_edit && call.name == "edit" {
            cancel.cancelled().await;
            self.events.lock().push((call.id.clone(), "end", tokio::time::Instant::now()));
            return ToolRun::Interrupted;
        }
        if call.name == "edit" || call.name == "shell" {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(600)) => {}
                _ = cancel.cancelled() => {
                    self.events.lock().push((call.id.clone(), "end", tokio::time::Instant::now()));
                    return ToolRun::Interrupted;
                }
            }
        }
        self.events.lock().push((call.id.clone(), "end", tokio::time::Instant::now()));
        ToolRun::Ok { content: vec![], metadata: None }
    }
}

impl Recorder {
    fn at(&self, id: &str, what: &str) -> Option<tokio::time::Instant> {
        self.events.lock().iter().find(|(i, w, _)| i == id && *w == what).map(|(_, _, t)| *t)
    }
}

struct NoStore;
#[async_trait]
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conflicting_calls_serialize_independent_calls_stay_parallel() {
    let root = std::env::temp_dir().join(format!("rally-tool-schedule-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
        std::env::remove_var("RALLY_TOOL_SCHEDULE");
    }

    let batches: Arc<Mutex<HashMap<String, &'static str>>> = Arc::default();
    let b2 = batches.clone();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
            let title = body.0.to_string().contains("You name conversations");
            let session = headers.get("x-opencode-session-id").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let batch = if title { None } else { b2.lock().get(&session).copied() };
            async move {
                match batch {
                    None => text("Title"),
                    Some("mixed") => calls(&[
                        ("c-edit", "edit", json!({"filePath": "a.rs", "oldString": "x", "newString": "y"})),
                        ("c-read-a", "read", json!({"filePath": "a.rs"})),
                        ("c-read-b", "read", json!({"filePath": "b.rs"})),
                        ("c-shell", "shell", json!({"command": "true"})),
                        ("c-read-a2", "read", json!({"filePath": "a.rs"})),
                    ]),
                    Some(_) => calls(&[
                        ("c-edit", "edit", json!({"filePath": "a.rs", "oldString": "x", "newString": "y"})),
                        ("c-read-a", "read", json!({"filePath": "a.rs"})),
                    ]),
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
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = Arc::new(Engine::new(app.clone(), &services));
    engine.install();

    let run_batch = |batch: &'static str, tools: Arc<Recorder>, cancel: CancellationToken, user_stop: bool| {
        let app = app.clone();
        let engine = engine.clone();
        let batches = batches.clone();
        let project = project.clone();
        async move {
            let s = app
                .sessions
                .create(CreateInput {
                    location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
                    title: Some("schedule".into()),
                    ..Default::default()
                })
                .await
                .unwrap();
            batches.lock().insert(s.id.clone(), batch);
            let selected = engine.select(&s.id).await.unwrap();
            rally_core::instruction_state::prepare(&app.bus, &selected.sources, &s.id).unwrap();
            let loaded = engine.load(selected).await.unwrap();
            let (request, _) = engine.request(&loaded, false);
            let mut policy = rally_core::retry::Policy::default();
            step::attempt(step::Input {
                bus: app.bus.clone(),
                client: engine.client.clone(),
                session_id: s.id.clone(),
                assistant_message_id: rally_schema::id::message(),
                agent: loaded.sel.agent.id.clone(),
                model: loaded.resolved.model_ref(),
                provider_metadata_key: "mock".into(),
                account: None,
                slots: None,
                cost: vec![],
                request,
                tool_choice_none: false,
                tools,
                snapshots: None,
                recover_continuation: true,
                retry: &mut policy,
                cancel,
                resume: None,
                location_closed: Arc::new(|| false),
                interruption: user_stop.then(|| Arc::new(|| Some(rally_core::coordinator::Reason::User)) as Arc<dyn Fn() -> Option<rally_core::coordinator::Reason> + Send + Sync>),
                retry_hook: None,
                http_hook: None,
                web_socket: None,
                recover_overflow: Box::new(|| Box::pin(async { false })),
            })
            .await
        }
    };

    // ---- mixed batch: conflicts serialize, independent read stays parallel ----
    let tools = Arc::new(Recorder::default());
    let outcome = run_batch("mixed", tools.clone(), CancellationToken::new(), false).await;
    assert!(matches!(outcome, Ok(step::Outcome::Completed { .. })), "mixed batch completes");
    let edit_end = tools.at("c-edit", "end").expect("edit ran");
    let read_a_start = tools.at("c-read-a", "start").expect("read a ran");
    assert!(read_a_start >= edit_end, "read(a) must wait for edit(a)");
    let read_b_start = tools.at("c-read-b", "start").expect("read b ran");
    assert!(read_b_start < edit_end, "read(b) is independent and must not wait for edit(a)");
    let shell_start = tools.at("c-shell", "start").expect("shell ran");
    let read_a_end = tools.at("c-read-a", "end").unwrap();
    let read_b_end = tools.at("c-read-b", "end").unwrap();
    assert!(shell_start >= edit_end && shell_start >= read_a_end && shell_start >= read_b_end, "shell is a barrier");
    let shell_end = tools.at("c-shell", "end").unwrap();
    let read_a2_start = tools.at("c-read-a2", "start").expect("second read a ran");
    assert!(read_a2_start >= shell_end, "read after shell must wait for the shell");

    // ---- cancel while a dependent call is waiting: it never starts ----
    let tools = Arc::new(Recorder { block_edit: true, ..Default::default() });
    let cancel = CancellationToken::new();
    let attempt = run_batch("blocked", tools.clone(), cancel.clone(), false);
    let interrupt = async {
        // Wait until the edit is running (the read is gated behind it), then cancel.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while tools.at("c-edit", "start").is_none() {
            assert!(tokio::time::Instant::now() < deadline, "edit never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(tools.at("c-read-a", "start").is_none(), "dependent read must still be waiting");
        cancel.cancel();
    };
    let started = tokio::time::Instant::now();
    let (outcome, ()) = tokio::join!(attempt, interrupt);
    assert!(started.elapsed() < Duration::from_secs(5), "cancel ends the wait at once: {:?}", started.elapsed());
    assert!(matches!(outcome, Err(StepError::Interrupted)), "step interrupted");
    assert!(tools.at("c-read-a", "start").is_none(), "dependent read never started after cancel");

    // ---- cooperative user stop while a dependent call is waiting ----
    let tools = Arc::new(Recorder { block_edit: true, ..Default::default() });
    let cancel = CancellationToken::new();
    let attempt = run_batch("blocked", tools.clone(), cancel.clone(), true);
    let interrupt = async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while tools.at("c-edit", "start").is_none() {
            assert!(tokio::time::Instant::now() < deadline, "edit never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(tools.at("c-read-a", "start").is_none(), "dependent read must still be waiting");
        cancel.cancel();
    };
    let started = tokio::time::Instant::now();
    let (outcome, ()) = tokio::join!(attempt, interrupt);
    assert!(started.elapsed() < Duration::from_secs(5), "cooperative stop ends the wait: {:?}", started.elapsed());
    assert!(matches!(outcome, Err(StepError::Interrupted)), "step interrupted by user stop");
    assert!(tools.at("c-read-a", "start").is_none(), "dependent read never started after user stop");

    std::fs::remove_dir_all(&root).ok();
}
