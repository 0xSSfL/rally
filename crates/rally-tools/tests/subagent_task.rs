//! Phase D: task worktrees, claims, and the shared team file.
//!
//! A purpose-built mock host keeps these tests in `rally-tools` without pulling in storage or git.
//! The git-facing side (one `worktree add` per task) is exercised through the host's recorded
//! calls; the `.rally/team.md` file is written into a temp worktree the test creates itself.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use rally_schema::types::ModelRef;
use rally_tools::host::{AgentSummary, PermissionError, PermissionRequest, SessionSummary, ToolHost};
use rally_tools::tool::{Tool, ToolConfig, ToolContext, ToolResult};
use rally_tools::tools::subagent::{SubagentTool, team_brief, write_team_files};
use rally_tools::tools::subagent_control::{
    ClaimTool, ClaimsTool, ListAgentsTool, ReleaseTool, claimed_by_message, iso_utc,
};
use serde_json::{Value, json};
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
struct TeamHost {
    sessions: Mutex<HashMap<String, SessionSummary>>,
    children: Mutex<HashMap<String, Vec<SessionSummary>>>,
    /// kv storage: key → value. Claim and task records share this map.
    kv: Mutex<HashMap<String, Value>>,
    /// Worktree creations the tool asked the host to perform.
    created: Mutex<Vec<(String, String, String)>>,
    /// Session creations with an explicit directory, in order.
    placed: Mutex<Vec<(String, Option<String>)>>,
    /// Prompt texts sent to spawned children, in order: `(sessionID, text)`.
    prompts: Mutex<Vec<(String, String)>>,
    /// Names recorded for spawned children, in order.
    names: Mutex<Vec<(String, String)>>,
}

impl TeamHost {
    fn tree() -> Self {
        let sessions = [
            session("ses_root", None, None, "/lead"),
            session("ses_a", Some("ses_root"), Some("alpha"), "/lead"),
            session("ses_b", Some("ses_root"), Some("bravo"), "/lead"),
            session("ses_c", Some("ses_root"), Some("charlie"), "/lead"),
        ];
        let mut by_id = HashMap::new();
        let mut children: HashMap<String, Vec<SessionSummary>> = HashMap::new();
        for s in sessions {
            if let Some(parent) = &s.parent_id {
                children.entry(parent.clone()).or_default().push(s.clone());
            }
            by_id.insert(s.id.clone(), s);
        }
        Self { sessions: Mutex::new(by_id), children: Mutex::new(children), ..Self::default() }
    }
}

#[async_trait]
impl ToolHost for TeamHost {
    async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    async fn session_get(&self, id: &str) -> Result<SessionSummary, String> {
        self.sessions.lock().get(id).cloned().ok_or_else(|| format!("session not found: {id}"))
    }

    async fn session_children(&self, id: &str) -> Result<Vec<SessionSummary>, String> {
        Ok(self.children.lock().get(id).cloned().unwrap_or_default())
    }

    async fn agent_resolve(&self, name: &str) -> Result<Option<AgentSummary>, String> {
        Ok(Some(AgentSummary {
            id: name.into(), name: name.into(), mode: "subagent".into(), hidden: false,
            description: None, model: None,
        }))
    }

    async fn session_create_in(
        &self, _parent_id: &str, _title: &str, _agent: &str,
        _model: Option<ModelRef>, directory: Option<String>,
    ) -> Result<SessionSummary, String> {
        let id = format!("ses_child{}", self.placed.lock().len() + 1);
        self.placed.lock().push((id.clone(), directory.clone()));
        Ok(session(&id, Some("ses_root"), None, directory.as_deref().unwrap_or("/lead")))
    }

    async fn session_prompt(&self, session_id: &str, text: &str, _resume: Option<bool>) -> Result<(), String> {
        self.prompts.lock().push((session_id.into(), text.into()));
        Ok(())
    }

    async fn session_set_name(&self, session_id: &str, name: &str) -> Result<(), String> {
        self.names.lock().push((session_id.into(), name.into()));
        Ok(())
    }

    async fn worktree_create_from(
        &self, _project_id: &str, from: &str, branch: &str, name: &str, _parent: Option<&str>,
    ) -> Result<Value, String> {
        self.created.lock().push((from.into(), branch.into(), name.into()));
        Ok(json!({"directory": format!("/wt/{name}"), "branch": branch}))
    }

    async fn task_worktree_get(&self, root: &str, task: &str) -> Result<Option<Value>, String> {
        Ok(self.kv.lock().get(&format!("subagent-task:{root}:{task}")).cloned())
    }

    async fn task_worktree_set(&self, root: &str, task: &str, record: Value) -> Result<(), String> {
        self.kv.lock().insert(format!("subagent-task:{root}:{task}"), record);
        Ok(())
    }

    async fn claim_scan(&self, root: &str) -> Result<Vec<(String, Value)>, String> {
        let prefix = format!("subagent-claim:{root}:");
        Ok(self.kv.lock().iter()
            .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|p| (k.clone(), v.clone(), p.to_string())))
            .map(|(k, v, p)| (k, v, p))
            .map(|(k, v, _)| {
                // The tool passes full keys (`subagent-claim:<root>:<path>`); `claims_for` splits
                // on the last colon to recover the path.
                (k, v)
            })
            .collect())
    }

    async fn claim_get(&self, root: &str, path: &str) -> Result<Option<Value>, String> {
        Ok(self.kv.lock().get(&format!("subagent-claim:{root}:{path}")).cloned())
    }

    async fn claim_set(&self, root: &str, path: &str, record: Value) -> Result<(), String> {
        self.kv.lock().insert(format!("subagent-claim:{root}:{path}"), record);
        Ok(())
    }

    async fn claim_remove(&self, root: &str, path: &str) -> Result<(), String> {
        self.kv.lock().remove(&format!("subagent-claim:{root}:{path}"));
        Ok(())
    }
}

fn context(host: Arc<TeamHost>, session_id: &str, directory: &Path) -> ToolContext {
    ToolContext {
        session_id: session_id.into(),
        message_id: "msg_test".into(),
        call_id: "call_test".into(),
        agent: "general".into(),
        directory: directory.to_path_buf(),
        worktree: directory.to_path_buf(),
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

fn out(result: &ToolResult) -> Value {
    result.output.clone().expect("structured output")
}

#[test]
fn subagent_schema_declares_workspace_and_task() {
    let schema: Value = serde_json::from_str(include_str!("../schemas/subagent.json")).unwrap();
    let input = &schema["inputSchema"];
    assert_eq!(input["properties"]["workspace"]["enum"], json!(["shared", "task"]));
    assert_eq!(input["properties"]["workspace"]["default"], json!("shared"));
    assert_eq!(input["properties"]["task"]["pattern"], json!("^[a-z][a-z0-9-]{0,39}$"));
}

fn spawn_input(task: &str, description: &str) -> Value {
    json!({
        "agent": "general",
        "description": description,
        "prompt": "do the work",
        "workspace": "task",
        "task": task,
    })
}

#[tokio::test]
async fn two_children_with_the_same_task_reuse_one_worktree_and_branch() {
    // Exercise the production `resolve_workspace` path: the first spawn creates the worktree,
    // the second must reuse its kv record and not call `worktree_create_from` again.
    let host = Arc::new(TeamHost::tree());
    let ctx = context(host.clone(), "ses_root", Path::new("/lead"));

    let first = SubagentTool.execute(spawn_input("rate-limiting", "First child"), ctx.clone()).await.unwrap();
    let second = SubagentTool.execute(spawn_input("rate-limiting", "Second child"), ctx.clone()).await.unwrap();

    let created = host.created.lock();
    assert_eq!(created.len(), 1, "worktree add ran once for two children of one task: {created:?}");
    assert_eq!(created[0].1, "feat/first-child-rate-limiting");
    assert_eq!(created[0].2, "rate-limiting");
    drop(created);

    let placed = host.placed.lock();
    assert_eq!(placed.len(), 2, "both children were placed in a task worktree");
    assert_eq!(placed[0].1.as_deref(), Some("/wt/rate-limiting"));
    assert_eq!(placed[1].1, placed[0].1, "both children see the same directory");
    drop(placed);

    // The branch was registered once, in the task record the notice reads later.
    let record = host.task_worktree_get("ses_root", "rate-limiting").await.unwrap().unwrap();
    assert_eq!(record["directory"], json!("/wt/rate-limiting"));
    assert_eq!(record["branch"], json!("feat/first-child-rate-limiting"));
    assert_eq!(record["createdBy"], json!("ses_root"));

    // A different task triggers a second worktree creation and a different directory.
    let other = SubagentTool.execute(spawn_input("other-task", "Third child"), ctx).await.unwrap();
    let created = host.created.lock();
    assert_eq!(created.len(), 2, "a new task creates a second worktree");
    assert_eq!(created[1].2, "other-task");
    drop(created);
    let placed = host.placed.lock();
    assert_eq!(placed.len(), 3);
    assert_eq!(placed[2].1.as_deref(), Some("/wt/other-task"));
    assert_ne!(placed[2].1, placed[0].1, "different tasks get different directories");
    drop(placed);

    // Both children of the first task were actually prompted in the shared worktree.
    let prompts = host.prompts.lock();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[0].1.contains(".rally/team.md"));
    assert!(prompts[1].1.contains(".rally/team.md"));
    drop(prompts);

    for result in [first, second, other] {
        assert_eq!(out(&result)["status"], json!("running"));
    }
}

#[tokio::test]
async fn claim_then_second_claim_reports_the_holder_and_release_clears_it() {
    let host = Arc::new(TeamHost::tree());
    let a = context(host.clone(), "ses_a", Path::new("/wt/rate-limiting"));
    let b = context(host.clone(), "ses_b", Path::new("/wt/rate-limiting"));

    let first = ClaimTool.execute(json!({"paths": ["src/middleware/mod.rs"]}), a.clone()).await.unwrap();
    let claims = out(&first)["claims"].as_array().unwrap().clone();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["owner"], json!("general"));
    assert_eq!(claims[0]["sessionID"], json!("ses_a"));
    assert!(claims[0]["expires"].as_str().unwrap().ends_with('Z'));

    let second = ClaimTool.execute(json!({"paths": ["./src/middleware/mod.rs"]}), b.clone()).await.unwrap();
    let held = out(&second)["claims"].as_array().unwrap().clone();
    assert_eq!(held[0]["sessionID"], json!("ses_a"), "the second claim reports the holder");

    let listed = ClaimsTool.execute(json!({}), a.clone()).await.unwrap();
    let listed_out = out(&listed);
    assert_eq!(listed_out["claims"].as_array().unwrap().len(), 1);
    let agents = ListAgentsTool.execute(json!({}), context(host.clone(), "ses_root", Path::new("/lead"))).await.unwrap();
    let agents = out(&agents)["agents"].as_array().unwrap().clone();
    let alpha = agents.iter().find(|a| a["sessionID"] == json!("ses_a")).unwrap();
    assert_eq!(alpha["claims"], json!(["/wt/rate-limiting/src/middleware/mod.rs"]));

    let released = ReleaseTool.execute(json!({"paths": ["src/middleware/mod.rs"]}), a.clone()).await.unwrap();
    assert_eq!(out(&released)["released"].as_array().unwrap().len(), 1);
    let empty = ClaimsTool.execute(json!({}), a).await.unwrap();
    assert_eq!(out(&empty)["claims"], json!([]));
    let b_claims = ClaimsTool.execute(json!({}), b).await.unwrap();
    assert_eq!(out(&b_claims)["claims"], json!([]), "release removed the shared record");
}

#[tokio::test]
async fn an_expired_claim_is_not_reported_as_held() {
    let host = Arc::new(TeamHost::tree());
    let holder = context(host.clone(), "ses_a", Path::new("/wt/rate-limiting"));
    let other = context(host.clone(), "ses_b", Path::new("/wt/rate-limiting"));
    // Write a claim whose expiry is already in the past.
    host.claim_set("ses_root", "/wt/rate-limiting/stale.rs", json!({
        "owner": "alpha", "sessionID": "ses_a", "expires": 1u64,
    })).await.unwrap();
    let result = ClaimTool.execute(json!({"paths": ["stale.rs"]}), other).await.unwrap();
    let claims = out(&result)["claims"].as_array().unwrap().clone();
    assert_eq!(claims[0]["sessionID"], json!("ses_b"), "an expired claim is taken over");
    let listed = ClaimsTool.execute(json!({}), holder).await.unwrap();
    let listed_out = out(&listed);
    let claims = listed_out["claims"].as_array().unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["sessionID"], json!("ses_b"));
}

#[test]
fn claim_error_names_the_holder_and_expiry_in_iso8601() {
    // The exact message `CoreHost::claim_check` returns is built by this helper.
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_utc(1_600_000_000_000), "2020-09-13T12:26:40Z");
    assert_eq!(
        claimed_by_message("wire", 1_600_000_000_000),
        "FILE_CLAIMED_BY: wire (expires 2020-09-13T12:26:40Z)"
    );
}

#[test]
fn team_file_is_written_with_exclude_and_never_touches_gitignore() {
    // Reproduces the file layout a linked worktree has, then calls the real writer.
    let temp = std::env::temp_dir().join(format!("rally-phase-d-{}", std::process::id()));
    let worktree = temp.join("wt");
    let common = temp.join("common");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::create_dir_all(common.join("worktrees/wt/info")).unwrap();
    std::fs::write(worktree.join(".git"), format!("gitdir: {}\n", common.join("worktrees/wt").display())).unwrap();
    let gitignore = worktree.join(".gitignore");
    std::fs::write(&gitignore, "target/\n").unwrap();
    let exclude = common.join("worktrees/wt/info/exclude");
    std::fs::write(&exclude, "# existing\n").unwrap();

    let brief = team_brief("rate-limiting", "add limits", "lead", "feat/lead-rate-limiting");
    write_team_files(&worktree, &brief).unwrap();
    // A second write is idempotent: the exclude line is not duplicated.
    write_team_files(&worktree, &brief).unwrap();

    let content = std::fs::read_to_string(worktree.join(".rally/team.md")).unwrap();
    assert_eq!(content, brief);
    assert!(content.contains("- Objective: add limits"));
    assert!(content.contains("- Stop condition: `cargo test --workspace`"));
    assert!(content.contains("## lead"));
    let excluded = std::fs::read_to_string(&exclude).unwrap();
    assert_eq!(excluded.lines().filter(|l| l.trim() == ".rally/").count(), 1);
    assert!(excluded.starts_with("# existing\n"));
    assert_eq!(std::fs::read_to_string(&gitignore).unwrap(), "target/\n", ".gitignore is untouched");
    std::fs::remove_dir_all(temp).unwrap();
}
