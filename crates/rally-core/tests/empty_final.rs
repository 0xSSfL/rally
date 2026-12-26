//! A turn must end with a visible final answer or an honest error, never silent idle.
//!
//! Regression: reasoning + a tool call, the tool result fed back, then a reasoning-only
//! `stop` with no text used to settle as a successful turn with no final answer. The runner
//! now asks once more (tools off) for the final answer, and fails honestly if the model
//! still produces nothing visible.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::{body::Body, response::Response, routing::post, Router};
use parking_lot::Mutex;
use serde_json::json;

use rally_core::{app::App, inbox::Scope, runner::Engine, session::{CreateInput, PromptInput}};
use rally_schema::message::AssistantContent;
use rally_schema::types::{LocationRef, Outcome as Idle};
use rally_schema::Message;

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

/// Reasoning only, then `stop`: no visible text at all.
fn reasoning_only() -> Response {
    sse(&[
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"thinking it over"}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ])
}

fn visible_texts(app: &App, session: &str) -> Vec<String> {
    app.db
        .session_messages(session)
        .unwrap()
        .into_iter()
        .filter_map(|(_, m)| match m {
            Message::Assistant(a) => Some(
                a.content
                    .iter()
                    .filter_map(|c| match c {
                        AssistantContent::Text { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reasoning_only_finish_gets_one_final_answer_retry_then_honest_error() {
    let root = std::env::temp_dir().join(format!("rally-empty-final-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("hello.txt"), "hello\n").unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }

    let counts: Arc<Mutex<HashMap<&'static str, usize>>> = Arc::default();
    let cases: Arc<Mutex<HashMap<String, &'static str>>> = Arc::default();
    let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
    let (c2, k2, b2) = (counts.clone(), cases.clone(), bodies.clone());
    let file = project.join("hello.txt").display().to_string();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
            let title = body.0.to_string().contains("You name conversations");
            let session = headers.get("x-opencode-session-id").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let case = if title { None } else { k2.lock().get(&session).copied() };
            let n = case.map(|c| {
                b2.lock().push(body.0.to_string());
                let mut counts = c2.lock();
                let n = counts.entry(c).or_default();
                *n += 1;
                *n
            });
            let file = file.clone();
            async move {
                match (case, n) {
                    (None, _) => text("Title"),
                    // Tool call first, reasoning-only after the tool result, then the
                    // final-answer retry produces the visible answer.
                    (Some("tool"), Some(1)) => {
                        let args = json!({"path": file}).to_string();
                        sse(&[
                            json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"read it first","tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read","arguments":args}}]}}]}),
                            json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
                        ])
                    }
                    (Some("tool"), Some(2)) => reasoning_only(),
                    (Some("tool"), _) => text("The file says hello."),
                    // Never any visible text, even on the retry.
                    (Some(_), _) => reasoning_only(),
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
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(root.join("config/rally/cli.json"), json!({"router": {"enabled": false}}).to_string()).unwrap();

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
    let engine = Engine::new(app.clone(), &services);
    engine.install();
    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };

    let run = |case: &'static str| {
        let app = app.clone();
        let cases = cases.clone();
        let location = location.clone();
        async move {
            let s = app
                .sessions
                .create(CreateInput { location: Some(location), title: Some(case.into()), ..Default::default() })
                .await
                .unwrap();
            cases.lock().insert(s.id.clone(), case);
            app.sessions.prompt(&s.id, PromptInput { text: "read hello.txt and tell me what it says".into(), ..Default::default() }).await.unwrap();
            app.coordinator().wake(&s.id, Scope::Input);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            while app.sessions.get(&s.id).map(|s| s.outcome.is_none()).unwrap_or(false) {
                assert!(tokio::time::Instant::now() < deadline, "{case} never settled");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            s.id
        }
    };

    // Tool -> reasoning-only stop -> one final-answer retry -> visible final.
    let s = run("tool").await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Succeeded));
    assert_eq!(counts.lock().get("tool"), Some(&3), "tool step, empty step, one retry");
    assert!(
        visible_texts(&app, &s).iter().any(|t| t.contains("The file says hello.")),
        "visible final answer present: {:?}",
        visible_texts(&app, &s)
    );
    assert!(
        bodies.lock().iter().any(|b| b.contains("no visible answer")),
        "the retry carried the final-answer instruction"
    );

    // Reasoning-only twice: bounded (exactly one retry) and an honest failure, not idle success.
    let s = run("empty").await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Failed));
    assert_eq!(counts.lock().get("empty"), Some(&2), "one attempt plus one bounded retry");
    assert!(visible_texts(&app, &s).iter().all(|t| t.trim().is_empty()));

    std::fs::remove_dir_all(&root).ok();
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
