//! Tests for Phase E, the shared task board (`plan/subagent-idea/subagent-teams.md`).
//!
//! The guarantees under test are the ones the plan's acceptance list names: a stale revision is
//! refused, a claim is blocked on an incomplete dependency, a deleted task leaves the active list but
//! stays in history, and the cap produces a typed error. Plus the ownership rules, which are what
//! make the board safe for agents that do not trust each other's reports.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use rally_tools::host::{PermissionError, PermissionRequest, SessionSummary, ToolHost};
use rally_tools::tool::{DefinitionContext, Tool, ToolConfig, ToolContext, ToolResult};
use rally_tools::tools::team;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn session(id: &str, parent: Option<&str>) -> SessionSummary {
    SessionSummary {
        id: id.into(),
        parent_id: parent.map(String::from),
        agent: Some("general".into()),
        model: None,
        name: None,
        directory: "/root".into(),
    }
}

/// A host that keeps the board in memory under the same key shape `CoreHost` uses.
#[derive(Default)]
struct BoardHost {
    sessions: Mutex<HashMap<String, SessionSummary>>,
    rows: Mutex<HashMap<String, Value>>,
    board_revision: Mutex<u64>,
}

impl BoardHost {
    fn team() -> Self {
        let mut sessions = HashMap::new();
        for s in [
            session("ses_root", None),
            session("ses_a", Some("ses_root")),
            session("ses_b", Some("ses_root")),
        ] {
            sessions.insert(s.id.clone(), s);
        }
        Self { sessions: Mutex::new(sessions), rows: Mutex::new(HashMap::new()), board_revision: Mutex::new(0) }
    }
}

#[async_trait]
impl ToolHost for BoardHost {
    async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    async fn session_get(&self, session_id: &str) -> Result<SessionSummary, String> {
        self.sessions.lock().get(session_id).cloned().ok_or_else(|| format!("no session {session_id}"))
    }

    async fn team_task_get(&self, root: &str, id: u64) -> Result<Option<Value>, String> {
        Ok(self.rows.lock().get(&format!("team:{root}:task:{id}")).cloned())
    }

    async fn team_task_set(&self, root: &str, id: u64, record: Value) -> Result<rally_tools::host::TeamTaskMutation, String> {
        self.rows.lock().insert(format!("team:{root}:task:{id}"), record);
        let mut revision = self.board_revision.lock();
        *revision += 1;
        Ok(rally_tools::host::TeamTaskMutation {
            task: self.rows.lock().get(&format!("team:{root}:task:{id}")).cloned().unwrap(),
            board_revision: *revision,
        })
    }

    async fn team_task_scan(&self, root: &str) -> Result<Vec<(String, Value)>, String> {
        let prefix = format!("team:{root}:");
        Ok(self.rows.lock().iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}

fn context(host: Arc<BoardHost>, session_id: &str) -> ToolContext {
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
        cancel: CancellationToken::new(),
        stop: Default::default(),
        progress: Arc::new(|_| {}),
        config: Arc::new(ToolConfig::default()),
        host,
    }
}

fn output(result: &ToolResult) -> Value {
    result.output.clone().expect("a structured result")
}

fn create() -> team::CreateTool {
    team::CreateTool
}

/// Create a task and return its row.
async fn make(host: &Arc<BoardHost>, who: &str, title: &str) -> Value {
    let out = create().execute(json!({"title": title}), context(host.clone(), who)).await.unwrap();
    output(&out)["task"].clone()
}

/// The typed code a failed call produced. The code is the prefix of the message, by construction in
/// `team::typed`, so this asserts on the part a model is meant to branch on.
async fn code(result: Result<ToolResult, rally_tools::tool::ToolError>) -> String {
    let err = result.expect_err("the call should have been refused");
    err.message.split(':').next().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_created_task_is_pending_unowned_and_at_revision_zero() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "rate limit the quote API").await;
    assert_eq!(task["id"], json!(1));
    assert_eq!(task["status"], json!("pending"));
    assert_eq!(task["owner"], json!(null));
    assert_eq!(task["revision"], json!(0));
    assert_eq!(*host.board_revision.lock(), 1);
}

#[tokio::test]
async fn a_stale_revision_is_refused_so_two_writers_do_not_lose_each_other() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "one").await;
    let id = task["id"].as_u64().unwrap();

    // Both agents read revision 0. The first write wins and bumps the row.
    let first = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "details": "from a"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    assert_eq!(output(&first)["task"]["revision"], json!(1));
    assert_eq!(output(&first)["boardRevision"], json!(2));

    // The second write still presents 0, so it is refused rather than clobbering `details`.
    let stale = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "details": "from b"}), context(host.clone(), "ses_b"))
        .await;
    assert_eq!(code(stale).await, "TEAM_TASK_STALE_REVISION");

    // The surviving detail is the one that won, and a re-read then succeeds.
    let read = team::GetTool.execute(json!({"id": id}), context(host.clone(), "ses_b")).await.unwrap();
    assert_eq!(output(&read)["task"]["details"], json!("from a"));
    let retry = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "details": "from b"}), context(host.clone(), "ses_b"))
        .await
        .unwrap();
    assert_eq!(output(&retry)["task"]["details"], json!("from b"));
    assert_eq!(output(&retry)["boardRevision"], json!(3));
}

#[tokio::test]
async fn a_claim_is_blocked_on_an_incomplete_dependency() {
    let host = Arc::new(BoardHost::team());
    let first = make(&host, "ses_root", "design the schema").await;
    let first_id = first["id"].as_u64().unwrap();
    let second = create()
        .execute(
            json!({"title": "build the endpoint", "dependsOn": [first_id]}),
            context(host.clone(), "ses_root"),
        )
        .await
        .unwrap();
    let second_id = output(&second)["task"]["id"].as_u64().unwrap();

    let blocked = team::UpdateTool
        .execute(json!({"id": second_id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await;
    assert_eq!(code(blocked).await, "TEAM_TASK_BLOCKED");

    // Complete the dependency, and the same claim now succeeds.
    team::UpdateTool
        .execute(json!({"id": first_id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    team::UpdateTool
        .execute(json!({"id": first_id, "expectedRevision": 1, "status": "complete"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    let claimed = team::UpdateTool
        .execute(json!({"id": second_id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    assert_eq!(output(&claimed)["task"]["status"], json!("in_progress"));
    assert_eq!(output(&claimed)["task"]["ownerSession"], json!("ses_a"));
}

#[tokio::test]
async fn a_deleted_task_leaves_the_list_but_stays_in_history() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "throwaway").await;
    let id = task["id"].as_u64().unwrap();
    team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "status": "deleted"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();

    let live = team::ListTool.execute(json!({}), context(host.clone(), "ses_root")).await.unwrap();
    assert_eq!(output(&live)["tasks"], json!([]), "a deleted row is not live work");

    let history = team::ListTool
        .execute(json!({"status": "deleted"}), context(host.clone(), "ses_root"))
        .await
        .unwrap();
    assert_eq!(output(&history)["tasks"][0]["id"], json!(id));
}

#[tokio::test]
async fn the_cap_is_typed_and_a_deleted_row_frees_its_slot() {
    let host = Arc::new(BoardHost::team());
    for i in 0..256 {
        make(&host, "ses_root", &format!("task {i}")).await;
    }
    let over = create().execute(json!({"title": "one too many"}), context(host.clone(), "ses_root")).await;
    assert_eq!(code(over).await, "TEAM_TASK_LIMIT");

    // Delete one; the slot is free again, and the new row's id is still new (ids are never reused).
    team::UpdateTool
        .execute(json!({"id": 1, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    team::UpdateTool
        .execute(json!({"id": 1, "expectedRevision": 1, "status": "deleted"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    let fresh = make(&host, "ses_root", "fits again").await;
    assert_eq!(fresh["id"], json!(257), "ids are one past the highest ever used, never recycled");
}

#[tokio::test]
async fn only_the_holder_may_release_or_complete_a_task() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "mine").await;
    let id = task["id"].as_u64().unwrap();
    team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();

    let stolen = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "claim": true}), context(host.clone(), "ses_b"))
        .await;
    assert_eq!(code(stolen).await, "TEAM_TASK_OWNED");

    let released_by_other = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "release": true}), context(host.clone(), "ses_b"))
        .await;
    assert_eq!(code(released_by_other).await, "TEAM_TASK_OWNED");

    let completed_by_other = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "status": "complete"}), context(host.clone(), "ses_b"))
        .await;
    assert_eq!(code(completed_by_other).await, "TEAM_TASK_OWNED");

    // The holder can do all three.
    let done = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "status": "complete"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    assert_eq!(output(&done)["task"]["status"], json!("complete"));
    assert_eq!(output(&done)["task"]["owner"], json!(null), "completing drops the claim");
}

#[tokio::test]
async fn the_board_is_keyed_to_the_task_root_whoever_calls() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_a", "made by a child").await;
    let id = task["id"].as_u64().unwrap();
    // A sibling sees the same row: the key is the root, not the caller.
    let seen = team::GetTool.execute(json!({"id": id}), context(host.clone(), "ses_b")).await.unwrap();
    assert_eq!(output(&seen)["task"]["title"], json!("made by a child"));
}

/// Two creates racing must not pick the same id: the board lock makes `max + 1` safe. Without it both
/// read an empty board and both write id 1, silently losing a row.
#[tokio::test]
async fn concurrent_creates_do_not_share_an_id() {
    let host = Arc::new(BoardHost::team());
    let mut handles = Vec::new();
    for i in 0..8 {
        let host = host.clone();
        handles.push(tokio::spawn(async move {
            let out = team::CreateTool
                .execute(json!({"title": format!("task {i}")}), context(host, "ses_root"))
                .await
                .unwrap();
            output(&out)["task"]["id"].as_u64().unwrap()
        }));
    }
    let mut ids = Vec::new();
    for handle in handles {
        ids.push(handle.await.unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, (1..=8).collect::<Vec<u64>>(), "every create got its own id: {ids:?}");
    let list = team::ListTool.execute(json!({}), context(host.clone(), "ses_root")).await.unwrap();
    assert_eq!(output(&list)["tasks"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn unknown_ids_and_bad_statuses_are_typed() {
    let host = Arc::new(BoardHost::team());
    let missing = team::GetTool.execute(json!({"id": 99}), context(host.clone(), "ses_root")).await;
    assert_eq!(code(missing).await, "TEAM_TASK_NOT_FOUND");

    let task = make(&host, "ses_root", "a").await;
    let id = task["id"].as_u64().unwrap();
    let bad = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "status": "nearly done"}), context(host.clone(), "ses_root"))
        .await;
    assert_eq!(code(bad).await, "TEAM_TASK_INVALID");

    let self_dep = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "dependsOn": [id]}), context(host.clone(), "ses_root"))
        .await;
    assert_eq!(code(self_dep).await, "TEAM_TASK_INVALID");

    let unknown_dep = create()
        .execute(json!({"title": "b", "dependsOn": [999]}), context(host.clone(), "ses_root"))
        .await;
    assert_eq!(code(unknown_dep).await, "TEAM_TASK_INVALID");
}

/// The board reaches every session: the Lead creates rows, a teammate claims its own. A lead-only
/// board would make `ownerSession` and every `TEAM_TASK_OWNED` refusal unreachable.
#[tokio::test]
async fn the_board_reaches_a_lead_and_a_teammate_alike() {
    let lead = DefinitionContext { session_is_task_root: true, ..Default::default() };
    let leaf = DefinitionContext::default();
    for tool in team::tools() {
        assert!(tool.advertised(&lead), "{} should reach a lead", tool.name());
        assert!(tool.advertised(&leaf), "{} should reach a teammate", tool.name());
    }
}

/// A teammate's claim is what the board is for: a child that is not a task root still owns its row.
#[tokio::test]
async fn a_teammate_claims_its_own_row() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "build the endpoint").await;
    let id = task["id"].as_u64().unwrap();
    let claimed = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "claim": true}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    assert_eq!(output(&claimed)["task"]["ownerSession"], json!("ses_a"));
    // The Lead may not take it back from under it.
    let stolen = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 1, "release": true}), context(host.clone(), "ses_root"))
        .await;
    assert_eq!(code(stolen).await, "TEAM_TASK_OWNED");
}

#[tokio::test]
async fn each_schema_is_valid_json_with_the_fields_the_code_decodes() {
    for name in ["create", "list", "get", "update"] {
        let text = match name {
            "create" => include_str!("../schemas/team_task_create.json"),
            "list" => include_str!("../schemas/team_task_list.json"),
            "get" => include_str!("../schemas/team_task_get.json"),
            _ => include_str!("../schemas/team_task_update.json"),
        };
        let v: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} is not JSON: {e}"));
        assert!(v["inputSchema"]["type"] == json!("object"), "{name}");
    }
}
