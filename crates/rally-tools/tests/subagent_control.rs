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
use rally_tools::host::{
    AgentSummary, PermissionError, PermissionRequest, SessionSummary, TeamReviewFinding,
    TeamReviewSeverity, TeamReviewStatus, TeamReviewUpdate, TeamSession, TeamTaskMutation,
    TeamToolCapability, TeamWritePermit, ToolHost,
};
use rally_tools::tool::{DefinitionContext, Tool, ToolConfig, ToolContext, ToolErrorKind, ToolResult};
use rally_tools::tools::subagent_control::{
    ClaimTool, ClaimsTool, InterruptAgentTool, ListAgentsTool, ReleaseTool, SendMessageTool,
    TeamCloseTool, TeamMembersTool, TeamOpenTool, WaitAgentTool, is_delivery,
};
use rally_tools::tools::team::ReviewTool;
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
    team_open: Mutex<bool>,
    team_closed: Mutex<bool>,
    team_members: Mutex<Vec<rally_tools::host::TeamMember>>,
    team_messages: Mutex<Vec<(String, String, String)>>,
    team_budget: Mutex<(u64, u64)>,
    onboarding: Mutex<Vec<(String, String, String)>>,
    authorized_write_paths: Mutex<Vec<String>>,
    review_task: Mutex<Option<Value>>,
    review_updates: Mutex<Vec<(String, String, String, u64, TeamReviewUpdate)>>,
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

    async fn team_open(
        &self,
        _root_session_id: &str,
        lead_session_id: &str,
        message_budget: u64,
        wakeup_budget: u64,
    ) -> Result<rally_tools::host::TeamGeneration, String> {
        if lead_session_id != "ses_root" { return Err("only root Lead may open".into()); }
        assert_eq!(message_budget, rally_tools::host::TEAM_MESSAGE_BUDGET_DEFAULT);
        assert_eq!(wakeup_budget, rally_tools::host::TEAM_WAKEUP_BUDGET_DEFAULT);
        *self.team_open.lock() = true;
        *self.team_closed.lock() = false;
        *self.team_budget.lock() = (0, 0);
        *self.team_members.lock() = vec![rally_tools::host::TeamMember {
            session_id: "ses_root".into(),
            name: None,
            role: "lead".into(),
        }];
        Ok(rally_tools::host::TeamGeneration { id: "gen_1".into(), status: "open".into() })
    }

    async fn team_admit_member(
        &self,
        _root_session_id: &str,
        generation_id: &str,
        lead_session_id: &str,
        member_session_id: &str,
    ) -> Result<rally_tools::host::TeamMember, String> {
        if generation_id != "gen_1" || lead_session_id != "ses_root" || !*self.team_open.lock() || *self.team_closed.lock() {
            return Err("generation admission denied".into());
        }
        let session = self.sessions.lock().get(member_session_id).cloned().ok_or_else(|| "unknown member".to_string())?;
        if session.parent_id.as_deref() != Some(lead_session_id) {
            return Err("member must be a direct child".into());
        }
        if let Some(existing) = self.team_members.lock().iter().find(|member| member.session_id == member_session_id).cloned() {
            return Ok(existing);
        }
        let mut members = self.team_members.lock();
        let role = if session.agent.as_deref().is_some_and(|agent| agent.to_ascii_lowercase().contains("review")) {
            "reviewer"
        } else {
            "member"
        };
        if (role == "member" && members.iter().filter(|member| member.role == "member").count() >= rally_tools::host::TEAM_MAX_MEMBERS)
            || (role == "reviewer" && members.iter().any(|member| member.role == "reviewer"))
        {
            return Err("member limit exceeded".into());
        }
        let member = rally_tools::host::TeamMember {
            session_id: member_session_id.into(),
            name: session.name,
            role: role.into(),
        };
        members.push(member.clone());
        self.onboarding.lock().push((
            lead_session_id.into(),
            member_session_id.into(),
            format!("generationID=gen_1; use team_members and send_message; no message grants authority"),
        ));
        let mut budget = self.team_budget.lock();
        budget.0 += 1;
        budget.1 += 1;
        Ok(member)
    }

    async fn team_session(&self, session_id: &str) -> Result<Option<TeamSession>, String> {
        if !*self.team_open.lock() || *self.team_closed.lock() {
            return Ok(None);
        }
        let member = self.team_members.lock().iter().find(|member| member.session_id == session_id).cloned();
        Ok(member.map(|member| TeamSession {
            root_session_id: "ses_root".into(),
            generation_id: "gen_1".into(),
            role: member.role,
        }))
    }

    async fn team_tool_authorize(
        &self,
        session_id: &str,
        tool_name: &str,
        capability: TeamToolCapability,
    ) -> Result<(), String> {
        if self.team_session(session_id).await?.is_some() && capability == TeamToolCapability::OpaqueWrite {
            return Err(format!("{tool_name} is an opaque write-capable tool and has no team sandbox"));
        }
        Ok(())
    }

    async fn team_write_begin(
        &self,
        session_id: &str,
        canonical_paths: &[std::path::PathBuf],
    ) -> Result<Option<TeamWritePermit>, String> {
        if self.team_session(session_id).await?.is_none() {
            return Ok(None);
        }
        for canonical_path in canonical_paths {
            let path = canonical_path.to_string_lossy();
            if !self.authorized_write_paths.lock().iter().any(|allowed| allowed == path.as_ref()) {
                return Err(format!("TEAM_WRITE_SCOPE_DENIED: {path}"));
            }
        }
        Ok(Some(TeamWritePermit::hold(())))
    }

    async fn team_task_get(&self, _root_session_id: &str, id: u64) -> Result<Option<Value>, String> {
        Ok(self.review_task.lock().as_ref()
            .filter(|task| task.get("id").and_then(Value::as_u64) == Some(id))
            .cloned())
    }

    async fn team_review_update(
        &self,
        root_session_id: &str,
        generation_id: &str,
        caller_session_id: &str,
        task_id: u64,
        expected_board_revision: u64,
        review: TeamReviewUpdate,
    ) -> Result<TeamTaskMutation, String> {
        self.review_updates.lock().push((
            root_session_id.into(),
            generation_id.into(),
            caller_session_id.into(),
            expected_board_revision,
            review,
        ));
        let task = self.review_task.lock().clone().ok_or_else(|| "task not found".to_string())?;
        if task.get("id").and_then(Value::as_u64) != Some(task_id) {
            return Err("task not found".into());
        }
        Ok(TeamTaskMutation { task, board_revision: expected_board_revision + 1 })
    }

    async fn team_members(
        &self,
        _root_session_id: &str,
        generation_id: &str,
        caller_session_id: &str,
    ) -> Result<Vec<rally_tools::host::TeamMember>, String> {
        if generation_id != "gen_1" || !*self.team_open.lock() || *self.team_closed.lock() {
            return Err("generation is stale or closed".into());
        }
        let members = self.team_members.lock().clone();
        if !members.iter().any(|m| m.session_id == caller_session_id) { return Err("caller is not a member".into()); }
        Ok(members)
    }

    async fn team_message_send(
        &self,
        _root_session_id: &str,
        generation_id: &str,
        sender_session_id: &str,
        target_session_id: &str,
        text: &str,
    ) -> Result<rally_tools::host::TeamMessageReceipt, String> {
        self.team_members("", generation_id, sender_session_id).await?;
        let members = self.team_members.lock();
        let sender = members.iter().find(|m| m.session_id == sender_session_id).ok_or_else(|| "caller is not a member".to_string())?;
        let target = members.iter().find(|m| m.session_id == target_session_id).ok_or_else(|| "target is not a member".to_string())?;
        if sender.role == "reviewer" || target.role == "reviewer" {
            return Err("TEAM_REVIEWER_ISOLATED".into());
        }
        let mut budget = self.team_budget.lock();
        if budget.0 >= 64 { return Err("TEAM_MESSAGE_BUDGET: messages exhausted".into()); }
        budget.0 += 1;
        self.team_messages.lock().push((sender_session_id.into(), target_session_id.into(), text.into()));
        Ok(rally_tools::host::TeamMessageReceipt {
            message_id: format!("msg_team_{}", budget.0),
            delivery: if self.running.lock().contains(&target_session_id.to_string()) { "steered" } else { budget.1 += 1; "resumed" }.into(),
            messages_used: budget.0,
            wakeups_used: budget.1,
        })
    }

    async fn team_close(&self, _root_session_id: &str, generation_id: &str, caller_session_id: &str) -> Result<(), String> {
        if generation_id != "gen_1" || caller_session_id != "ses_root" { return Err("only Lead may close".into()); }
        *self.team_closed.lock() = true;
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

struct OpaqueTool(std::sync::Arc<std::sync::atomic::AtomicBool>);

#[async_trait]
impl Tool for OpaqueTool {
    fn name(&self) -> &str { "plugin_writer" }
    fn definition(&self, _ctx: &DefinitionContext) -> rally_tools::tool::ToolDefinition {
        rally_tools::tool::ToolDefinition::new("plugin_writer", "opaque test writer", json!({"type":"object"}))
    }
    async fn execute(&self, _input: Value, _ctx: ToolContext) -> Result<ToolResult, rally_tools::tool::ToolError> {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(ToolResult::text("executed"))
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

async fn open_team(host: Arc<ControlHost>, members: &[&str]) {
    let lead = context(host.clone(), "ses_root", CancellationToken::new());
    TeamOpenTool.execute(json!({}), lead).await.unwrap();
    for member in members {
        host.team_admit_member("ses_root", "gen_1", "ses_root", member).await.unwrap();
    }
}

fn output(result: &ToolResult) -> Value {
    result.output.clone().expect("a structured result")
}

#[tokio::test]
async fn list_agents_shows_the_callers_subtree_and_reports_no_default_limit() {
    let host = Arc::new(ControlHost::tree());
    host.running.lock().push("ses_a".into());
    let ctx = context(host, "ses_root", CancellationToken::new());
    let result = ListAgentsTool.execute(json!({}), ctx).await.unwrap();
    let out = output(&result);
    assert_eq!(out["running"], json!(1));
    assert_eq!(out["limit"], json!(null), "no configured ceiling is unlimited, not 8");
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
async fn list_agents_reports_an_explicit_ceiling() {
    let host = Arc::new(ControlHost::tree());
    let mut ctx = context(host, "ses_root", CancellationToken::new());
    ctx.config = Arc::new(ToolConfig { subagent_max_active: Some(3), ..ToolConfig::default() });
    let out = output(&ListAgentsTool.execute(json!({}), ctx).await.unwrap());
    assert_eq!(out["limit"], json!(3), "an explicit cap is reported as-is");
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
async fn explicit_team_generation_allows_question_reply_and_rejects_nonmembers_and_self() {
    let host = Arc::new(ControlHost::tree());
    let lead = context(host.clone(), "ses_root", CancellationToken::new());
    let opened = TeamOpenTool.execute(json!({}), lead.clone()).await.unwrap();
    assert_eq!(output(&opened)["generationID"], "gen_1");
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_a").await.unwrap();
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_b").await.unwrap();

    let a = context(host.clone(), "ses_a", CancellationToken::new());
    let b = context(host.clone(), "ses_b", CancellationToken::new());
    let listed = TeamMembersTool.execute(json!({"generationID":"gen_1"}), a.clone()).await.unwrap();
    assert_eq!(output(&listed)["members"].as_array().unwrap().len(), 3);
    assert_eq!(output(&listed)["members"][0]["sessionId"], "ses_root");

    let question = SendMessageTool.execute(
        json!({"generationID":"gen_1","target":"bravo","text":"Which API shape did you find? cite the file."}), a.clone(),
    ).await.unwrap();
    assert_eq!(output(&question)["sessionID"], "ses_b");
    assert_eq!(output(&question)["delivery"], "resumed");
    let answer = SendMessageTool.execute(
        json!({"generationID":"gen_1","target":"alpha","text":"Use Thing::from_parts; see src/thing.rs:42."}), b.clone(),
    ).await.unwrap();
    assert_eq!(output(&answer)["sessionID"], "ses_a");
    assert_eq!(
        *host.team_messages.lock(),
        vec![
            ("ses_a".into(), "ses_b".into(), "Which API shape did you find? cite the file.".into()),
            ("ses_b".into(), "ses_a".into(), "Use Thing::from_parts; see src/thing.rs:42.".into()),
        ],
        "messages are directed and retain authenticated sender identity in the host record"
    );
    assert_eq!(output(&answer)["messagesUsed"], 4, "two onboarding messages are charged before the two peer messages");
    assert_eq!(host.onboarding.lock().len(), 2);
    assert!(host.onboarding.lock().iter().all(|(sender, _, _)| sender == "ses_root"));

    // An ancestry sibling not explicitly admitted cannot discover this team or send to it.
    let outsider = context(host.clone(), "ses_c", CancellationToken::new());
    assert!(TeamMembersTool.execute(json!({"generationID":"gen_1"}), outsider.clone()).await.is_err());
    assert!(SendMessageTool.execute(json!({"generationID":"gen_1","target":"alpha","text":"intrude"}), outsider).await.is_err());
    assert!(SendMessageTool.execute(json!({"generationID":"gen_1","target":"alpha","text":"self"}), a.clone()).await.is_err());
    assert_eq!(host.team_messages.lock().len(), 2, "refusals do not deliver");

    // Only the Lead closes; closed generations remain closed and reject messages after idle.
    assert!(TeamCloseTool.execute(json!({"generationID":"gen_1"}), a).await.is_err());
    TeamCloseTool.execute(json!({"generationID":"gen_1"}), lead).await.unwrap();
    assert!(SendMessageTool.execute(json!({"generationID":"gen_1","target":"bravo","text":"late"}), b).await.is_err());
    assert_eq!(host.team_messages.lock().len(), 2);
}

#[tokio::test]
async fn team_open_is_root_only_and_member_admission_checks_direct_descendants() {
    let host = Arc::new(ControlHost::tree());
    let child = context(host.clone(), "ses_a", CancellationToken::new());
    assert!(TeamOpenTool.execute(json!({}), child).await.is_err());
    let lead = context(host.clone(), "ses_root", CancellationToken::new());
    TeamOpenTool.execute(json!({}), lead).await.unwrap();
    assert!(host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_other").await.is_err());
    assert_eq!(host.team_members.lock().len(), 1, "failed admission leaves only the Lead enrolled");
}

#[tokio::test]
async fn team_message_refuses_reviewer_and_enforces_tool_payload_bound() {
    let host = Arc::new(ControlHost::tree());
    host.sessions.lock().get_mut("ses_c").unwrap().agent = Some("reviewer".into());
    let lead = context(host.clone(), "ses_root", CancellationToken::new());
    TeamOpenTool.execute(json!({}), lead).await.unwrap();
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_a").await.unwrap();
    assert_eq!(
        host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_c").await.unwrap().role,
        "reviewer",
        "reviewer is an explicit read/review-only member, not a worker"
    );
    let a = context(host.clone(), "ses_a", CancellationToken::new());
    let reviewer = SendMessageTool.execute(json!({"generationID":"gen_1","target":"charlie","text":"hello"}), a.clone()).await.unwrap_err();
    assert!(reviewer.message.contains("TEAM_REVIEWER_ISOLATED"));
    let long = "x".repeat(4001);
    let err = SendMessageTool.execute(json!({"generationID":"gen_1","target":"ses_root","text":long}), a).await.unwrap_err();
    assert!(err.message.contains("TEAM_MESSAGE_INVALID"));
    assert!(host.team_messages.lock().is_empty());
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
fn team_messaging_is_visible_to_workers_but_control_remains_lead_only() {
    let lead = DefinitionContext { session_is_task_root: true, ..Default::default() };
    let leaf = DefinitionContext::default();
    for tool in [
        &ListAgentsTool as &dyn Tool,
        &InterruptAgentTool as &dyn Tool,
        &WaitAgentTool as &dyn Tool,
        &TeamOpenTool as &dyn Tool,
        &TeamCloseTool as &dyn Tool,
    ] {
        assert!(tool.advertised(&lead), "{} should be advertised to a lead", tool.name());
        assert!(!tool.advertised(&leaf), "{} should be hidden from a leaf", tool.name());
    }
    for tool in [
        &SendMessageTool as &dyn Tool,
        &TeamMembersTool as &dyn Tool,
        &ClaimTool as &dyn Tool,
        &ReleaseTool as &dyn Tool,
        &ClaimsTool as &dyn Tool,
    ] {
        assert!(tool.advertised(&lead), "{} should be advertised to a lead", tool.name());
        assert!(tool.advertised(&leaf), "{} should be visible to a worker for generation-scoped use", tool.name());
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

#[tokio::test]
async fn worker_can_use_team_tools_only_after_host_membership_admission() {
    let host = Arc::new(ControlHost::tree());
    let worker = context(host.clone(), "ses_a", CancellationToken::new());
    let before_open = TeamMembersTool.execute(json!({"generationID":"gen_1"}), worker.clone()).await.unwrap_err();
    assert!(before_open.message.contains("TEAM_MEMBER_DENIED"));
    assert!(SendMessageTool.execute(
        json!({"generationID":"gen_1","target":"bravo","text":"not admitted"}),
        worker.clone(),
    ).await.is_err());
    assert!(host.team_messages.lock().is_empty());

    let lead = context(host.clone(), "ses_root", CancellationToken::new());
    TeamOpenTool.execute(json!({}), lead).await.unwrap();
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_a").await.unwrap();
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_b").await.unwrap();
    assert!(TeamMembersTool.execute(json!({"generationID":"gen_1"}), worker.clone()).await.is_ok());
    assert!(SendMessageTool.execute(
        json!({"generationID":"gen_1","target":"bravo","text":"admitted"}),
        worker,
    ).await.is_ok());
    assert_eq!(host.team_messages.lock().len(), 1);
    assert!(host.prompts.lock().is_empty(), "generation messaging must not bypass atomic host admission with session_prompt");
}

#[tokio::test]
async fn active_team_denies_unclassified_plugin_write_tools_before_execution() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let host = Arc::new(ControlHost::tree());
    open_team(host.clone(), &["ses_a"]).await;
    let called = Arc::new(AtomicBool::new(false));
    let tool = OpaqueTool(called.clone());
    let err = rally_tools::registry::run(
        &tool,
        tool.name(),
        json!({}),
        context(host, "ses_a", CancellationToken::new()),
    ).await.unwrap_err();
    assert!(err.message.contains("TEAM_TOOL_DENIED"));
    assert!(!called.load(Ordering::SeqCst), "the plugin body never executes without a team sandbox");
}

#[tokio::test]
async fn canonical_team_write_paths_require_an_explicit_assignment() {
    let host = Arc::new(ControlHost::tree());
    open_team(host.clone(), &["ses_a"]).await;
    let temp = tempfile::tempdir().unwrap();
    let destination = temp.path().join("src/new.rs");
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    let mut ctx = context(host.clone(), "ses_a", CancellationToken::new());
    ctx.directory = temp.path().to_path_buf();
    let canonical = rally_tools::file_access::canonical_write_path(&destination).unwrap();

    let denied = rally_tools::file_access::authorize_team_write(&ctx, &destination).await.err().unwrap();
    assert!(denied.contains("TEAM_WRITE_SCOPE_DENIED"));
    host.authorized_write_paths.lock().push(canonical.to_string_lossy().into_owned());
    let (authorized, permit) = rally_tools::file_access::authorize_team_write(&ctx, &destination).await.unwrap();
    assert_eq!(authorized, canonical);
    assert!(permit.is_some(), "the authorization lease must stay live for the file operation");
}

#[tokio::test]
async fn review_tool_requires_admitted_reviewer_and_never_inferrs_approval_from_empty_findings() {
    let definition = ReviewTool.definition(&DefinitionContext::default());
    assert_eq!(definition.input_schema["required"], json!([
        "generationID", "taskID", "expectedBoardRevision", "review"
    ]));
    assert_eq!(
        definition.input_schema["properties"]["review"]["properties"]["status"]["enum"],
        json!(["approved", "changes_requested", "blocked"])
    );
    assert!(definition.input_schema["properties"]["review"]["properties"]["findings"]["items"]["properties"]
        .get("reviewerSessionID").is_none(), "reviewer identity must be derived from authenticated context");
    let explicit_empty_approval = TeamReviewUpdate {
        status: TeamReviewStatus::Approved,
        summary: "Reviewed; no findings.".into(),
        findings: Vec::new(),
    };
    assert!(explicit_empty_approval.validate().is_ok(), "only explicit status can mean approval");
    let contradictory_approval = TeamReviewUpdate {
        status: TeamReviewStatus::Approved,
        summary: "Approved".into(),
        findings: vec![TeamReviewFinding {
            severity: TeamReviewSeverity::Blocking,
            title: "Missing test".into(),
            details: "The required regression test is absent.".into(),
            path: None,
            line: None,
        }],
    };
    assert!(contradictory_approval.validate().is_err());

    let host = Arc::new(ControlHost::tree());
    host.sessions.lock().get_mut("ses_c").unwrap().agent = Some("reviewer".into());
    open_team(host.clone(), &["ses_a"]).await;
    host.team_admit_member("ses_root", "gen_1", "ses_root", "ses_c").await.unwrap();
    *host.review_task.lock() = Some(json!({
        "id": 1,
        "generationID": "gen_1",
        "status": "complete",
        "ownerSession": "ses_a",
        "revision": 4
    }));

    let review = json!({
        "generationID": "gen_1",
        "taskID": 1,
        "expectedBoardRevision": 12,
        "review": {
            "status": "changes_requested",
            "summary": "The current implementation needs correction.",
            "findings": []
        }
    });
    let reviewer = context(host.clone(), "ses_c", CancellationToken::new());
    let result = ReviewTool.execute(review.clone(), reviewer).await.unwrap();
    assert_eq!(output(&result)["boardRevision"], 13);
    assert_eq!(host.review_updates.lock().len(), 1);
    assert_eq!(host.review_updates.lock()[0].0, "ses_root");
    assert_eq!(host.review_updates.lock()[0].1, "gen_1");
    assert_eq!(host.review_updates.lock()[0].2, "ses_c");
    assert_eq!(host.review_updates.lock()[0].3, 12);
    assert_eq!(host.review_updates.lock()[0].4.status, TeamReviewStatus::ChangesRequested);
    assert!(host.review_updates.lock()[0].4.findings.is_empty());

    host.review_task.lock().as_mut().unwrap()["ownerSession"] = json!("ses_c");
    let self_review = ReviewTool.execute(
        review.clone(),
        context(host.clone(), "ses_c", CancellationToken::new()),
    ).await.unwrap_err();
    assert!(self_review.message.contains("TEAM_REVIEW_SELF_APPROVAL"));
    let worker_review = ReviewTool.execute(
        review,
        context(host.clone(), "ses_a", CancellationToken::new()),
    ).await.unwrap_err();
    assert!(worker_review.message.contains("TEAM_REVIEW_DENIED"));
    assert_eq!(host.review_updates.lock().len(), 1, "denied calls never reach the durable mutation");
}

#[test]
fn team_file_tools_are_scoped_and_custom_tools_default_to_opaque() {
    use rally_tools::tools::{edit::EditTool, patch::PatchTool, read::ReadTool, write::WriteTool};
    use rally_tools::formatter::Formatter;
    use std::sync::atomic::AtomicBool;

    let formatter = Arc::new(Formatter::default());
    assert_eq!(WriteTool::new(formatter.clone()).team_capability(), TeamToolCapability::ScopedWrite);
    assert_eq!(EditTool::new(formatter.clone()).team_capability(), TeamToolCapability::ScopedWrite);
    assert_eq!(PatchTool::new(formatter).team_capability(), TeamToolCapability::ScopedWrite);
    assert_eq!(ReadTool.team_capability(), TeamToolCapability::ReadOnly);
    assert_eq!(OpaqueTool(Arc::new(AtomicBool::new(false))).team_capability(), TeamToolCapability::OpaqueWrite);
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
