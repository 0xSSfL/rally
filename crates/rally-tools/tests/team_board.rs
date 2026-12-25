//! Tests for Phase E, the shared task board (the design notes).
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

// ---------------------------------------------------------------------------------------------
// Host metadata survives the projection
// ---------------------------------------------------------------------------------------------

/// A row shaped like the host persists it during a collaboration generation: the typed board
/// fields plus metadata this tool never sets and must never drop.
fn host_row(id: u64, title: &str, review: Option<Value>) -> Value {
    let mut row = json!({
        "id": id,
        "title": title,
        "details": "",
        "status": "pending",
        "owner": null,
        "ownerSession": null,
        "dependsOn": [],
        "writeScopes": [],
        "revision": 3,
        "generationID": "team_test",
        "ownerHistory": ["ses_a"],
        "lastOwnerSession": "ses_a",
    });
    if let Some(review) = review {
        row["review"] = review;
    }
    row
}

/// The review core persists for a blocking finding; the Lead routes its summary and findings.
fn blocking_review() -> Value {
    json!({
        "status": "changes_requested",
        "summary": "The artifact still holds the placeholder.",
        "findings": [{
            "id": "finding-1",
            "severity": "blocking",
            "status": "open",
            "title": "Placeholder left in the artifact",
            "summary": "Placeholder left in the artifact",
            "details": "release.txt line 2 is the placeholder, not the release.",
            "path": "release.txt",
            "line": 2,
            "reviewerSessionID": "ses_reviewer",
        }],
        "reviewerSessionID": "ses_reviewer",
        "reviewer": "reviewer",
        "round": 1,
        "correctionRounds": 1,
        "timeCreated": 1_700_000_000_000u64,
    })
}

fn seed(host: &BoardHost, id: u64, row: Value) {
    host.rows.lock().insert(format!("team:ses_root:task:{id}"), row);
}

/// A generation's rows carry host metadata the typed board fields do not name. Get and list return
/// the stored row, not a projection of it: the Lead reads `review.summary`/`review.findings` from
/// `team_task_get` to route a blocked review, so dropping them routes a fallback instead.
#[tokio::test]
async fn get_and_list_preserve_host_review_metadata() {
    let host = Arc::new(BoardHost::team());
    let review = blocking_review();
    seed(&host, 1, host_row(1, "prepare the release", Some(review.clone())));
    // A row written before review metadata existed has no such field and still reads.
    seed(&host, 2, json!({
        "id": 2, "title": "legacy row", "details": "", "status": "pending",
        "owner": null, "ownerSession": null, "dependsOn": [], "writeScopes": [], "revision": 0,
    }));

    let got = team::GetTool.execute(json!({"id": 1}), context(host.clone(), "ses_root")).await.unwrap();
    let task = output(&got)["task"].clone();
    assert_eq!(task["review"], review, "the whole review survives, not just its status");
    assert_eq!(task["generationID"], json!("team_test"));
    assert_eq!(task["ownerHistory"], json!(["ses_a"]));
    assert_eq!(task["lastOwnerSession"], json!("ses_a"));
    assert_eq!(task["revision"], json!(3), "the typed projection still reads the named fields");

    let legacy = team::GetTool.execute(json!({"id": 2}), context(host.clone(), "ses_root")).await.unwrap();
    let legacy = output(&legacy)["task"].clone();
    assert_eq!(legacy["title"], json!("legacy row"));
    assert!(legacy.get("review").is_none(), "no review is invented for an old row");

    let list = team::ListTool.execute(json!({}), context(host.clone(), "ses_root")).await.unwrap();
    let rows = output(&list)["tasks"].as_array().unwrap().clone();
    let first = rows.iter().find(|row| row["id"] == json!(1)).expect("row 1 is listed");
    assert_eq!(first["review"], review);
    let second = rows.iter().find(|row| row["id"] == json!(2)).expect("row 2 is listed");
    assert!(second.get("review").is_none());
}

async fn refused_update(host: &Arc<BoardHost>, input: Value) -> String {
    team::UpdateTool
        .execute(input, context(host.clone(), "ses_a"))
        .await
        .expect_err("the update should be refused")
        .message
}

/// A legacy (non-generation) update is a read-modify-write of the stored row: it must keep the host
/// metadata it did not touch. The model still cannot name that metadata as input.
#[tokio::test]
async fn a_legacy_update_roundtrips_host_metadata_and_input_cannot_inject_it() {
    let host = Arc::new(BoardHost::team());
    let review = blocking_review();
    seed(&host, 1, host_row(1, "prepare the release", Some(review.clone())));

    let updated = team::UpdateTool
        .execute(json!({"id": 1, "expectedRevision": 3, "details": "from the owner"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    assert_eq!(output(&updated)["task"]["details"], json!("from the owner"));
    assert_eq!(output(&updated)["task"]["review"], review, "the mutation result carries the review too");

    let stored = host.rows.lock().get("team:ses_root:task:1").cloned().unwrap();
    assert_eq!(stored["review"], review, "the roundtrip wrote the review back unchanged");
    assert_eq!(stored["generationID"], json!("team_test"));
    assert_eq!(stored["revision"], json!(4), "the typed fields still advance");

    // A model cannot inject review or generation authority: the input stays closed.
    let review_input = refused_update(&host, json!({"id": 1, "expectedRevision": 4, "review": {"status": "approved"}})).await;
    assert!(review_input.contains("unknown field"), "{review_input}");
    let generation_input = refused_update(&host, json!({"id": 1, "expectedRevision": 4, "generationID": "team_other"})).await;
    assert!(generation_input.contains("unknown field"), "{generation_input}");
    assert_eq!(host.rows.lock().get("team:ses_root:task:1").cloned().unwrap()["revision"], json!(4), "nothing was written");
}

/// Core writes review metadata, generation membership and owner history on the same board row
/// this tool types. A get/list or read-modify-write mutation must carry those host-owned fields
/// through untouched instead of silently stripping them.
#[tokio::test]
async fn host_owned_row_metadata_survives_read_list_and_update() {
    let host = Arc::new(BoardHost::team());
    let task = make(&host, "ses_root", "carry review metadata").await;
    let id = task["id"].as_u64().unwrap();
    {
        let key = format!("team:ses_root:task:{id}");
        let mut rows = host.rows.lock();
        let row = rows.get_mut(&key).unwrap();
        row["generationID"] = json!("team_test");
        row["review"] = json!({
            "status": "changes_requested",
            "summary": "The artifact still holds the placeholder.",
            "round": 1
        });
        row["reviewRounds"] = json!(2);
        row["lastOwnerSession"] = json!("ses_a");
        row["futureHostField"] = json!({"nested": [1, 2, 3]});
    }

    let read = team::GetTool.execute(json!({"id": id}), context(host.clone(), "ses_a")).await.unwrap();
    let row = output(&read)["task"].clone();
    assert_eq!(row["review"]["summary"], json!("The artifact still holds the placeholder."));
    assert_eq!(row["futureHostField"]["nested"], json!([1, 2, 3]));

    let list = team::ListTool.execute(json!({}), context(host.clone(), "ses_a")).await.unwrap();
    let listed = output(&list)["tasks"].as_array().unwrap()[0].clone();
    assert_eq!(listed["reviewRounds"], json!(2));
    assert_eq!(listed["lastOwnerSession"], json!("ses_a"));

    let updated = team::UpdateTool
        .execute(json!({"id": id, "expectedRevision": 0, "details": "edited"}), context(host.clone(), "ses_a"))
        .await
        .unwrap();
    let row = output(&updated)["task"].clone();
    assert_eq!(row["details"], json!("edited"));
    assert_eq!(row["review"]["round"], json!(1));
    assert_eq!(row["generationID"], json!("team_test"));
    assert_eq!(row["futureHostField"]["nested"], json!([1, 2, 3]));
}
