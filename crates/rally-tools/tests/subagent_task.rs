//! Phase D: task worktrees, claims, and the shared team file.
//!
//! A purpose-built mock host keeps these tests in `rally-tools` without pulling in storage or git.
//! The git-facing side (one `worktree add` per task) is exercised through the host's recorded
//! calls; the `.rally/team.md` file is written, staged and committed by the real helpers in a
//! temporary repository the test creates itself.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use rally_schema::types::ModelRef;
use rally_tools::host::{
    AgentSummary, PermissionError, PermissionRequest, SessionSummary, SubagentSpawnReservation, ToolHost,
};
use rally_tools::tool::{Tool, ToolConfig, ToolContext, ToolResult};
use rally_tools::tools::subagent::{
    PlanFile, SubagentTool, start_team_plan, team_brief,
};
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

    async fn subagent_spawn_reserve(
        &self,
        _parent_session_id: &str,
        _max_active: Option<u64>,
        generation_id: Option<&str>,
    ) -> Result<SubagentSpawnReservation, String> {
        Ok(SubagentSpawnReservation { id: "team-host-reservation".into(), generation_id: generation_id.map(str::to_string) })
    }

    async fn subagent_spawn_admit(
        &self,
        _reservation: &SubagentSpawnReservation,
        _child_session_id: &str,
    ) -> Result<Option<rally_tools::host::TeamMember>, String> {
        Ok(None)
    }

    async fn subagent_spawn_finish(
        &self,
        _reservation: SubagentSpawnReservation,
        _child_session_id: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn subagent_spawn_abort(
        &self,
        _reservation: SubagentSpawnReservation,
        _unstarted_child_session_id: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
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

/// Serialises the tests that point the process at an isolated git config.
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A real repository with one commit, a linked worktree on a detached HEAD (what
/// `git worktree add --detach` does), and a private `.git/info/exclude`.
///
/// The spawn's helpers run in this process, so the isolated config is the process's
/// `GIT_CONFIG_GLOBAL` (an empty file, or one carrying a user identity); `HOME` is untouched.
struct Repo {
    /// Keeps the temporary repository alive for the test's lifetime.
    _dir: tempfile::TempDir,
    /// `GIT_CONFIG_GLOBAL` for this repo: no identity, or the test's.
    config: std::path::PathBuf,
    /// Undoes the process-wide `GIT_CONFIG_GLOBAL` when the test ends.
    _env: std::sync::MutexGuard<'static, ()>,
    /// The parent checkout's branch, which the plan commit turns into the worktree's branch.
    branch: String,
    /// The checkout the Lead works in, beside which the task worktree is created.
    parent: std::path::PathBuf,
    worktree: std::path::PathBuf,
    exclude: std::path::PathBuf,
}

impl Repo {
    /// A repository with a git identity, so the plan can be committed.
    fn new() -> Self {
        Self::build(true)
    }

    /// A repository whose config has no identity: a fresh machine, with rally's old exclude line.
    fn without_identity() -> Self {
        let repo = Self::build(false);
        std::fs::write(&repo.exclude, ".rally/\n").unwrap();
        repo
    }

    fn build(identity: bool) -> Self {
        let env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // git records the worktree's admin path through the realpath of the tempdir; use the same.
        let base = std::fs::canonicalize(dir.path()).unwrap();
        // Every production command runs from a path a shell already made canonical, and git records
        // that path in the worktree's `.git`; build the fixture from the realpath for the same reason.
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let worktree = base.join("wt");
        let scope = base.join("scope");
        let config = scope.join("gitconfig");
        std::fs::create_dir_all(&scope).unwrap();
        let text = if identity { "[user]\n\tname = Rally Test\n\temail = rally@example.test\n" } else { "" };
        std::fs::write(&config, text).unwrap();
        // SAFETY: serialised by `ENV`; the guard restores the process when the test ends.
        unsafe {
            std::env::set_var("GIT_CONFIG_GLOBAL", &config);
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            std::env::set_var("XDG_CONFIG_HOME", &scope);
        }
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&root)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Rally Test")
                .env("GIT_AUTHOR_EMAIL", "rally@example.test")
                .env("GIT_COMMITTER_NAME", "Rally Test")
                .env("GIT_COMMITTER_EMAIL", "rally@example.test")
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        git(&["add", ".gitignore"]);
        git(&["commit", "-q", "-m", "init"]);
        // A task worktree is a sibling of the repository, so `<worktree>/..` is the checkout the
        // Lead works in and the plan commit takes its branch from there.
        git(&["worktree", "add", "--detach", "--", worktree.to_str().unwrap(), "HEAD"]);
        // The admin dir is named after the worktree's basename; find it rather than assume.
        let admin = std::fs::read_dir(root.join(".git/worktrees")).unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.join("gitdir").is_file())
            .expect("the linked worktree has an admin dir");
        // A linked worktree's exclude is its own; git only materialises it with `--relative-paths`.
        let exclude = admin.join("info/exclude");
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        std::fs::write(&exclude, "# kept verbatim\n*.bak\n").unwrap();
        Self { _dir: dir, config, _env: env, branch: "main".into(), parent: root, worktree, exclude }
    }

    /// `git <args>` inside the parent checkout (the Lead's) with the isolated config; stdout.
    fn git_in_parent(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(&self.parent)
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} in {:?}: {}", self.parent, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// `git <args>` inside the worktree with the isolated config; stdout on success.
    fn git_ok(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(&self.worktree)
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn git_fails(&self, args: &[&str]) -> bool {
        !std::process::Command::new("git")
            .current_dir(&self.worktree)
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    }

    /// The branch the parent checkout is on: the branch the task worktree was created for.
    fn task_branch(&self) -> &str {
        self.branch.as_str()
    }

    /// The production spawn step: write `team.md`, then commit it on the task branch.
    fn start_team(&self, task: &str) {
        let brief = team_brief(task, "add limits", "lead", self.task_branch(), &self.worktree);
        start_team_plan(&self.worktree, task, "feat/lead-rate-limiting", &brief).unwrap();
    }
}

#[test]
fn team_file_is_tracked_committed_and_gitignore_is_untouched() {
    // `git worktree add --detach` leaves a detached HEAD: the branch named at creation is checked out
    // by the same step that writes and commits `team.md`, so every child inherits the file.
    let repo = Repo::new();
    assert!(repo.git_fails(&["symbolic-ref", "--quiet", "HEAD"]), "precondition: created detached");
    std::fs::write(repo.worktree.join("unrelated.rs"), "fn main() {}\n").unwrap();
    repo.git_ok(&["add", "unrelated.rs"]);

    repo.start_team("rate-limiting");

    assert_eq!(repo.git_ok(&["symbolic-ref", "--short", "HEAD"]), "feat/lead-rate-limiting", "the plan commit checked out the task branch");
    assert_eq!(repo.git_ok(&["status", "--porcelain", "--", ".rally"]), "", "the worktree index knows the plan");
    assert_eq!(repo.git_ok(&["ls-tree", "-r", "--name-only", "HEAD", ".rally"]), ".rally/team.md", "team.md is tracked, nothing else under .rally/");
    assert_eq!(repo.git_ok(&["log", "-1", "--format=%s"]), "rally: start team plan for rate-limiting");
    assert_eq!(repo.git_ok(&["log", "-1", "--format=%B"]).lines().filter(|l| l.starts_with("Generated-By:")).collect::<Vec<_>>(), ["Generated-By: rally"]);
    // Only the plan was committed, and a file the child had staged was neither committed nor lost.
    assert_eq!(repo.git_ok(&["show", "--name-only", "--format=", "HEAD"]), ".rally/team.md");
    assert!(std::fs::read_to_string(repo.worktree.join("unrelated.rs")).unwrap().contains("fn main"));
    assert_eq!(repo.git_ok(&["diff", "--cached", "--name-only", "--", "unrelated.rs"]), "unrelated.rs", "still staged in the child's index");
    let content = repo.git_ok(&["show", "HEAD:.rally/team.md"]);
    assert!(content.contains("- Objective: add limits"), "{content}");
    assert!(content.contains("## lead"), "{content}");
    assert_eq!(std::fs::read_to_string(repo.worktree.join(".gitignore")).unwrap(), "target/\n", ".gitignore is untouched");
    assert_eq!(std::fs::read_to_string(repo.worktree.join(".rally/team.md")).unwrap().trim_end(), content);
}

#[test]
fn the_plan_commit_leaves_the_lead_s_and_the_child_s_staged_work_alone() {
    // Seeding the plan commit from a checkout's index would import that checkout's staged work: the
    // Lead's into the team branch, or the child's out of its own index. Both must survive untouched.
    let repo = Repo::new();
    std::fs::write(repo.parent.join("src.rs"), "fn b() {}\n").unwrap();
    repo.git_in_parent(&["add", "src.rs"]);
    assert_eq!(repo.git_in_parent(&["diff", "--cached", "--name-only"]), "src.rs", "precondition: the Lead has work staged");
    std::fs::write(repo.worktree.join("child.rs"), "fn child() {}\n").unwrap();
    repo.git_ok(&["add", "child.rs"]);

    repo.start_team("rate-limiting");

    // The commit is the team plan and nothing else.
    assert_eq!(repo.git_ok(&["show", "--name-only", "--format=", "HEAD"]), ".rally/team.md");
    assert!(!repo.git_ok(&["ls-tree", "--name-only", "HEAD"]).contains("src.rs"), "the Lead's staged file is not on the task branch");
    assert_eq!(repo.git_ok(&["diff", "--cached", "--name-only", "--", "child.rs"]), "child.rs", "the child's staged work stays staged");
    assert_eq!(repo.git_in_parent(&["diff", "--cached", "--name-only"]), "src.rs", "the Lead's staged work stays staged");
    assert_eq!(repo.git_in_parent(&["status", "--porcelain", "src.rs"]), "A  src.rs", "and is still an addition, not a change");
    assert_eq!(repo.git_ok(&["status", "--porcelain", "--", ".rally"]), "", "the worktree index knows the plan");
}

#[test]
fn a_second_child_does_not_commit_again_and_keeps_the_appended_section() {
    let repo = Repo::new();
    repo.start_team("rate-limiting");
    let first = repo.git_ok(&["log", "--format=%H"]);
    assert_eq!(first.lines().count(), 2, "init + the plan");

    // The first child appends its section and commits it with its own work.
    let mut plan = std::fs::read_to_string(repo.worktree.join(".rally/team.md")).unwrap();
    plan.push_str("## alpha\n\n- Did the limiter.\n");
    std::fs::write(repo.worktree.join(".rally/team.md"), &plan).unwrap();
    repo.git_ok(&["commit", "-q", "-am", "alpha: rate limiter"]);
    let second = repo.git_ok(&["log", "--format=%H"]);

    // The next child's spawn rewrites the worktree file (already current) and must not commit again —
    // and must not sweep a staged file of its own into a plan commit.
    std::fs::write(repo.worktree.join("staged.rs"), "fn staged() {}\n").unwrap();
    repo.git_ok(&["add", "staged.rs"]);
    repo.start_team("rate-limiting");

    assert_eq!(repo.git_ok(&["log", "--format=%H"]), second, "no second plan commit");
    assert_eq!(repo.git_ok(&["diff", "--cached", "--name-only"]), "staged.rs", "the staged file is left alone");
    assert_eq!(std::fs::read_to_string(repo.worktree.join(".rally/team.md")).unwrap(), plan, "the appended section is not lost");
}

#[test]
fn an_old_rally_exclude_line_is_removed_and_other_lines_survive() {
    let repo = Repo::new();
    // The old behaviour put `.rally/` in the worktree's exclude; git stores the pattern rooted at
    // the worktree (`/.rally/`), which is what this reproduces.
    std::fs::write(&repo.exclude, "# kept verbatim\n*.bak\n/.rally/").unwrap();

    repo.start_team("rate-limiting");

    assert_eq!(std::fs::read_to_string(&repo.exclude).unwrap(), "# kept verbatim\n*.bak\n");
    assert_eq!(repo.git_ok(&["ls-tree", "-r", "--name-only", "HEAD", ".rally"]), ".rally/team.md", "the removed line no longer hides the file");
    assert_eq!(repo.git_ok(&["status", "--porcelain", "--", ".rally"]), "");
    // rally's own unanchored line is understood too, and an exclude file holding nothing but it
    // goes back to not existing.
    std::fs::write(&repo.exclude, ".rally/\n").unwrap();
    PlanFile::locate(&repo.worktree, "feat/lead-rate-limiting").unwrap().write("again").unwrap();
    assert!(!repo.exclude.exists());
}

#[test]
fn no_git_identity_leaves_the_file_written_and_the_spawn_working() {
    // The isolated `HOME` has no user.name / user.email and the system config is off, which is a
    // fresh machine. The spawn's real helper returns an error for it to record as a warning; the
    // file is written and nothing is lost.
    let repo = Repo::without_identity();
    let brief = team_brief("rate-limiting", "add limits", "lead", repo.task_branch(), &repo.worktree);
    let reason = start_team_plan(&repo.worktree, "rate-limiting", "feat/lead-rate-limiting", &brief).expect_err("no identity, so no commit");
    assert!(reason.contains("Author identity unknown") || reason.contains("user.email"), "{reason}");

    assert_eq!(std::fs::read_to_string(repo.worktree.join(".rally/team.md")).unwrap(), brief, "the file is written");
    assert_eq!(repo.git_ok(&["symbolic-ref", "--short", "HEAD"]), "feat/lead-rate-limiting", "the task branch, even without a commit");
    assert_eq!(repo.git_ok(&["log", "--format=%s"]).lines().count(), 1, "only the init commit");
    assert_eq!(repo.git_ok(&["diff", "--cached", "--name-only"]), "", "nothing left half-staged");
}

#[test]
fn an_old_rally_exclude_line_does_not_error_the_spawn() {
    // An old exclude entry is read and removed before `team.md` is written, so it never blocks the
    // tracked plan. (Anchors differ between git and a hand-written pattern; both are recognised.)
    let repo = Repo::new();
    for line in ["/.rally/", ".rally/"] {
        std::fs::write(&repo.exclude, format!("# kept verbatim\n*.bak\n{line}")).unwrap();
        PlanFile::locate(&repo.worktree, "feat/lead-rate-limiting").unwrap().write("plan").unwrap();
        assert_eq!(std::fs::read_to_string(&repo.exclude).unwrap(), "# kept verbatim\n*.bak\n", "{line} was removed");
    }
}

#[test]
fn a_plain_checkout_writes_the_plan_without_touching_gitignore() {
    // `write` only: no commit, no exclude file, and the repository file that must stay put.
    let temp = tempfile::tempdir().unwrap();
    let worktree = temp.path().join("plain");
    std::fs::create_dir_all(worktree.join(".git")).unwrap();
    std::fs::write(worktree.join(".gitignore"), "target/\n").unwrap();

    let brief = team_brief("rate-limiting", "add limits", "lead", "feat/lead-rate-limiting", &worktree);
    PlanFile::locate(&worktree, "feat/lead-rate-limiting").unwrap().write(&brief).unwrap();

    let content = std::fs::read_to_string(worktree.join(".rally/team.md")).unwrap();
    assert_eq!(content, brief);
    assert!(content.contains("- Objective: add limits"));
    assert!(content.contains("- Stop condition: `cargo test --workspace`"));
    assert!(content.contains("## lead"));
    assert_eq!(std::fs::read_to_string(worktree.join(".gitignore")).unwrap(), "target/\n", ".gitignore is untouched");
    assert!(!worktree.join(".git/info").exists(), "no exclude file is created");
}

/// The Lead's checkout in a real repository, with just enough host to place a child: the create is
/// the production git one, not a mock.
struct GitHost {
    lead: String,
    parent: String,
    sessions: Mutex<HashMap<String, SessionSummary>>,
    placed: Mutex<Vec<(String, Option<String>)>>,
}

#[async_trait]
impl ToolHost for GitHost {
    async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    async fn session_get(&self, id: &str) -> Result<SessionSummary, String> {
        self.sessions.lock().get(id).cloned().ok_or_else(|| format!("session not found: {id}"))
    }

    async fn session_children(&self, _id: &str) -> Result<Vec<SessionSummary>, String> {
        Ok(Vec::new())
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
        Ok(session(&id, Some("ses_root"), None, directory.as_deref().unwrap_or(&self.lead)))
    }

    async fn subagent_spawn_reserve(
        &self,
        _parent_session_id: &str,
        _max_active: Option<u64>,
        generation_id: Option<&str>,
    ) -> Result<SubagentSpawnReservation, String> {
        Ok(SubagentSpawnReservation { id: "git-host-reservation".into(), generation_id: generation_id.map(str::to_string) })
    }

    async fn subagent_spawn_admit(
        &self,
        _reservation: &SubagentSpawnReservation,
        _child_session_id: &str,
    ) -> Result<Option<rally_tools::host::TeamMember>, String> {
        Ok(None)
    }

    async fn subagent_spawn_finish(
        &self,
        _reservation: SubagentSpawnReservation,
        _child_session_id: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn subagent_spawn_abort(
        &self,
        _reservation: SubagentSpawnReservation,
        _unstarted_child_session_id: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }

    async fn session_prompt(&self, _session_id: &str, _text: &str, _resume: Option<bool>) -> Result<(), String> {
        Ok(())
    }

    /// The production create: discover the Lead's repo, then `Git::worktree_create` for the branch.
    async fn worktree_create_from(
        &self, _project_id: &str, from: &str, branch: &str, name: &str, _parent: Option<&str>,
    ) -> Result<Value, String> {
        let git = rally_git::Git::new();
        let source = git.discover(Path::new(from)).await.ok_or_else(|| format!("{from} is not a repository"))?;
        std::fs::create_dir_all(&self.parent).map_err(|e| e.to_string())?;
        let target = rally_git::worktree::allocate_directory(Path::new(&self.parent), Some(name))
            .map_err(|e| e.to_string())?;
        git.worktree_create(&source, &target, Some(branch)).await.map_err(|e| e.message)?;
        let directory = rally_git::worktree::canonical(&target).map_err(|e| e.to_string())?;
        Ok(json!({"directory": directory.display().to_string(), "branch": branch}))
    }
}

/// `git <args>` in `cwd`, asserting success; trimmed stdout.
fn git_in(cwd: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(cwd).output().expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test]
async fn a_task_spawn_creates_its_worktree_on_a_branch_that_did_not_exist() {
    // The existing spawn tests name `main`, which exists; a real spawn's first child names
    // `feat/<lead>-<task>`, which does not. `git worktree add --detach` needs its ref to resolve, so
    // that spawn failed live with `fatal: invalid reference`. This is that case, through real git.
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let lead = base.join("lead");
    std::fs::create_dir_all(&lead).unwrap();
    git_in(&lead, &["init", "-q", "-b", "main"]);
    git_in(&lead, &["config", "user.email", "test@rally.test"]);
    git_in(&lead, &["config", "user.name", "Rally Test"]);
    git_in(&lead, &["commit", "-q", "--allow-empty", "-m", "root"]);
    let branch = "feat/first-child-rate-limiting";
    let missing = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", branch])
        .current_dir(&lead)
        .output()
        .unwrap();
    assert!(!missing.status.success(), "precondition: the task branch does not exist");

    let lead_text = lead.display().to_string();
    let host = Arc::new(GitHost {
        lead: lead_text.clone(),
        parent: base.join("worktree").display().to_string(),
        sessions: Mutex::new(HashMap::from([("ses_root".into(), session("ses_root", None, None, &lead_text))])),
        placed: Mutex::new(Vec::new()),
    });
    let ctx = ToolContext {
        session_id: "ses_root".into(),
        message_id: "msg_test".into(),
        call_id: "call_test".into(),
        agent: "general".into(),
        directory: lead.clone(),
        worktree: lead.clone(),
        project_id: "prj".into(),
        workspace_id: None,
        global: Arc::new(rally_util::Global::resolve()),
        cancel: CancellationToken::new(),
        stop: Default::default(),
        progress: Arc::new(|_| {}),
        config: Arc::new(ToolConfig::default()),
        host: host.clone(),
    };
    let result = SubagentTool
        .execute(spawn_input("rate-limiting", "First child"), ctx)
        .await
        .expect("a spawn on a task branch that does not exist yet succeeds");
    assert_eq!(out(&result)["status"], json!("running"));

    // The child's worktree exists, on the branch the spawn named, at the Lead's HEAD.
    let placed = host.placed.lock().clone();
    assert_eq!(placed.len(), 1, "the child was placed in a task worktree");
    let directory = Path::new(placed[0].1.as_deref().expect("an explicit task directory"));
    assert!(directory.is_dir(), "{} exists", directory.display());
    assert_eq!(git_in(directory, &["rev-parse", "--abbrev-ref", "HEAD"]), branch, "the child is on the task branch");
    let branch_head = git_in(&lead, &["rev-parse", "--verify", "--quiet", branch]);
    assert_eq!(
        git_in(&lead, &["rev-parse", &format!("{branch}^")]),
        git_in(&lead, &["rev-parse", "HEAD"]),
        "the task branch starts at the Lead's HEAD"
    );
    assert_eq!(
        git_in(&lead, &["show", "--name-only", "--format=", &branch_head]),
        ".rally/team.md",
        "and the spawn's own plan commit sits on top of it"
    );
}
