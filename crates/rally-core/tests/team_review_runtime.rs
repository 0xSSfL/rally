//! Drive an admitted reviewer and a tasked owner through the real coordinator and tool registry.
//! Only the model is scripted; every tool decision depends on the requesting session's history.
//! Session creation and generation admission are fixture setup; the review, the directed message,
//! the scoped write, and the re-review all run through real agent tool cycles.
//!
//! The reviewer session runs the builtin `reviewer` agent and inherits no extra permissions: the
//! review tools it calls are the ones its own rules offer.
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
    message::{AssistantContent, ToolState},
    types::{Effect, LocationRef, PermissionRule},
};
use rally_tools::host::ToolHost;
use serde_json::{Value, json};

const ARTIFACT: &str = "release.txt";
const START: &str = "Write the release artifact and hand it to the reviewer.";
const REVIEW: &str = "Independently review task";
const REREVIEW: &str = "Re-review task";
const DEFECT: &str = "placeholder";
const FIXED: &str = "release 2026.12.09";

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

fn send(id: &str, generation: &str, to: &str, text: &str) -> Response {
    call(id, "send_message", json!({"generationID":generation,"target":to,"text":text}))
}

fn user_text(messages: &[Value]) -> impl Iterator<Item = &str> {
    messages.iter().filter(|m| m["role"] == "user").filter_map(|m| m["content"].as_str())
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

/// The latest `prefix<number>` the brief carries, so the scripted reviewer uses the revision the
/// Lead actually saw instead of guessing one.
fn number_after(messages: &[Value], prefix: &str) -> Option<u64> {
    let texts: Vec<&str> = user_text(messages).collect();
    texts.iter().rev().find_map(|text| {
        let rest = text.split(prefix).nth(1)?;
        rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    })
}

struct Script {
    lead: String,
    owner: String,
    reviewer: String,
    generation: String,
    task: u64,
    /// Every request the owner made, so a later assertion can prove what it knew and when.
    owner_requests: Mutex<Vec<Vec<Value>>>,
}

impl Script {
    fn respond(&self, session: &str, body: Value) -> Response {
        let messages = body["messages"].as_array().expect("chat request messages");
        if messages.iter().any(|m| m["role"] == "system" && m["content"].to_string().contains("You name conversations")) {
            return say("Release artifact");
        }
        let received = |needle: &str| user_text(messages).any(|text| text.contains(needle));
        if session == self.owner {
            self.owner_requests.lock().push(messages.clone());
        }

        if session == self.owner && !received("Reviewer blocked") {
            if received(START) && result(messages, "claim").is_none() {
                return call("claim", "team_task_update", json!({"id": self.task, "expectedRevision": 0, "claim": true}));
            }
            if let Some(owned) = task_result(messages, "claim").filter(|t| t["ownerSession"] == self.owner.as_str()) {
                if result(messages, "write").is_none() {
                    return call("write", "write", json!({"path": ARTIFACT, "content": format!("header\n{DEFECT}\n")}));
                }
                if result(messages, "check").is_none() {
                    return call("check", "read", json!({"path": ARTIFACT}));
                }
                if result(messages, "check").is_some_and(|text| text.contains(DEFECT)) && result(messages, "finish").is_none() {
                    return call(
                        "finish",
                        "team_task_update",
                        json!({"id": self.task, "expectedRevision": owned["revision"], "status": "submitted"}),
                    );
                }
            }
            if task_result(messages, "finish").is_some_and(|t| t["status"] == "submitted") && result(messages, "handoff").is_none() {
                return send("handoff", &self.generation, &self.lead, "Artifact ready for review.");
            }
        }

        if session == self.owner && received("Reviewer blocked") {
            if result(messages, "read2").is_none() {
                return call("read2", "team_task_get", json!({"id": self.task}));
            }
            let row = task_result(messages, "read2").expect("task row");
            if result(messages, "claim2").is_none() {
                return call(
                    "claim2",
                    "team_task_update",
                    json!({"id": self.task, "expectedRevision": row["revision"], "claim": true}),
                );
            }
            let owned = task_result(messages, "claim2").expect("re-claimed");
            if result(messages, "fix").is_none() {
                return call("fix", "write", json!({"path": ARTIFACT, "content": format!("header\n{FIXED}\n")}));
            }
            if result(messages, "recheck").is_none() {
                return call("recheck", "read", json!({"path": ARTIFACT}));
            }
            if result(messages, "recheck").is_some_and(|text| text.contains(FIXED)) && result(messages, "refinish").is_none() {
                return call(
                    "refinish",
                    "team_task_update",
                    json!({"id": self.task, "expectedRevision": owned["revision"], "status": "submitted"}),
                );
            }
            if task_result(messages, "refinish").is_some_and(|t| t["status"] == "submitted") && result(messages, "renotify").is_none() {
                return send("renotify", &self.generation, &self.lead, "Artifact corrected and re-submitted.");
            }
        }

        if session == self.owner && received("The review was approved") {
            if result(messages, "finalread").is_none() {
                return call("finalread", "team_task_get", json!({"id": self.task}));
            }
            let row = task_result(messages, "finalread").expect("task row");
            if result(messages, "finalize").is_none() {
                return call(
                    "finalize",
                    "team_task_update",
                    json!({"id": self.task, "expectedRevision": row["revision"], "status": "complete"}),
                );
            }
            return say("Task completed after the approved review.");
        }

        if session == self.reviewer && received(REVIEW) && !received(REREVIEW) {
            if result(messages, "task").is_none() {
                return call("task", "team_task_get", json!({"id": self.task}));
            }
            if result(messages, "block").is_none() {
                let board = number_after(messages, "board-revision=").expect("board revision in the brief");
                return call(
                    "block",
                    "team_review_update",
                    json!({
                        "generationID": self.generation,
                        "taskID": self.task,
                        "expectedBoardRevision": board,
                        "review": {
                            "status": "changes_requested",
                            "summary": "The artifact still holds the placeholder.",
                            "findings": [{
                                "severity": "blocking",
                                "title": "Placeholder left in the artifact",
                                "details": "release.txt line 2 is the placeholder, not the release.",
                                "path": ARTIFACT,
                                "line": 2
                            }]
                        }
                    }),
                );
            }
            return say(r#"{"verdict":"block","blocking":[{"path":"release.txt","line":2,"issue":"the artifact still holds the placeholder"}]}"#);
        }

        if session == self.reviewer && received(REREVIEW) {
            if result(messages, "task2").is_none() {
                return call("task2", "team_task_get", json!({"id": self.task}));
            }
            if result(messages, "approve").is_none() {
                let board = number_after(messages, "board-revision=").expect("board revision in the brief");
                return call(
                    "approve",
                    "team_review_update",
                    json!({
                        "generationID": self.generation,
                        "taskID": self.task,
                        "expectedBoardRevision": board,
                        "review": {"status": "approved", "summary": "The release is recorded and the placeholder is gone.", "findings": []}
                    }),
                );
            }
            return say(r#"{"verdict":"approve"}"#);
        }

        if session == self.lead {
            if received("REVIEWER_BLOCKED") && result(messages, "route").is_none() {
                // Relay the reviewer's own report rather than a board row that may have been
                // read on an earlier turn.
                let report = messages
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .find(|text| text.contains("REVIEWER_BLOCKED"))
                    .unwrap_or_default();
                let detail = report.split("REVIEWER_BLOCKED").nth(1).unwrap_or_default().trim().to_string();
                return send(
                    "route",
                    &self.generation,
                    &self.owner,
                    &format!("Reviewer blocked: {detail} Re-claim task {}, fix it and submit it again.", self.task),
                );
            }
            return say("Standing by.");
        }

        say("Standing by.")
    }
}

fn completed_tool_input(app: &App, session: &str, id: &str, name: &str) -> Value {
    app.db
        .session_messages(session)
        .unwrap()
        .into_iter()
        .find_map(|(_, message)| {
            let Message::Assistant(assistant) = message else { return None };
            assistant.content.into_iter().find_map(|part| match part {
                AssistantContent::Tool { id: actual_id, name: actual_name, state: ToolState::Completed { input, .. }, .. }
                    if actual_id == id && actual_name == name =>
                {
                    Some(Value::Object(input))
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("missing completed {name} tool call {id} in {session}"))
}

fn task_row(app: &App, root: &str, id: u64) -> Value {
    let raw: String = app
        .db
        .with(|c| c.query_row("SELECT value FROM kv WHERE key = ?", [format!("team:{root}:task:{id}")], |row| row.get(0)))
        .expect("task row");
    serde_json::from_str(&raw).expect("task row is JSON")
}

fn board_revision(app: &App, root: &str) -> u64 {
    let raw: String = app
        .db
        .with(|c| c.query_row("SELECT value FROM kv WHERE key = ?", [format!("team-board-revision:{root}")], |row| row.get(0)))
        .expect("board revision");
    raw.parse().expect("board revision is a number")
}

async fn settled(coordinator: &rally_core::coordinator::Coordinator, id: &str) {
    // `wake` registers the execution synchronously, so an idle wait never races the start.
    tokio::time::timeout(Duration::from_secs(60), coordinator.await_idle(id))
        .await
        .unwrap_or_else(|_| panic!("session {id} did not settle"));
}

#[tokio::test]
async fn a_reviewer_blocks_a_defect_routes_it_and_approves_the_corrected_artifact() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path();
    let project = path.join("project");
    fs::create_dir(&project).unwrap();
    // This integration-test executable has one test. Set process-local paths before starting services.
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
    let owner = app
        .sessions
        .create(CreateInput {
            title: Some("Owner".into()),
            parent_id: Some(lead.clone()),
            // Only the owner may write the artifact: the reviewer inherits nothing from the Lead.
            permissions: Some(vec![PermissionRule { action: "edit".into(), resource: ARTIFACT.into(), effect: Effect::Allow }]),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    let reviewer = app
        .sessions
        .create(CreateInput {
            title: Some("Reviewer".into()),
            parent_id: Some(lead.clone()),
            agent: Some("reviewer".into()),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    let host = CoreHost { app: app.clone(), skills: Arc::default(), mcp: None, location: None, engine: None };
    let generation = host.team_open(&lead, &lead, 64, 16).await.unwrap().id;
    for member in [&owner, &reviewer] {
        host.team_admit_member(&lead, &generation, &lead, member).await.unwrap();
    }
    let task = host
        .team_task_create(&lead, &generation, &lead, json!({"title": "Prepare the release artifact", "writeScopes": [ARTIFACT]}))
        .await
        .unwrap()
        .task;
    let task_id = task["id"].as_u64().unwrap();
    let script = Arc::new(Script {
        lead: lead.clone(),
        owner: owner.clone(),
        reviewer: reviewer.clone(),
        generation,
        task: task_id,
        owner_requests: Mutex::default(),
    });
    let model = Arc::clone(&script);
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let model = Arc::clone(&model);
            async move {
                model
                    .respond(headers.get("x-opencode-session-id").and_then(|v| v.to_str().ok()).unwrap_or(""), body)
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let engine = Engine::new(app.clone(), &default_services(&app));
    engine.install();
    let coordinator = app.coordinator();

    // 1. The owner writes the defective artifact, completes its task and hands it over.
    app.sessions.prompt(&owner, PromptInput { text: START.into(), ..Default::default() }).await.unwrap();
    coordinator.wake(&owner, Scope::Input);
    settled(coordinator, &owner).await;
    assert_eq!(fs::read_to_string(project.join(ARTIFACT)).unwrap(), format!("header\n{DEFECT}\n"));
    let row = task_row(&app, &lead, task_id);
    assert_eq!(row["status"].as_str(), Some("submitted"), "the task is ready for review");

    // 2. The reviewer records a blocking finding through the real review tool.
    let board = board_revision(&app, &lead);
    app.sessions
        .prompt(&reviewer, PromptInput { text: format!("{REVIEW} {task_id}. The artifact is {ARTIFACT}. board-revision={board}. Reply with the JSON verdict."), ..Default::default() })
        .await
        .unwrap();
    coordinator.wake(&reviewer, Scope::Input);
    settled(coordinator, &reviewer).await;

    let row = task_row(&app, &lead, task_id);
    assert_eq!(row["status"].as_str(), Some("pending"), "a requested correction returns the task to the queue");
    assert_eq!(row["ownerSession"], Value::Null);
    assert_eq!(row["review"]["status"].as_str(), Some("changes_requested"));
    assert_eq!(row["review"]["correctionRounds"].as_u64(), Some(1));
    let findings = row["review"]["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["severity"].as_str(), Some("blocking"));
    assert_eq!(findings[0]["path"].as_str(), Some(ARTIFACT));
    assert_eq!(findings[0]["line"].as_u64(), Some(2));
    let review = completed_tool_input(&app, &reviewer, "block", "team_review_update");
    assert_eq!(review["review"]["status"].as_str(), Some("changes_requested"));

    // 3. The Lead reads the board and routes the finding to the owner as a directed message.
    coordinator.wake(&lead, Scope::Input);
    settled(coordinator, &lead).await;
    let route = completed_tool_input(&app, &lead, "route", "send_message");
    assert_eq!(route["target"].as_str(), Some(owner.as_str()));
    let delivered = app.db.session_messages(&owner).unwrap().into_iter().find_map(|(_, message)| match message {
        Message::Synthetic { text, metadata: Some(metadata), .. } if text.contains("Reviewer blocked") => Some((text, metadata)),
        _ => None,
    });
    let (text, metadata) = delivered.expect("the owner received the routed finding");
    assert!(text.contains("Placeholder left in the artifact") || text.contains("placeholder"), "{text}");
    assert_eq!(metadata["teamMessage"]["senderSessionID"].as_str(), Some(lead.as_str()));
    assert_eq!(metadata["teamMessage"]["trusted"].as_bool(), Some(true));

    // 4. The owner consumes the finding, re-claims, corrects its scoped file and re-submits.
    coordinator.wake(&owner, Scope::Input);
    settled(coordinator, &owner).await;
    assert_eq!(fs::read_to_string(project.join(ARTIFACT)).unwrap(), format!("header\n{FIXED}\n"));
    let row = task_row(&app, &lead, task_id);
    assert_eq!(row["status"].as_str(), Some("submitted"), "the corrected artifact is back in review");
    assert_eq!(completed_tool_input(&app, &owner, "fix", "write")["path"].as_str(), Some(ARTIFACT));

    // 5. The reviewer re-reviews and approves; the board is terminal.
    let board = board_revision(&app, &lead);
    app.sessions
        .prompt(&reviewer, PromptInput { text: format!("{REREVIEW} {task_id}. board-revision={board}. Reply with the JSON verdict."), ..Default::default() })
        .await
        .unwrap();
    coordinator.wake(&reviewer, Scope::Input);
    settled(coordinator, &reviewer).await;

    let row = task_row(&app, &lead, task_id);
    assert_eq!(row["review"]["status"].as_str(), Some("approved"));
    assert_eq!(row["review"]["round"].as_u64(), Some(2));
    assert_eq!(row["review"]["correctionRounds"].as_u64(), Some(1));

    // 6. With the review approved, the owner completes the task.
    app.sessions
        .prompt(&owner, PromptInput { text: "The review was approved. Complete the task.".into(), ..Default::default() })
        .await
        .unwrap();
    coordinator.wake(&owner, Scope::Input);
    settled(coordinator, &owner).await;
    let row = task_row(&app, &lead, task_id);
    assert_eq!(row["status"].as_str(), Some("complete"));
    let approve = completed_tool_input(&app, &reviewer, "approve", "team_review_update");
    assert_eq!(approve["review"]["status"].as_str(), Some("approved"));

    // The owner never knew the fixed release before it was told the finding.
    let requests = script.owner_requests.lock();
    let first_fix = requests.iter().position(|messages| result(messages, "fix").is_some()).expect("the owner ran the fix");
    assert!(requests.iter().take(first_fix).all(|m| !json!(m).to_string().contains(FIXED)));

    // Let the Lead's notice-driven turn after the approval settle before the mock server goes away.
    settled(coordinator, &lead).await;
    server.abort();
}
