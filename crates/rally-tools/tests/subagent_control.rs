//! End-to-end tests for the Phase C control tools, with a purpose-built mock host.
//!
//! These live in their own integration target so `crates/rally-tools/src/tests.rs` (shared with
//! other tools) stays untouched.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex;
use rally_schema::event::Envelope;
use rally_schema::types::ModelRef;
use rally_tools::host::{AgentSummary, PermissionError, PermissionRequest, SessionSummary, ToolHost};
use rally_tools::tool::{DefinitionContext, Tool, ToolConfig, ToolContext, ToolErrorKind, ToolResult};
use rally_tools::tools::subagent_control::{
    InterruptAgentTool, ListAgentsTool, SendMessageTool, WaitAgentTool, is_delivery,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

fn session(id: &str, parent: Option<&str>, name: Option<&str>, directory: &str) -> SessionSummary {
    SessionSummary {
        id: id.into(),
        parent_id: parent.map(String::from),
        agent: Some("general".into()),
        model: Some(ModelRef { provider_id: "test".into(), id: "fast".into(), variant: None }),
        name: name.map(String::from),
        directory: directory.into(),
    }
}

#[derive(Default)]
struct ControlHost {
    /// Session id → summary. `session_get` reads this; `None` means unknown.
    sessions: Mutex<HashMap<String, SessionSummary>>,
    /// Parent id → direct children.
    children: Mutex<HashMap<String, Vec<SessionSummary>>>,
    /// Sessions whose `subagent_running` answers true.
    running: Mutex<Vec<String>>,
    /// `(sessionID, text, resume)` of every `session_prompt`.
    prompts: Mutex<Vec<(String, String, Option<bool>)>>,
    /// Sessions passed to `session_interrupt`.
    interrupted: Mutex<Vec<String>>,
    /// Event bus, so a test can publish a delivery for the caller.
    bus: Mutex<Option<broadcast::Sender<Arc<Envelope>>>>,
}

impl ControlHost {
    fn tree() -> Self {
        let sessions = [
            session("ses_root", None, None, "/root"),
            session("ses_a", Some("ses_root"), Some("alpha"), "/root/a"),
            session("ses_b", Some("ses_root"), Some("bravo"), "/root/b"),
            session("ses_c", Some("ses_root"), Some("charlie"), "/root/c"),
            session("ses_a1", Some("ses_a"), Some("nested"), "/root/a/nested"),
            session("ses_other", None, Some("outsider"), "/other"),
        ];
        let mut by_id = HashMap::new();
        let mut children: HashMap<String, Vec<SessionSummary>> = HashMap::new();
        for s in sessions {
            if let Some(parent) = &s.parent_id {
                children.entry(parent.clone()).or_default().push(s.clone());
            }
            by_id.insert(s.id.clone(), s);
        }
        Self {
            sessions: Mutex::new(by_id),
            children: Mutex::new(children),
            ..Self::default()
        }
    }

    fn with_bus(mut self) -> (Self, broadcast::Sender<Arc<Envelope>>) {
        let (tx, _) = broadcast::channel(16);
        self.bus = Mutex::new(Some(tx.clone()));
        (self, tx)
    }

    fn publish_delivery(tx: &broadcast::Sender<Arc<Envelope>>, session_id: &str, inbox_id: &str) {
        let env = Envelope {
            id: "evt_test".into(),
            created: 0,
            metadata: None,
            kind: "session.inbox.delivered".into(),
            durable: None,
            location: None,
            data: json!({"sessionID": session_id, "inboxID": inbox_id}),
        };
        let _ = tx.send(Arc::new(env));
    }
}

#[async_trait]
impl ToolHost for ControlHost {
    async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    async fn session_get(&self, session_id: &str) -> Result<SessionSummary, String> {
        self.sessions
            .lock()
            .get(session_id)
            .cloned()
            .ok_or_else(|| format!("session not found: {session_id}"))
    }

    async fn session_children(&self, session_id: &str) -> Result<Vec<SessionSummary>, String> {
        Ok(self.children.lock().get(session_id).cloned().unwrap_or_default())
    }

    async fn subagent_running(&self, session_id: &str) -> bool {
        self.running.lock().iter().any(|id| id == session_id)
    }

    async fn session_prompt(&self, session_id: &str, text: &str, resume: Option<bool>) -> Result<(), String> {
        self.prompts.lock().push((session_id.into(), text.into(), resume));
        Ok(())
    }

    async fn session_interrupt(&self, session_id: &str) -> Result<(), String> {
        self.interrupted.lock().push(session_id.into());
        Ok(())
    }

    async fn agent_resolve(&self, name: &str) -> Result<Option<AgentSummary>, String> {
        Ok(Some(AgentSummary {
            id: name.into(),
            name: name.into(),
            mode: "subagent".into(),
            hidden: false,
            description: None,
            model: None,
        }))
    }

    fn session_event_subscribe(&self) -> Option<broadcast::Receiver<Arc<Envelope>>> {
        self.bus.lock().as_ref().map(|tx| tx.subscribe())
    }
}

fn context(host: Arc<ControlHost>, session_id: &str, cancel: CancellationToken) -> ToolContext {
    ToolContext {
        session_id: session_id.into(),
        message_id: "msg_test".into(),
        call_id: "call_test".into(),
        agent: "build".into(),
        directory: Path::new("/root").to_path_buf(),
        worktree: Path::new("/root").to_path_buf(),
        project_id: "prj".into(),
        workspace_id: None,
        global: Arc::new(rally_util::Global::resolve()),
        cancel,
        stop: Default::default(),
        progress: Arc::new(|_| {}),
        config: Arc::new(ToolConfig::default()),
        host,
    }
}

fn output(result: &ToolResult) -> Value {
    result.output.clone().expect("a structured result")
}

#[tokio::test]
async fn list_agents_shows_the_callers_subtree_and_default_limit() {
    let host = Arc::new(ControlHost::tree());
    host.running.lock().push("ses_a".into());
    let ctx = context(host, "ses_root", CancellationToken::new());
    let result = ListAgentsTool.execute(json!({}), ctx).await.unwrap();
    let out = output(&result);
    assert_eq!(out["running"], json!(1));
    assert_eq!(out["limit"], json!(8), "the spawn tool's default ceiling");
    let agents = out["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 4, "three children plus one grandchild, no root, no outsider");
    assert_eq!(agents[0]["name"], json!("alpha"));
    assert_eq!(agents[0]["sessionID"], json!("ses_a"));
    assert_eq!(agents[0]["status"], json!("running"));
    assert_eq!(agents[0]["directory"], json!("/root/a"));
    assert_eq!(agents[1]["status"], json!("idle"));
    assert_eq!(agents[3]["sessionID"], json!("ses_a1"), "the grandchild is included");
    for a in agents {
        assert_ne!(a["sessionID"], json!("ses_root"));
        assert_ne!(a["sessionID"], json!("ses_other"));
    }
}

#[tokio::test]
async fn a_grandchild_never_sees_its_parents_siblings() {
    let host = Arc::new(ControlHost::tree());
    let ctx = context(host, "ses_a1", CancellationToken::new());
    let result = ListAgentsTool.execute(json!({}), ctx).await.unwrap();
    let out = output(&result);
    assert_eq!(out["agents"], json!([]), "a leaf has no descendants");
}

#[tokio::test]
async fn send_message_resolves_a_name_and_refuses_a_non_descendant() {
    let host = Arc::new(ControlHost::tree());
    let ctx = context(host.clone(), "ses_root", CancellationToken::new());
    let ok = SendMessageTool.execute(json!({"target": "bravo", "text": "ship it"}), ctx.clone()).await.unwrap();
    assert_eq!(output(&ok), json!({"status": "sent", "sessionID": "ses_b", "delivery": "resumed"}));
    assert_eq!(host.prompts.lock().as_slice(), &[("ses_b".into(), "ship it".into(), Some(true))]);
    let err = SendMessageTool.execute(json!({"target": "ses_other", "text": "hi"}), ctx.clone()).await.unwrap_err();
    assert!(err.message.contains("ses_other"), "the error names the target: {}", err.message);
    assert_eq!(host.prompts.lock().len(), 1, "a refused target is never prompted");
    // The caller itself is not its own descendant either.
    let err = SendMessageTool.execute(json!({"target": "ses_root", "text": "hi"}), ctx).await.unwrap_err();
    assert!(err.message.contains("ses_root"), "{}", err.message);
}

/// A child that has finished has no run to steer: the message must start one (`resume = true`), and
/// the result says so. A running child is steered: no wake, and the result says `steered`.
#[tokio::test]
async fn send_message_resumes_a_finished_child_and_steers_a_running_one() {
    let host = Arc::new(ControlHost::tree());
    let ctx = context(host.clone(), "ses_root", CancellationToken::new());

    // Finished (idle) descendant: resumed, with the wake that starts its run.
    let resumed = SendMessageTool.execute(json!({"target": "alpha", "text": "reviewer blocked: fix it"}), ctx.clone())
        .await
        .unwrap();
    assert_eq!(output(&resumed), json!({"status": "sent", "sessionID": "ses_a", "delivery": "resumed"}));
    assert_eq!(
        host.prompts.lock().last().cloned(),
        Some(("ses_a".into(), "reviewer blocked: fix it".into(), Some(true))),
        "a finished child is prompted with resume = true"
    );

    // The same descendant while running: steered, without a second wake.
    host.running.lock().push("ses_a".into());
    let steered = SendMessageTool.execute(json!({"target": "alpha", "text": "also cover src/b.rs"}), ctx.clone())
        .await
        .unwrap();
    assert_eq!(output(&steered), json!({"status": "sent", "sessionID": "ses_a", "delivery": "steered"}));
    assert_eq!(
        host.prompts.lock().last().cloned(),
        Some(("ses_a".into(), "also cover src/b.rs".into(), None)),
        "a running child is steered: no resume flag"
    );

    // A grandchild is reached the same way: resumed while idle.
    let nested = SendMessageTool.execute(json!({"target": "nested", "text": "status?"}), ctx).await.unwrap();
    assert_eq!(output(&nested), json!({"status": "sent", "sessionID": "ses_a1", "delivery": "resumed"}));
}

#[tokio::test]
async fn interrupt_agent_resolves_an_id_and_refuses_a_non_descendant() {
    let host = Arc::new(ControlHost::tree());
    let ctx = context(host.clone(), "ses_root", CancellationToken::new());
    let ok = InterruptAgentTool.execute(json!({"target": "ses_c"}), ctx.clone()).await.unwrap();
    assert_eq!(output(&ok), json!({"status": "interrupted", "sessionID": "ses_c"}));
    assert_eq!(host.interrupted.lock().as_slice(), &["ses_c".to_string()]);
    let err = InterruptAgentTool.execute(json!({"target": "outsider"}), ctx.clone()).await.unwrap_err();
    assert!(err.message.contains("outsider"), "{}", err.message);
    assert_eq!(host.interrupted.lock().len(), 1, "a refused target is never interrupted");
    // A leaf cannot reach its own sibling.
    let leaf = context(host.clone(), "ses_a", CancellationToken::new());
    let err = InterruptAgentTool.execute(json!({"target": "bravo"}), leaf).await.unwrap_err();
    assert!(err.message.contains("bravo"), "{}", err.message);
    assert_eq!(host.interrupted.lock().len(), 1);
}

#[tokio::test]
async fn wait_agent_times_out_with_a_success_result() {
    let (host, _tx) = ControlHost::tree().with_bus();
    let ctx = context(Arc::new(host), "ses_root", CancellationToken::new());
    let result = WaitAgentTool.execute(json!({"timeout_ms": 10000}), ctx).await.unwrap();
    assert_eq!(output(&result), json!({"status": "timeout", "sessionID": "ses_root"}));
}

#[tokio::test]
async fn wait_agent_returns_a_delivery_for_the_caller() {
    let (host, tx) = ControlHost::tree().with_bus();
    let ctx = context(Arc::new(host), "ses_root", CancellationToken::new());
    let publisher = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        // A delivery for someone else must be ignored, then one for the caller wins.
        ControlHost::publish_delivery(&tx, "ses_other", "msg_other");
        ControlHost::publish_delivery(&tx, "ses_root", "msg_42");
    });
    let result = WaitAgentTool.execute(json!({"timeout_ms": 10000}), ctx).await.unwrap();
    publisher.await.unwrap();
    assert_eq!(
        output(&result),
        json!({"status": "delivered", "sessionID": "ses_root", "inboxID": "msg_42"})
    );
}

#[tokio::test]
async fn wait_agent_cancels_via_ctx_cancel() {
    let (host, _tx) = ControlHost::tree().with_bus();
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        canceller.cancel();
    });
    let ctx = context(Arc::new(host), "ses_root", cancel);
    let err = WaitAgentTool.execute(json!({"timeout_ms": 60000}), ctx).await.unwrap_err();
    stopper.await.unwrap();
    assert_eq!(err.kind, ToolErrorKind::Interrupted);
}

#[test]
fn delivery_filter_is_scoped_to_the_caller() {
    let env = Envelope {
        id: "evt".into(),
        created: 0,
        metadata: None,
        kind: "session.inbox.delivered".into(),
        durable: None,
        location: None,
        data: json!({"sessionID": "ses_root", "inboxID": "msg_1"}),
    };
    assert_eq!(is_delivery(&env, "ses_root").as_deref(), Some("msg_1"));
    assert_eq!(is_delivery(&env, "ses_other"), None);
    let other = Envelope { kind: "session.inbox.enqueued".into(), ..env.clone() };
    assert_eq!(is_delivery(&other, "ses_root"), None);
}

#[test]
fn only_leads_advertise_the_control_tools() {
    let lead = DefinitionContext { session_is_task_root: true, ..Default::default() };
    let leaf = DefinitionContext::default();
    for tool in [
        &ListAgentsTool as &dyn Tool,
        &SendMessageTool as &dyn Tool,
        &InterruptAgentTool as &dyn Tool,
        &WaitAgentTool as &dyn Tool,
    ] {
        assert!(tool.advertised(&lead), "{} should be advertised to a lead", tool.name());
        assert!(!tool.advertised(&leaf), "{} should be hidden from a leaf", tool.name());
    }
}

#[tokio::test]
async fn a_leaf_is_refused_even_when_it_calls_a_tool_directly() {
    let host = Arc::new(ControlHost::tree());
    // The leaf calls `send_message` anyway, bypassing the advertisement entirely.
    let ctx = context(host.clone(), "ses_a1", CancellationToken::new());
    let err = SendMessageTool.execute(json!({"target": "bravo", "text": "hi"}), ctx).await.unwrap_err();
    assert!(err.message.contains("bravo"), "{}", err.message);
    assert!(host.prompts.lock().is_empty(), "the runtime check is the enforcement");
}

#[test]
fn schemas_declare_the_wait_bounds_and_no_advertised_to_field() {
    let schema: Value = serde_json::from_str(include_str!("../schemas/subagent_control_wait_agent.json")).unwrap();
    let input = &schema["inputSchema"];
    let output = &schema["outputSchema"];
    assert_eq!(input["properties"]["timeout_ms"]["minimum"], json!(10_000));
    assert_eq!(input["properties"]["timeout_ms"]["maximum"], json!(3_600_000));
    assert_eq!(input["properties"]["timeout_ms"]["default"], json!(60_000));
    assert!(input["properties"].get("advertisedTo").is_none());
    assert_eq!(output["properties"]["status"]["enum"], json!(["delivered", "timeout"]));
}
