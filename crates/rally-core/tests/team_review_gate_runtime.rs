//! HO-30 end to end: a task cannot complete before an independent review, and a
//! changes-requested verdict reaches the owner's inbox. The model is scripted; the
//! coordinator, tool registry, team generation, board and inbox are the real ones.
use std::{fs, sync::Arc, time::Duration};

use axum::{Json, Router, body::Body, http::HeaderMap, response::Response, routing::post};
use parking_lot::Mutex;
use rally_core::{
    app::App,
    host::CoreHost,
    inbox::Scope,
    runner::Engine,
    services::default_services,
    session::{CreateInput, PromptInput},
};
use rally_schema::{
    Message,
    message::AssistantContent,
    types::LocationRef,
};
use rally_tools::host::ToolHost;
use serde_json::{Value, json};

const START: &str = "Do the task and mark it complete.";
const REVIEW: &str = "Review the task and report what you find.";
const BLOCKED: &str = "Blocked by the review gate.";
const FINDING: &str = "no test output was attached";

fn stream(delta: Value, finish: &str) -> Response {
    let start = json!({"id":"c","choices":[{"index":0,"delta":delta}]});
    let end = json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":finish}],
        "usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}});
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(format!(
            "data: {start}\n\ndata: {end}\n\ndata: [DONE]\n\n"
        )))
        .unwrap()
}

fn say(text: &str) -> Response {
    stream(json!({"role":"assistant","content":text}), "stop")
}

fn call(id: &str, name: &str, args: Value) -> Response {
    stream(
        json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]}),
        "tool_calls",
    )
}

fn result<'a>(messages: &'a [Value], id: &str) -> Option<&'a str> {
    messages
        .iter()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)?
        .get("content")?
        .as_str()
}

fn task_result(messages: &[Value], id: &str) -> Option<Value> {
    let output: Value = serde_json::from_str(result(messages, id)?).ok()?;
    output.get("task").cloned()
}

fn completed_tool_output(app: &App, session: &str, id: &str) -> Option<Value> {
    use rally_schema::{message::ToolState, types::ToolContent};
    app.db.session_messages(session).ok()?.into_iter().find_map(|(_, message)| {
        let Message::Assistant(assistant) = message else { return None };
        assistant.content.into_iter().find_map(|part| match part {
            AssistantContent::Tool { id: actual, state: ToolState::Completed { content, .. }, .. } if actual == id => {
                content.iter().find_map(|content| match content {
                    ToolContent::Text { text } => serde_json::from_str(text).ok(),
                    _ => None,
                })
            }
            _ => None,
        })
    })
}

struct Script {
    worker: String,
    reviewer: String,
    generation: String,
    task: u64,
    board: Mutex<u64>,
}

impl Script {
    fn respond(&self, session: &str, body: Value) -> Response {
        let messages = body["messages"].as_array().expect("chat request messages");
        if messages.iter().any(|m| {
            m["role"] == "system" && m["content"].to_string().contains("You name conversations")
        }) {
            return say("Review gate");
        }
        if session == self.worker {
            if result(messages, "claim").is_none() {
                return call(
                    "claim",
                    "team_task_update",
                    json!({"id": self.task, "expectedRevision": 0, "claim": true}),
                );
            }
            if let Some(claimed) = task_result(messages, "claim") {
                if result(messages, "finish").is_none() {
                    return call(
                        "finish",
                        "team_task_update",
                        json!({"id": self.task, "expectedRevision": claimed["revision"], "status": "complete"}),
                    );
                }
                // The gate refused: hand the finished work to the reviewer instead.
                if result(messages, "finish").is_some_and(|text| text.contains("TEAM_REVIEW_REQUIRED")) {
                    if result(messages, "submit").is_none() {
                        return call(
                            "submit",
                            "team_task_update",
                            json!({"id": self.task, "expectedRevision": claimed["revision"], "status": "submitted"}),
                        );
                    }
                    return say(BLOCKED);
                }
            }
            return say("Standing by.");
        }
        if session == self.reviewer {
            if result(messages, "review").is_none() {
                let board = *self.board.lock();
                return call(
                    "review",
                    "team_review_update",
                    json!({
                        "generationID": self.generation,
                        "taskID": self.task,
                        "expectedBoardRevision": board,
                        "review": {
                            "status": "changes_requested",
                            "summary": "the result is unverified",
                            "findings": [{
                                "severity": "blocking",
                                "title": "missing proof",
                                "details": FINDING,
                                "path": "artifact.txt",
                                "line": 3
                            }]
                        }
                    }),
                );
            }
            return say("Reviewed.");
        }
        say("Standing by.")
    }
}

fn assistant_said(app: &App, session: &str, needle: &str) -> bool {
    app.db
        .session_messages(session)
        .unwrap()
        .iter()
        .any(|(_, message)| matches!(message, Message::Assistant(assistant)
            if assistant.content.iter().any(|part| matches!(part, AssistantContent::Text { text, .. } if text.contains(needle)))))
}

fn synthetic_contains(app: &App, session: &str, needle: &str) -> bool {
    app.db
        .session_messages(session)
        .unwrap()
        .iter()
        .any(|(_, message)| matches!(message, Message::Synthetic { text, .. } if text.contains(needle)))
}

#[tokio::test]
async fn a_task_is_review_gated_and_the_findings_reach_the_owner() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path();
    let project = path.join("project");
    fs::create_dir(&project).unwrap();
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
    fs::write(
        path.join("config/rally/cli.json"),
        r#"{"router":{"enabled":false}}"#,
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    fs::write(project.join("rally.json"), json!({"model":"mock/m1","providers":{"mock":{
        "name":"Mock","package":"@opencode/ai/providers/openai-compatible",
        "settings":{"baseURL":url,"apiKey":"fixture"},"models":{"m1":{"name":"Mock","limit":{"context":100000,"output":4096}}}
    }}}).to_string()).unwrap();

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.data.join("rally.db"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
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
    let child = |title: &str, agent: Option<&str>| CreateInput {
        title: Some(title.into()),
        parent_id: Some(lead.clone()),
        agent: agent.map(str::to_string),
        ..Default::default()
    };
    let worker = app.sessions.create(child("Worker", None)).await.unwrap().id;
    // The independent reviewer is a role the team host reads from the session's agent.
    let reviewer = app.sessions.create(child("Reviewer", Some("reviewer"))).await.unwrap().id;
    let host = CoreHost {
        app: app.clone(),
        skills: Arc::default(),
        mcp: None,
        location: Some(project.display().to_string()),
        engine: None,
    };
    let generation = host.team_open(&lead, &lead, 8, 8).await.unwrap().id;
    for member in [&worker, &reviewer] {
        host.team_admit_member(&lead, &generation, &lead, member).await.unwrap();
    }
    let task = host
        .team_task_create(&lead, &generation, &lead, json!({"title":"Produce a verified artifact","writeScopes":["artifact.txt"]}))
        .await
        .unwrap()
        .task;
    let script = Arc::new(Script {
        worker: worker.clone(),
        reviewer: reviewer.clone(),
        generation: generation.clone(),
        task: task["id"].as_u64().unwrap(),
        board: Mutex::new(0),
    });
    let model = Arc::clone(&script);
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let model = Arc::clone(&model);
            async move {
                model.respond(
                    headers
                        .get("x-opencode-session-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or(""),
                    body,
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let engine = Engine::new(app.clone(), &default_services(&app));
    engine.install();
    let coordinator = app.coordinator();

    app.sessions
        .prompt(&worker, PromptInput { text: START.into(), ..Default::default() })
        .await
        .unwrap();
    coordinator.wake(&worker, Scope::Input);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !assistant_said(&app, &worker, BLOCKED) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the worker never reached the review gate"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The submit's board revision is what the reviewer must present.
    let board = completed_tool_output(&app, &worker, "submit")
        .and_then(|output| output["boardRevision"].as_u64())
        .expect("submit board revision");
    *script.board.lock() = board;

    app.sessions
        .prompt(&reviewer, PromptInput { text: REVIEW.into(), ..Default::default() })
        .await
        .unwrap();
    coordinator.wake(&reviewer, Scope::Input);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !synthetic_contains(&app, &worker, FINDING) {
        if tokio::time::Instant::now() >= deadline {
            let review_output = completed_tool_output(&app, &reviewer, "review");
            let row = host.team_task_get(&lead, script.task).await.unwrap();
            let review_state: Vec<String> = app.db.session_messages(&reviewer).unwrap().iter().filter_map(|(_, message)| {
                let Message::Assistant(assistant) = message else { return None };
                assistant.content.iter().find_map(|part| match part {
                    AssistantContent::Tool { id, state, .. } if id == "review" => Some(format!("{state:?}")),
                    _ => None,
                })
            }).collect();
            panic!("the finding was not delivered to the owner; review={review_output:?} state={review_state:?} task={row:?}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The review is durable: the task went back to the queue with one correction round.
    let row = host.team_task_get(&lead, script.task).await.unwrap().expect("task row");
    assert_eq!(row["review"]["status"], "changes_requested");
    assert_eq!(row["review"]["correctionRounds"], 1);
    assert_eq!(row["status"], "pending");
    assert!(row["ownerSession"].is_null());
    server.abort();
}
