//! HO-20: the map-driven file request loop, end to end and in process.
//!
//! A project with a repository map enabled asks the scripted provider to act on what the map
//! showed: the first request must carry the map (with the marker symbol), the model then calls
//! `read` on a path from the map, the file arrives read-only, and the answer follows.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::{Router, body::Body, response::Response, routing::post};
use rally_core::{
    app::App,
    inbox::Scope,
    runner::Engine,
    session::{CreateInput, PromptInput},
};
use rally_schema::Message;
use rally_schema::message::{AssistantContent, ToolState};
use rally_schema::types::{FinishReason, LocationRef, Outcome};
use serde_json::Value;

fn sse(chunks: &[Value]) -> Response {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn the_map_leads_to_a_read_of_a_listed_path() {
    let root = std::env::temp_dir().join(format!("rally-repomap-request-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), "pub fn map_marker() -> u32 { 7 }\n").unwrap();
    // A file outside the project must never appear in the map.
    std::fs::write(root.join("outside.rs"), "pub fn outside_symbol() {}\n").unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(parking_lot::Mutex::new(Vec::<Value>::new()));
    let (c2, b2) = (calls.clone(), bodies.clone());
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |body: axum::Json<Value>| {
            let is_title = body.0.to_string().contains("Reply with only the title");
            let n = if is_title { usize::MAX } else { c2.fetch_add(1, Ordering::SeqCst) };
            if !is_title {
                b2.lock().push(body.0.clone());
            }
            async move {
                if is_title {
                    return sse(&[
                        serde_json::json!({"id":"t","choices":[{"index":0,"delta":{"role":"assistant","content":"Map request"}}]}),
                        serde_json::json!({"id":"t","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}),
                    ]);
                }
                if n == 0 {
                    // The path comes from the map the request carried, not from the task text.
                    let args = serde_json::json!({"path": "src/lib.rs"}).to_string();
                    sse(&[
                        serde_json::json!({"id":"c1","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read","arguments":""}}]}}]}),
                        serde_json::json!({"id":"c1","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":args}}]}}]}),
                        serde_json::json!({"id":"c1","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":40,"completion_tokens":5,"total_tokens":45}}),
                    ])
                } else {
                    sse(&[
                        serde_json::json!({"id":"c2","choices":[{"index":0,"delta":{"role":"assistant","content":"The map led me to src/lib.rs."}}]}),
                        serde_json::json!({"id":"c2","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":60,"completion_tokens":4,"total_tokens":64}}),
                    ])
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    std::fs::write(
        project.join("rally.json"),
        serde_json::json!({
            "model": "mock/m1",
            "repo_map": {"enabled": true, "budget": 300},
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
    let engine = Engine::new(app.clone(), &services);
    engine.install();

    let session = app
        .sessions
        .create(CreateInput { location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }), ..Default::default() })
        .await
        .unwrap();
    app.sessions
        .prompt(&session.id, PromptInput { text: "Which file defines the marker?".into(), ..Default::default() })
        .await
        .unwrap();
    app.coordinator().wake(&session.id, Scope::Input);
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::timeout(Duration::from_secs(30), app.coordinator().await_idle(&session.id)).await.unwrap();

    // The map was in the first request, with the marker and without the outside file.
    let first = bodies.lock()[0].to_string();
    assert!(first.contains("Repository map"), "the map is part of the prompt");
    assert!(first.contains("map_marker"), "the marker symbol is mapped");
    assert!(!first.contains("outside_symbol"), "only the session's own directory is walked");
    assert!(first.contains("src/lib.rs"), "the requested path is in the map the model saw");

    // The model read a path from the map and the file arrived read-only.
    let messages: Vec<Message> = app.db.session_messages(&session.id).unwrap().into_iter().map(|(_, m)| m).collect();
    let kinds: Vec<&str> = messages.iter().map(|m| m.kind()).collect();
    assert_eq!(kinds, vec!["user", "assistant", "assistant", "idle"], "{messages:#?}");
    let Message::Assistant(read) = &messages[1] else { panic!() };
    assert_eq!(read.finish, Some(FinishReason::ToolCalls));
    match &read.content[0] {
        AssistantContent::Tool { name, state: ToolState::Completed { content, .. }, .. } => {
            assert_eq!(name, "read");
            let text = serde_json::to_string(content).unwrap();
            assert!(text.contains("map_marker"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    // No edit tool ran: the request loop attaches context read-only.
    let tool_names: Vec<String> = messages
        .iter()
        .filter_map(|m| match m {
            Message::Assistant(a) => Some(
                a.content
                    .iter()
                    .filter_map(|c| match c {
                        AssistantContent::Tool { name, .. } => Some(name.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(tool_names, vec!["read"], "only the read tool runs");

    let info = app.sessions.get(&session.id).unwrap();
    assert_eq!(info.outcome, Some(Outcome::Succeeded));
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
