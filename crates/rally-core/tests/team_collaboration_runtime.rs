//! Drive two admitted workers and their Lead through the real coordinator and tool registry.
//! Only the model is scripted. Each tool decision depends on the requesting session's history.
//! Session creation and generation admission are fixture setup; peer messaging, task claim, file
//! write/read, completion, and Lead observation all run through real agent tool cycles.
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
    types::{Effect, LocationRef, Outcome, PermissionRule, ToolContent},
};
use rally_tools::host::ToolHost;
use serde_json::{Value, json};

const START: &str = "Ask the researcher for the release identifier and record it.";
const QUESTION: &str = "Which release identifier should I record?";
const DONE: &str = "The release identifier has been written and verified.";
const OBSERVED: &str = "I checked the completed task on the board.";
const ARTIFACT: &str = "release.txt";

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
    call(
        id,
        "send_message",
        json!({"generationID":generation,"target":to,"text":text}),
    )
}

fn user_text(messages: &[Value]) -> impl Iterator<Item = &str> {
    messages
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
}

fn field<'a>(messages: &'a [Value], prefix: &str) -> Option<&'a str> {
    user_text(messages).find_map(|text| text.split_once(prefix)?.1.split_once(']').map(|(v, _)| v))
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

fn completed_tool_input(app: &App, session: &str, id: &str, name: &str) -> Value {
    app.db
        .session_messages(session)
        .unwrap()
        .into_iter()
        .find_map(|(_, message)| {
            let Message::Assistant(assistant) = message else {
                return None;
            };
            assistant.content.into_iter().find_map(|part| match part {
                AssistantContent::Tool {
                    id: actual_id,
                    name: actual_name,
                    state: ToolState::Completed { input, .. },
                    ..
                } if actual_id == id && actual_name == name => Some(Value::Object(input)),
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("missing completed {name} tool call {id} in {session}"))
}

struct Script {
    lead: String,
    writer: String,
    researcher: String,
    generation: String,
    task: u64,
    writer_requests: Mutex<Vec<Vec<Value>>>,
}

impl Script {
    fn respond(&self, session: &str, body: Value) -> Response {
        let messages = body["messages"].as_array().expect("chat request messages");
        if messages.iter().any(|m| {
            m["role"] == "system" && m["content"].to_string().contains("You name conversations")
        }) {
            return say("Release identifier");
        }
        let received = |needle: &str| user_text(messages).any(|text| text.contains(needle));
        if session == self.researcher && received(QUESTION) && result(messages, "answer").is_none()
        {
            if let Some(fact) = field(messages, "Research notes [private=") {
                return send(
                    "answer",
                    &self.generation,
                    &self.writer,
                    &format!("Confirmed [release={fact}]"),
                );
            }
        }
        if session == self.writer {
            self.writer_requests.lock().push(messages.clone());
            if received(START) && result(messages, "ask").is_none() {
                return send("ask", &self.generation, &self.researcher, QUESTION);
            }
            if let Some(fact) = field(messages, "Confirmed [release=") {
                if result(messages, "claim").is_none() {
                    return call(
                        "claim",
                        "team_task_update",
                        json!({"id":self.task,"expectedRevision":0,"claim":true}),
                    );
                }
                if let Some(owned) = task_result(messages, "claim")
                    .filter(|t| t["ownerSession"] == self.writer.as_str())
                {
                    if result(messages, "write").is_none() {
                        return call(
                            "write",
                            "write",
                            json!({"path":ARTIFACT,"content":format!("{fact}\n")}),
                        );
                    }
                    if result(messages, "verify").is_none() {
                        return call("verify", "read", json!({"path":ARTIFACT}));
                    }
                    if result(messages, "verify").is_some_and(|s| s.contains(fact))
                        && result(messages, "finish").is_none()
                    {
                        return call(
                            "finish",
                            "team_task_update",
                            json!({"id":self.task,"expectedRevision":owned["revision"],"status":"complete"}),
                        );
                    }
                    if task_result(messages, "finish").is_some_and(|t| t["status"] == "complete")
                        && result(messages, "notify").is_none()
                    {
                        return send("notify", &self.generation, &self.lead, DONE);
                    }
                }
            }
        }
        if session == self.lead && received(DONE) {
            if result(messages, "inspect").is_none() {
                return call("inspect", "team_task_get", json!({"id":self.task}));
            }
            if task_result(messages, "inspect").is_some_and(|t| t["status"] == "complete") {
                return say(OBSERVED);
            }
        }
        say("Standing by.")
    }
}

fn assert_delivery(app: &App, script: &Script, from: &str, to: &str, call_id: &str, text: &str) {
    let sender = app.db.session_messages(from).unwrap();
    let receipt = sender
        .iter()
        .find_map(|(_, m)| {
            let Message::Assistant(a) = m else {
                return None;
            };
            a.content.iter().find_map(|part| match part {
                AssistantContent::Tool {
                    id,
                    name,
                    state: ToolState::Completed { input, content, .. },
                    ..
                } if id == call_id && name == "send_message" => {
                    assert_eq!(input["text"], text);
                    assert_eq!(input["generationID"], script.generation.as_str());
                    assert_eq!(input["target"], to);
                    let [ToolContent::Text { text }] = content.as_slice() else {
                        panic!("expected a receipt")
                    };
                    Some(serde_json::from_str::<Value>(text).expect("message receipt"))
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("missing completed {call_id} call in {sender:#?}"));
    assert_eq!(receipt["status"], "sent");
    assert_eq!(receipt["sessionID"], to);
    assert!(matches!(
        receipt["delivery"].as_str(),
        Some("resumed" | "steered")
    ));
    let id = receipt["messageID"].as_str().expect("durable message id");
    let recipient = app.db.session_messages(to).unwrap();
    let delivered = recipient
        .iter()
        .find(|(_, m)| m.id() == id)
        .expect("receipt id in recipient history");
    let Message::Synthetic {
        metadata: Some(meta),
        text: delivered_text,
        ..
    } = &delivered.1
    else {
        panic!("missing synthetic team message")
    };
    assert_eq!(delivered_text, text);
    assert_eq!(
        meta["teamMessage"],
        json!({
            "rootSessionID":script.lead, "generationID":script.generation, "senderSessionID":from,
            "targetSessionID":to, "trusted":true, "onboarding":false
        })
    );
}

#[tokio::test]
async fn workers_consume_peer_messages_to_finish_a_scoped_task() {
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
    fs::write(
        path.join("config/rally/cli.json"),
        r#"{"router":{"enabled":false}}"#,
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    fs::write(project.join("rally.json"), json!({"model":"mock/m1","team":{"require_review":false},"providers":{"mock":{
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
            location: Some(LocationRef {
                directory: project.display().to_string(),
                workspace_id: None,
            }),
            permissions: Some(vec![PermissionRule {
                action: "edit".into(),
                resource: ARTIFACT.into(),
                effect: Effect::Allow,
            }]),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    let child = |title: &str| CreateInput {
        title: Some(title.into()),
        parent_id: Some(lead.clone()),
        ..Default::default()
    };
    let writer = app.sessions.create(child("Writer")).await.unwrap().id;
    let researcher = app.sessions.create(child("Researcher")).await.unwrap().id;
    let host = CoreHost {
        app: app.clone(),
        skills: Arc::default(),
        mcp: None,
        location: Some(project.display().to_string()),
        engine: None,
    };
    // Create a durable generation and admit two direct children. The first actual coordinator
    // turns consume their queued onboarding alongside each agent's own prompt.
    let generation = host.team_open(&lead, &lead, 8, 8).await.unwrap().id;
    for member in [&writer, &researcher] {
        host.team_admit_member(&lead, &generation, &lead, member)
            .await
            .unwrap();
    }
    let task = host
        .team_task_create(
            &lead,
            &generation,
            &lead,
            json!({"title":"Record the release identifier","writeScopes":[ARTIFACT]}),
        )
        .await
        .unwrap()
        .task;
    let script = Arc::new(Script {
        lead,
        writer,
        researcher,
        generation,
        task: task["id"].as_u64().unwrap(),
        writer_requests: Mutex::default(),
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

    // The script cannot synthesize this value: B must extract it from its own prompt and A from B's reply.
    let fact = uuid::Uuid::new_v4().to_string();
    for (session, text) in [
        (
            &script.researcher,
            format!("Research notes [private={fact}]"),
        ),
        (&script.writer, START.to_owned()),
    ] {
        app.sessions
            .prompt(
                session,
                PromptInput {
                    text,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }
    // Only the writer is explicitly woken. Both peer delivery and the Lead notification must ring their recipients.
    let coordinator = app.coordinator();
    coordinator.wake(&script.writer, Scope::Input);
    // Wait for the observable the assertions below read (the Lead's final observation), not for a
    // sequence of momentary idle states: `await_idle` returns at once for a session that has not
    // been woken yet, so the old four-idle sequence could race ahead of the work. The scenario is
    // ~20 model round trips in a debug build (measured ~11 s on an idle machine); a loaded machine
    // stretches that: with four CPU hogs pinned to the same core the old 30 s deadline timed out,
    // and the observable wait took 106 s under the same contention. 180 s keeps headroom while
    // still failing a real deadlock.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let observed = app.db.session_messages(&script.lead).unwrap().iter().any(|(_, msg)| matches!(msg, Message::Assistant(a)
            if a.content.iter().any(|c| matches!(c, AssistantContent::Text { text, .. } if text == OBSERVED))));
        if observed {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "team did not reach the Lead's final observation in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The observation implies every earlier delivery; let each coordinator finish its turn so the
    // outcome assertions below see settled sessions.
    tokio::time::timeout_at(deadline, async {
        for id in [&script.writer, &script.researcher, &script.lead] {
            coordinator.await_idle(id).await;
        }
    })
    .await
    .expect("team coordinators settled");

    assert_delivery(
        &app,
        &script,
        &script.writer,
        &script.researcher,
        "ask",
        QUESTION,
    );
    let reply = format!("Confirmed [release={fact}]");
    assert_delivery(
        &app,
        &script,
        &script.researcher,
        &script.writer,
        "answer",
        &reply,
    );
    assert_delivery(&app, &script, &script.writer, &script.lead, "notify", DONE);
    assert_eq!(
        completed_tool_input(&app, &script.writer, "claim", "team_task_update")["claim"],
        true
    );
    assert_eq!(
        completed_tool_input(&app, &script.writer, "write", "write")["path"],
        ARTIFACT
    );
    assert_eq!(
        completed_tool_input(&app, &script.writer, "verify", "read")["path"],
        ARTIFACT
    );
    assert_eq!(
        completed_tool_input(&app, &script.writer, "finish", "team_task_update")["status"],
        "complete"
    );
    assert_eq!(
        completed_tool_input(&app, &script.lead, "inspect", "team_task_get")["id"],
        script.task
    );
    let requests = script.writer_requests.lock();
    let first_reply = requests
        .iter()
        .position(|m| user_text(m).any(|s| s.contains(&reply)))
        .expect("writer saw reply");
    assert!(first_reply > 0);
    for messages in &requests[..first_reply] {
        assert!(
            !json!(messages).to_string().contains(&fact),
            "writer knew the fact before receiving the reply"
        );
    }
    assert!(
        requests
            .iter()
            .all(|m| !json!(m).to_string().contains("Research notes [private="))
    );
    assert_eq!(
        fs::read_to_string(project.join(ARTIFACT)).unwrap(),
        format!("{fact}\n")
    );
    for session in [&script.writer, &script.researcher, &script.lead] {
        assert_eq!(
            app.sessions.get(session).unwrap().outcome,
            Some(Outcome::Succeeded),
            "session {session} did not complete successfully"
        );
    }
    let history = app.db.session_messages(&script.lead).unwrap();
    assert!(history.iter().any(|(_, msg)| matches!(msg, Message::Assistant(a)
        if a.content.iter().any(|c| matches!(c, AssistantContent::Text { text, .. } if text == OBSERVED)))),
        "Lead did not observe the board completion: {history:#?}");
    // Subagent requests (writer and researcher are children of the Lead) are accounted like any
    // primary step, in their own session.
    let records = rally_core::publisher::request_accounting_records(&app.db, None, None).unwrap();
    for session in [&script.writer, &script.researcher, &script.lead] {
        assert!(
            records.iter().any(|r| &r.session_id == session && r.purpose == rally_core::publisher::RequestPurpose::Primary),
            "no primary accounting record for {session}: {records:#?}"
        );
    }
    server.abort();
}
