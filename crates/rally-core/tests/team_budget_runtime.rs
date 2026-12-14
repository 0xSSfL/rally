//! HO-29: a real team turn against a scripted provider, with a small generation budget.
//!
//! Only the model is scripted: the team is opened and admitted through the real host, the
//! worker's step goes through the real runner and tool registry, and the budget check that
//! stops it is the one every tool call passes. The generation's budget is configured in the
//! project's `rally.json`, like a user's would be.
use std::{fs, sync::Arc, time::Duration};

use axum::{Json, Router, body::Body, response::Response, routing::post};
use rally_core::{app::App, host::CoreHost, inbox::Scope, runner::Engine, services::default_services, session::{CreateInput, PromptInput}};
use rally_schema::types::LocationRef;
use rally_tools::host::ToolHost;
use serde_json::{Value, json};

fn stream(delta: Value, finish: &str) -> Response {
    let start = json!({"id":"c","choices":[{"index":0,"delta":delta}]});
    let end = json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":finish}],
        "usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}});
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(format!("data: {start}\n\ndata: {end}\n\ndata: [DONE]\n\n")))
        .unwrap()
}

fn say(text: &str) -> Response {
    stream(json!({"role":"assistant","content":text}), "stop")
}

/// A `read` call. The second one is authorized after the first step's usage has landed, which is
/// when the small budget must stop the team.
fn read_call(id: &str) -> Response {
    stream(
        json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function",
            "function":{"name":"read","arguments":"{\"path\":\"app.sh\"}"}}]}),
        "tool_calls",
    )
}

#[tokio::test]
async fn a_scripted_team_step_that_exceeds_its_budget_stops_with_one_terminal_event() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path();
    let project = path.join("project");
    fs::create_dir(&project).unwrap();
    // This integration-test executable has one test: set process-local paths before services start.
    for (key, dir) in [
        ("HOME", "home"),
        ("RALLY_TEST_HOME", "home"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("RALLY_CONFIG_DIR", "config/rally"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
        ("TMPDIR", "tmp"),
    ] {
        fs::create_dir_all(path.join(dir)).unwrap();
        unsafe { std::env::set_var(key, path.join(dir)) };
    }
    unsafe { std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1") };
    fs::write(path.join("config/rally/cli.json"), r#"{"router":{"enabled":false}}"#).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    fs::write(
        project.join("rally.json"),
        json!({
            "model":"mock/m1",
            // Five processed tokens: the first step's 10+5 usage already reaches it.
            "team": {"budget": {"max_tokens": 5}},
            "providers":{"mock":{
                "name":"Mock","package":"@opencode/ai/providers/openai-compatible",
                "settings":{"baseURL":url,"apiKey":"fixture"},
                "models":{"m1":{"name":"Mock","limit":{"context":100000,"output":4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(project.join("app.sh"), "echo hi\n").unwrap();

    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| async move {
            if body["messages"].to_string().contains("You name conversations") {
                return say("Budget");
            }
            let tool_results = body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["role"] == "tool")
                .count();
            // First step: one read. Second step: a second read, authorized after the first
            // step's usage is in the session totals. Then text, if it ever gets there.
            match tool_results {
                0 => read_call("r1"),
                1 => read_call("r2"),
                _ => say("done"),
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.data.join("rally.db"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let engine = Engine::new(app.clone(), &default_services(&app));
    engine.install();
    let location = engine.location(&project.display().to_string()).await.unwrap();
    let host = CoreHost {
        app: app.clone(),
        skills: Arc::default(),
        mcp: None,
        location: Some(location.key.clone()),
        engine: Some(Arc::downgrade(&engine)),
    };
    let lead = app
        .sessions
        .create(CreateInput {
            title: Some("Lead".into()),
            location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    let worker = app
        .sessions
        .create(CreateInput { title: Some("Worker".into()), parent_id: Some(lead.clone()), ..Default::default() })
        .await
        .unwrap()
        .id;
    let generation = host.team_open(&lead, &lead, 8, 8).await.unwrap().id;
    host.team_admit_member(&lead, &generation, &lead, &worker).await.unwrap();

    let mut events = app.bus.subscribe();
    app.sessions
        .prompt(&worker, PromptInput { text: "Read app.sh, then read it again.".into(), ..Default::default() })
        .await
        .unwrap();
    app.coordinator().wake(&worker, Scope::Input);

    let mut terminal = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Ok(event)) if event.kind == "team.budget.exceeded" => {
                terminal += 1;
                assert_eq!(event.data["generationID"], generation.as_str());
                assert_eq!(event.data["reason"], "tokens");
                break;
            }
            Ok(Ok(_)) => continue,
            Ok(Err(error)) => panic!("bus closed: {error}"),
            Err(_) => panic!("the budget never stopped the team"),
        }
    }
    // A retry or a concurrent check must not publish a second terminal event.
    tokio::time::sleep(Duration::from_millis(500)).await;
    while let Ok(event) = events.try_recv() {
        if event.kind == "team.budget.exceeded" {
            terminal += 1;
        }
    }
    assert_eq!(terminal, 1, "exactly one terminal event");
    // The generation's members are interrupted, not left running: the worker's execution settles.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while app.coordinator().is_active(&worker) {
        assert!(tokio::time::Instant::now() < deadline, "the worker was not interrupted");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stored = app
        .db
        .kv_get(&format!("team-generation:{lead}:{generation}"))
        .unwrap()
        .expect("generation row");
    assert_eq!(stored["status"], "closed");
    assert_eq!(stored["budget"]["exceeded"]["reason"], "tokens");
    server.abort();
}
