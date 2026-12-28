//! Ordinary connection recovery, end to end against a mock provider:
//! transient failure reconnects and resumes the same turn (exactly one user
//! prompt, a completed tool is not re-run), a 401 is a hard stop with a
//! manual action (never a retry loop, even with `x-should-retry: true`),
//! and a quota 429 with Retry-After queues until reset — or until the
//! owner's manual Retry now resumes the same turn.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::{body::Body, response::Response, routing::post, Router};
use parking_lot::Mutex;
use serde_json::json;

use rally_core::{
    app::App,
    inbox::Scope,
    runner::Engine,
    session::{CreateInput, PromptInput},
};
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

fn failure(status: u16, message: &str, headers: &[(&str, &str)]) -> Response {
    let mut builder = Response::builder().status(status).header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Body::from(json!({"error": {"message": message}}).to_string())).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transient_auth_and_quota_recovery() {
    let root = std::env::temp_dir().join(format!("rally-connection-recovery-{}", std::process::id()));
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
    let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
    let (c2, b2) = (counts.clone(), bodies.clone());
    let file = project.join("hello.txt").display().to_string();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |body: axum::Json<serde_json::Value>| {
            let raw = body.0.to_string();
            let case = ["TOOLPROMPT", "CUTPROMPT", "AUTHPROMPT", "QUOTAPROMPT"]
                .into_iter()
                .find(|marker| raw.contains(marker));
            let n = case.map(|case| {
                b2.lock().push(raw.clone());
                let mut counts = c2.lock();
                let n = counts.entry(case).or_default();
                *n += 1;
                *n
            });
            let file = file.clone();
            async move {
                match (case, n) {
                    (None, _) => text("Title"),
                    // Tool runs, then the next step's provider call fails transiently:
                    // the retry must resume from the tool result, not re-run the tool.
                    (Some("TOOLPROMPT"), Some(1)) => {
                        let args = json!({"path": file}).to_string();
                        sse(&[
                            json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read","arguments":args}}]}}]}),
                            json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
                        ])
                    }
                    (Some("TOOLPROMPT"), Some(2)) => failure(503, "temporarily unavailable", &[]),
                    (Some("TOOLPROMPT"), _) => text("The file says hello."),
                    // Stream cut mid-answer (no finish): reconnect and resume.
                    (Some("CUTPROMPT"), Some(1)) => sse(&[
                        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":"partial ans"}}]}),
                    ]),
                    (Some("CUTPROMPT"), _) => text("Recovered answer."),
                    // Auth hard stop; the gateway even claims it should retry.
                    (Some("AUTHPROMPT"), _) => {
                        failure(401, "Incorrect API key provided", &[("x-should-retry", "true")])
                    }
                    // Quota with a declared reset half a minute out.
                    (Some("QUOTAPROMPT"), Some(1)) => failure(
                        429,
                        "free usage limit reached",
                        &[("retry-after", "30")],
                    ),
                    (Some("QUOTAPROMPT"), _) => text("Continued after retry now."),
                    _ => text("unexpected"),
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
    let cli_json = root.join("config/rally/cli.json");
    std::fs::write(&cli_json, json!({"router": {"enabled": false}}).to_string()).unwrap();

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

    let run = |prompt: &'static str| {
        let app = app.clone();
        let location = location.clone();
        async move {
            let s = app
                .sessions
                .create(CreateInput { location: Some(location), title: Some(prompt.into()), ..Default::default() })
                .await
                .unwrap();
            app.sessions.prompt(&s.id, PromptInput { text: prompt.into(), ..Default::default() }).await.unwrap();
            app.coordinator().wake(&s.id, Scope::Input);
            s.id
        }
    };
    let settled = |app: Arc<App>, session: String| async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while app.sessions.get(&session).map(|s| s.outcome.is_none()).unwrap_or(false) {
            assert!(tokio::time::Instant::now() < deadline, "{session} never settled");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let users = |session: &str| {
        app.db
            .session_messages(session)
            .unwrap()
            .into_iter()
            .filter(|(_, m)| matches!(m, Message::User { .. }))
            .count()
    };

    // Transient 503 after a completed tool: same turn resumes, tool ran once.
    let s = run("TOOLPROMPT read hello.txt").await;
    settled(app.clone(), s.clone()).await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Succeeded));
    assert_eq!(counts.lock().get("TOOLPROMPT"), Some(&3), "tool step, failed step, retry");
    assert_eq!(users(&s), 1, "exactly one user prompt across the retry");
    let tool_runs = app
        .db
        .session_messages(&s)
        .unwrap()
        .into_iter()
        .filter_map(|(_, m)| match m {
            Message::Assistant(a) => Some(
                a.content.iter().filter(|c| matches!(c, AssistantContent::Tool { .. })).count(),
            ),
            _ => None,
        })
        .sum::<usize>();
    assert_eq!(tool_runs, 1, "the completed tool call was not re-run or duplicated");
    let last_body = bodies.lock().last().cloned().unwrap();
    assert_eq!(last_body.matches("TOOLPROMPT").count(), 1, "retry request carries the prompt once");
    assert!(last_body.contains("hello"), "retry request carries the completed tool result");

    // Cut stream: reconnects and finishes the same turn.
    let s = run("CUTPROMPT answer me").await;
    settled(app.clone(), s.clone()).await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Succeeded));
    assert_eq!(counts.lock().get("CUTPROMPT"), Some(&2), "cut attempt plus one reconnect");
    assert_eq!(users(&s), 1);

    // Auth: one attempt, honest failure, manual action in the message.
    let s = run("AUTHPROMPT answer me").await;
    settled(app.clone(), s.clone()).await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Failed));
    assert_eq!(counts.lock().get("AUTHPROMPT"), Some(&1), "401 must not retry-loop");
    assert_eq!(users(&s), 1);
    let errors: Vec<String> = app
        .db
        .session_messages(&s)
        .unwrap()
        .into_iter()
        .filter_map(|(_, m)| match m {
            Message::Assistant(a) => a.error.map(|e| format!("{} {}", e.kind, e.message)),
            _ => None,
        })
        .collect();
    assert!(
        errors.iter().any(|e| e.starts_with("provider.auth") && e.contains("reconnect this provider's credentials")),
        "auth error names the manual action: {errors:?}"
    );

    // Quota 429 + Retry-After: queues, then Retry now resumes the same turn.
    std::fs::write(
        &cli_json,
        json!({"router": {
            "enabled": true, "policy": "free_first", "allowed_providers": ["mock"],
            "free_only": true, "wait_for_reset": true, "max_wait_ms": 60000, "on": ["rate_limit"]
        }})
        .to_string(),
    )
    .unwrap();
    let started = tokio::time::Instant::now();
    let s = run("QUOTAPROMPT answer me").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while counts.lock().get("QUOTAPROMPT").copied().unwrap_or(0) < 1 {
        assert!(tokio::time::Instant::now() < deadline, "quota attempt never reached the mock");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Let the wait park, then resume manually instead of waiting out the reset.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(app.coordinator().retry_now(&s), "a live execution was signalled");
    settled(app.clone(), s.clone()).await;
    assert_eq!(app.sessions.get(&s).unwrap().outcome, Some(Idle::Succeeded));
    assert_eq!(counts.lock().get("QUOTAPROMPT"), Some(&2), "one limited attempt, one resumed attempt");
    assert_eq!(users(&s), 1, "manual resume must not duplicate the user prompt");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "Retry now cut the 30s reset wait short: {:?}",
        started.elapsed()
    );
    // A stray Retry now after settlement signals nothing.
    assert!(!app.coordinator().retry_now(&s));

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
