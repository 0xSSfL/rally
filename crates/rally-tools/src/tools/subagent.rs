//! `subagent` (`core/src/tool/plugin/subagent.ts`). Session/job work is delegated to `ToolHost`.

use async_trait::async_trait;
use rally_schema::ModelRef;
use serde::Deserialize;
use serde_json::{Value, json};

use super::subagent_backend::{Backend, Dispatch, IN_PROCESS, IN_PROCESS_FORK, Seed};
use crate::host::{JobRecovery, ToolHost};
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use crate::util::js;

pub const DESCRIPTION: &str = "Spawns an agent in a child session to work on the specified task.\nSubagents always run in the background: the call returns immediately with a sessionID, and you receive a `<subagent>` message each time the child goes idle, including after later work.\nFor a bounded collaborative team, open a generation first, create task rows with dependencies/writeScopes, then spawn each worker with that generationID and a distinct task brief. The host admits each child and queues trusted onboarding before its first prompt; never spawn an ordinary worker and enroll it after it starts. The defaults are 8 workers, 64 messages and 16 wakeups per generation. An explicitly admitted reviewer has a separate read/review-only role: no peer messages, task claims, or file writes. `writeScopes` are enforced for direct file tools; shell, arbitrary MCP and unclassified plugin tools are denied during team work unless the host provides an equivalent sandbox.\nKeep work non-overlapping, or briefly tell the user what you launched and end your response. Do not sleep, poll, or proactively check on progress.\nNew child sessions start with fresh context unless `context` is set; \"fork\" copies the parent's completed turns into the child, \"seed\" points at them instead (the child stores a pointer and its history is prefixed at load, so a large parent is not duplicated). Either way, include all relevant context and instructions when you don't pass a sessionID.\nPass the returned sessionID to continue that specific child conversation. A follow-up to a running child joins its current run.";

/// The triage rule (`assets/prompt/subagent/triage.txt`): judge solo vs team before spawning.
pub const PROMPT_TRIAGE: &str = include_str!("../../../../assets/prompt/subagent/triage.txt");
/// The staffing rule (`assets/prompt/subagent/staffing.txt`): staff from the ladder, never above the parent.
pub const PROMPT_STAFFING: &str = include_str!("../../../../assets/prompt/subagent/staffing.txt");

/// The reviewer staffing rule, stated once and reused by the tests.
pub const REVIEWER_RULE: &str = "A `reviewer` child is staffed from a model in a different provider when one is available, else the strongest allowed model; it never reviews work on the model that wrote it.";

/// Description after the session hook (`Available subagents:` list, sorted by id).
///
/// The triage rule is always present — whether a team is warranted does not depend on which agents
/// happen to be spawnable. The staffing rule rides with the list, because staffing is only a decision
/// when there is something to staff from.
pub fn description(subagents: Option<&[crate::tool::SubagentSummary]>) -> String {
    let mut lines = vec![DESCRIPTION.to_string(), String::new(), PROMPT_TRIAGE.trim_end().into()];
    if let Some(list) = subagents.filter(|l| !l.is_empty()) {
        let mut sorted = list.to_vec();
        sorted.sort_by(|a, b| js::locale_compare(&a.id, &b.id));
        lines.push(String::new());
        lines.push("Available subagents:".into());
        for agent in sorted {
            lines.push(format!(
                "- {}: {}",
                agent.id,
                agent.description.unwrap_or_else(|| "This subagent should only be called when explicitly requested.".into())
            ));
        }
        lines.push(String::new());
        lines.push(REVIEWER_RULE.into());
        lines.push(String::new());
        lines.push(PROMPT_STAFFING.trim_end().into());
    }
    lines.join("\n")
}

pub fn background_text(session_id: &str) -> String {
    [
        format!("The subagent is working in the background (sessionID: {session_id}). You will receive a <subagent> message when it goes idle, and again after each later round of work."),
        "DO NOT sleep, poll, proactively check on its progress, or duplicate this subagent's work.".into(),
        "Work on non-overlapping tasks, or briefly tell the user what you launched and end your response.".into(),
        "To send it follow-ups or change its instructions while it runs, call subagent again with this sessionID.".into(),
    ]
    .join("\n")
}

/// `Model.Ref.parse`.
pub fn parse_model(input: &str) -> Option<ModelRef> {
    let provider_end = input.find('/').filter(|i| *i > 0)?;
    let provider = &input[..provider_end];
    let rest = &input[provider_end + 1..];
    let (id, variant) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    if id.is_empty() || provider.contains('#') || variant.is_some_and(|v| v.is_empty() || v.contains('#')) {
        return None;
    }
    Some(ModelRef { id: id.into(), provider_id: provider.into(), variant: variant.map(String::from) })
}

/// Whether `model` (`"providerID/modelID"`, `#variant` ignored) is allowed by an allowlist.
///
/// An entry ending in `/` is a provider prefix and allows every model of that provider (`"p/"` allows
/// `"p/anything"`); any other entry must equal the model exactly. The caller handles an empty list.
pub(crate) fn model_allowed(model: &str, allowed: &[String]) -> bool {
    let model = model.split('#').next().unwrap_or(model);
    allowed.iter().any(|entry| match entry.strip_suffix('/') {
        Some(provider) => model.split_once('/').is_some_and(|(p, _)| p == provider),
        None => entry == model,
    })
}

/// How a new child is seeded (`context` in the schema).
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Context {
    /// A one-line prefix plus the prompt.
    #[default]
    Fresh,
    /// The parent's completed turns, then the prompt.
    Fork,
    /// A pointer to the parent's completed turns (Phase A′): the child stores `metadata.seed` and
    /// `history::load` prepends the prefix, so the turns are never copied into the child's store.
    Seed,
}

/// Where a new child runs. `Shared` (the default) is today's behaviour: the Lead's directory.
/// `Task` puts every child naming the same task into one dedicated worktree on one branch.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Workspace {
    #[default]
    Shared,
    Task,
}

#[derive(Deserialize)]
struct Input {
    agent: String,
    description: String,
    prompt: String,
    model: Option<String>,
    /// The handle later control calls address this child by. Derived from `description` when omitted.
    name: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    #[serde(default)]
    context: Option<Context>,
    #[serde(default)]
    workspace: Workspace,
    task: Option<String>,
    /// The user's override of the triage guard: set only when the user explicitly asked for a team.
    #[serde(rename = "forceTeam", default)]
    force_team: Option<bool>,
    /// Why the user's team request overrides triage. Required with `forceTeam`, and recorded in
    /// the child's brief and the log (HO-31).
    #[serde(rename = "forceTeamReason", default)]
    force_team_reason: Option<String>,
    /// An open generation whose Lead is atomically admitting this new child before its first turn.
    #[serde(rename = "generationID", default)]
    generation_id: Option<String>,
}

/// A valid task slug: lowercase letter, up to 39 lowercase letters, digits or dashes.
fn valid_task(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= 40
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// One per-process keyed mutex namespace, mirroring `file_mutation::with_lock`, so two simultaneous
/// first-claimants for one task cannot both run `git worktree add`.
static TASK_LOCKS: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
    std::sync::LazyLock::new(Default::default);

/// The one keyed mutex namespace for team-wide state. Phase D takes it per task worktree; the shared
/// task board (Phase E) takes it per root, because every row of one board is read-then-written and a
/// CAS is only a CAS if nothing interleaves between the read and the write.
pub(crate) async fn with_task_lock(key: &str) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = TASK_LOCKS.lock().entry(key.to_string()).or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(()))).clone();
    lock.lock_owned().await
}

/// The resolved placement of a new child: `None` uses the parent's location; `Some` is the task
/// worktree's directory. The branch is persisted in the task record and the completion notice reads
/// it from there, so no duplicate lives in the spawn path.
struct Placement {
    directory: Option<String>,
    task: Option<String>,
}

/// Resolve (and, for the first claimant, create) the task worktree. Any failure is a typed error:
/// a Lead that asked for isolation and got the Lead's directory would merge the wrong branch.
async fn resolve_workspace(host: &dyn ToolHost, ctx: &ToolContext, input: &Input, root: &str) -> Result<Placement, ToolError> {
    if input.workspace == Workspace::Shared {
        return Ok(Placement { directory: None, task: None });
    }
    let task = input.task.as_deref().filter(|t| valid_task(t)).ok_or_else(|| {
        ToolError::new("workspace: \"task\" requires task: a lowercase letter followed by up to 39 lowercase letters, digits or dashes.")
    })?;
    let key = format!("subagent-task:{root}:{task}");
    let _guard = with_task_lock(&key).await;
    let existing = host.task_worktree_get(root, task).await.map_err(|m| {
        ToolError::with_cause("Unable to read the task worktree record", ErrorCause::Error(m))
    })?;
    if let Some(record) = existing {
        let directory = record.get("directory").and_then(Value::as_str).ok_or_else(|| {
            ToolError::new(format!("Task worktree record for \"{task}\" has no directory"))
        })?.to_string();
        return Ok(Placement { directory: Some(directory), task: Some(task.into()) });
    }
    // The Lead's directory is the git source; the parent from config is a read-only seed.
    let parent = host.worktree_parent(&ctx.project_id).await;
    let parent = parent.as_deref();
    let lead_slug = slug(&input.description);
    let branch = format!("feat/{lead_slug}-{task}");
    let created = host.worktree_create_from(&ctx.project_id, ctx.directory.to_string_lossy().as_ref(), &branch, task, parent)
        .await
        .map_err(|m| ToolError::with_cause(format!("Unable to create the task worktree for \"{task}\""), ErrorCause::Error(m)))?;
    let directory = created.get("directory").and_then(Value::as_str).ok_or_else(|| {
        ToolError::new(format!("Task worktree for \"{task}\" was created without a directory"))
    })?.to_string();
    let record = json!({
        "directory": directory,
        "branch": branch,
        "created": crate::util::now_ms(),
        "createdBy": ctx.session_id,
    });
    host.task_worktree_set(root, task, record).await.map_err(|m| {
        ToolError::with_cause(format!("Unable to register the task worktree for \"{task}\""), ErrorCause::Error(m))
    })?;
    // A bounded collaboration generation uses the enforced task board as its ownership source.
    // The legacy shared `.rally/team.md` writer is intentionally skipped: it is an implicit write
    // outside any task's declared writeScopes.
    if input.generation_id.is_none() {
        write_team_file(&directory, host, ctx, input, task, &branch).await;
    }
    Ok(Placement { directory: Some(directory), task: Some(task.into()) })
}

/// `.rally/team.md` is the team's shared, durable picture: objective, stop condition, subtasks with
/// owners and declared paths, and merge order. It is written once, on the task branch, committed
/// there, with an append-only section per agent. It is the only path under `.rally/` that is tracked.
///
/// A failure of the commit is a recorded warning, never a spawn failure: a missing team plan must
/// not block a child.
async fn write_team_file(directory: &str, _host: &dyn ToolHost, ctx: &ToolContext, input: &Input, task: &str, branch: &str) {
    // A relative task directory means "inside the child's worktree", the same rule every other tool
    // applies; an absolute one is already the task worktree.
    let root = crate::util::resolve(ctx.worktree.as_path(), directory);
    let brief = team_brief(task, &input.description, &ctx.agent, branch, root.as_path());
    if let Err(error) = start_team_plan(root.as_path(), task, branch, &brief) {
        tracing::warn!(%error, root = %root.display(), "the team plan was written but not committed");
    }
}

/// The spawn's whole team-plan step: write `.rally/team.md` and commit it on the task branch, only
/// on first creation. Public so the integration test drives the same sequence the tool does. A
/// failure at either half is returned for the caller to record — never a spawn error.
pub fn start_team_plan(root: &std::path::Path, task: &str, branch: &str, brief: &str) -> Result<(), String> {
    let plan = PlanFile::locate(root, branch)?;
    plan.write_once(brief).map_err(|e| format!("could not write the team plan: {e}"))?;
    plan.commit(&format!("rally: start team plan for {task}"))
}

/// The `.rally/team.md` body: objective, stop condition, branch, merge order and the first agent's
/// section. Pure so the shape is testable without a filesystem.
///
/// `root` is the worktree; it names the worktree's own exclude file, so an agent reading the plan
/// knows where that file is and does not touch it.
pub fn team_brief(task: &str, objective: &str, agent: &str, branch: &str, root: &std::path::Path) -> String {
    let exclude = PlanFile::locate(root, branch).map(|p| p.exclude.display().to_string()).unwrap_or_else(|_| "(none)".into());
    format!(
        "# Team: {task}\n\n- Objective: {objective}\n- Stop condition: `cargo test --workspace`\n- Task branch: `{branch}`\n- Merge order: the Lead merges `{branch}` when every child has settled; do not merge from a child.\n- Worktree exclude: `{exclude}` (never edit it or the repository `.gitignore`)\n\n## {agent}\n\n- Declared paths: (none declared yet; append your own below)\n\n"
    )
}

/// The trailing line of every plan commit, so rally-made commits are recognisable in history.
const RALLY_TRAILER: &str = "Generated-By: rally";

/// The temporary index `commit` seeds, one per call.
///
/// `pid + now_ms` alone is not unique enough: every commit in one process shares the pid, so two
/// plans committed in the same millisecond asked for the same file. Git creates `<index>.lock`
/// while it writes, so the loser failed with `Unable to create ...: File exists` and its commit
/// never landed — the task branch kept one commit instead of two, and `write_team_file` only logs
/// that failure. The counter makes the name unique per call without a random source or any
/// coordination between committing threads.
fn plan_index_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "rally-plan-{}-{}-{}.index",
        std::process::id(),
        crate::util::now_ms(),
        unique_suffix()
    ))
}

/// A per-call discriminator, process-wide and monotonic.
fn unique_suffix() -> u64 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// `.rally/team.md` and the worktree's private exclude file. Only `team.md` is ever tracked;
/// everything else under `.rally/` stays untracked, and the repository's `.gitignore` is never read
/// or written.
pub struct PlanFile {
    /// The worktree root (git runs here).
    root: std::path::PathBuf,
    team: std::path::PathBuf,
    exclude: std::path::PathBuf,
    /// The task branch the plan commit belongs on.
    branch: String,
}

impl PlanFile {
    /// A linked worktree's `.git` is a file pointing at the admin dir
    /// (`<common>/worktrees/<name>`), where its private `info/exclude` lives; when `.git` is a
    /// directory (a plain checkout) the conventional path is used.
    pub fn locate(root: &std::path::Path, branch: &str) -> Result<Self, String> {
        let dot_git = root.join(".git");
        let git_dir = if dot_git.is_dir() {
            dot_git
        } else {
            common_worktree_git_dir(&dot_git).ok_or_else(|| format!("{} is not a git worktree", root.display()))?
        };
        Ok(Self {
            root: root.to_path_buf(),
            team: root.join(".rally").join("team.md"),
            exclude: git_dir.join("info").join("exclude"),
            branch: branch.to_string(),
        })
    }

    /// Drop a `.rally/` line an earlier rally put in this worktree's exclude; every other line is
    /// kept verbatim, and a file that held nothing else goes back to not existing.
    ///
    /// Both spellings are matched: a bare `.rally/` (what rally wrote before) and `/.rally/` (how
    /// git itself stores a worktree-exclude pattern rooted at the worktree). Missing that line would
    /// keep the plan untrackable; it could never hide anybody's work.
    fn drop_exclude_line(&self) {
        let Ok(existing) = std::fs::read_to_string(&self.exclude) else { return };
        let ours = |line: &str| matches!(line.trim(), ".rally/" | "/.rally/");
        if !existing.lines().any(ours) {
            return;
        }
        let kept: String = existing.split_inclusive('\n').filter(|line| !ours(line)).collect();
        let result = if kept.trim().is_empty() {
            std::fs::remove_file(&self.exclude).map_err(|e| io_error(crate::file_mutation::FileError::from_io(&e, &self.exclude)))
        } else {
            crate::file_mutation::write_bytes(&self.exclude, kept.as_bytes()).map_err(io_error)
        };
        if let Err(error) = result {
            tracing::warn!(%error, exclude = %self.exclude.display(), "could not clean the worktree exclude");
        }
    }

    /// Write `team.md` unless the worktree already has one; nothing else under `.rally/` is written,
    /// staged or committed.
    ///
    /// The plan is written once, at creation. A later child's spawn must not reset the file to the
    /// first brief: whatever earlier agents appended is theirs, and they commit it themselves.
    pub fn write_once(&self, brief: &str) -> std::io::Result<()> {
        if self.team.exists() {
            self.drop_exclude_line();
            return Ok(());
        }
        self.write(brief)
    }

    /// Write `team.md`; nothing else under `.rally/` is written, staged or committed.
    pub fn write(&self, brief: &str) -> std::io::Result<()> {
        self.drop_exclude_line();
        crate::file_mutation::write_bytes(&self.team, brief.as_bytes()).map_err(io_error)
    }

    /// Commit `.rally/team.md` alone on the task branch. Returns `Err` with the reason instead of
    /// failing anything: the caller records a warning.
    ///
    /// - Only the first creation commits. A `team.md` already in `HEAD` is left alone, so a later
    ///   child's spawn cannot sweep whatever else it has staged into a plan commit. Later agents
    ///   append and commit the plan with their own work.
    /// - `git worktree add --detach` leaves the task worktree on a detached HEAD; the named branch
    ///   is checked out here, in the same step, before anything else can run in the worktree.
    /// - The plan is committed through a temporary index (the parent checkout's index plus this one
    ///   file), so the child's own staged work is neither committed nor disturbed.
    /// - No git identity configured is the ordinary case on a fresh machine: reported as an error
    ///   for the caller to log, with the file written and uncommitted.
    pub fn commit(&self, message: &str) -> Result<(), String> {
        let relative = ".rally/team.md";
        let root = self.root.as_path();
        if git(root, &["cat-file", "-e", &format!("HEAD:{relative}")]).is_ok() {
            return Ok(());
        }
        checkout_branch(root, &self.branch)?;
        // Seed from the commit, never from a checkout's index: the parent's index may carry the
        // Lead's staged work, and the child's may carry its own, and neither belongs in this commit.
        let index = plan_index_path();
        let spec = index.as_os_str();
        let result = (|| {
            git_env(root, &["read-tree", "HEAD"], Some(spec))?;
            git_env(root, &["add", "--", relative], Some(spec))?;
            git_env(root, &["commit", "--quiet", "--no-verify", "-m", message, "-m", RALLY_TRAILER], Some(spec))?;
            // Teach the child's own index this one path (and only this one), so `git status` there is
            // clean and its later commit does not report the plan as deleted. Anything else the child
            // had staged stays exactly as it was.
            git(root, &["add", "--", relative]).map(|_| ())
        })();
        // The index and the `.lock` git may have left beside it (git removes it on success).
        let _ = std::fs::remove_file(&index);
        let _ = std::fs::remove_file(index.with_extension("index.lock"));
        result
    }
}

/// Put the worktree on `branch`. The task worktree starts detached, so the branch is created (or
/// moved) at the commit the worktree holds — the parent's.
fn checkout_branch(root: &std::path::Path, branch: &str) -> Result<(), String> {
    if git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok().as_deref() == Some(branch) {
        return Ok(());
    }
    // Only move a branch this worktree already has; a new name is created at `HEAD`, and a branch
    // another checkout holds (the Lead's own, while it is detached) is never reset.
    let exists = git(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok();
    if exists {
        git(root, &["checkout", "--quiet", "--detach"])?;
        git(root, &["checkout", "--quiet", "-B", branch])
    } else {
        let head = git(root, &["rev-parse", "HEAD"])?;
        git(root, &["checkout", "--quiet", "-b", branch, &head])
    }
    .map(|_| ())
}

/// Run `git` in `root` with an environment cleared of the variables that would point it at another
/// repository or index (an inherited `GIT_DIR` from a wrapper would make this commit in the wrong
/// tree), returning trimmed stdout or a readable error.
fn git(root: &std::path::Path, args: &[&str]) -> Result<String, String> {
    git_env(root, args, None)
}

/// [`git`] with `GIT_INDEX_FILE` pointing at `index` (the plan commit's temporary index).
fn git_env(root: &std::path::Path, args: &[&str], index: Option<&std::ffi::OsStr>) -> Result<String, String> {
    let mut command = std::process::Command::new("git");
    command
        .current_dir(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(std::process::Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command.output().map_err(|e| format!("git {}: {e}", args.first().copied().unwrap_or_default()))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    Err(format!("git {}: {}", args.first().copied().unwrap_or_default(), String::from_utf8_lossy(&output.stderr).trim()))
}

/// `FileError` carries the reason as a string; surface it as an `io::Error` so callers have one type.
fn io_error(error: crate::file_mutation::FileError) -> std::io::Error {
    use crate::file_mutation::FileError;
    match error {
        FileError::NotFound => std::io::Error::new(std::io::ErrorKind::NotFound, "not found"),
        FileError::WrongKind(kind) => std::io::Error::other(format!("wrong kind: {kind}")),
        FileError::Failed(message) => std::io::Error::other(message),
    }
}

/// Resolve a linked worktree's private git dir from its `.git` file (`gitdir: /path/to/.git/worktrees/x`).
fn common_worktree_git_dir(dot_git: &std::path::Path) -> Option<std::path::PathBuf> {
    let text = std::fs::read_to_string(dot_git).ok()?;
    let path = text.strip_prefix("gitdir:")?.trim();
    let candidate = std::path::PathBuf::from(path);
    Some(if candidate.is_absolute() { candidate } else { dot_git.parent()?.join(candidate) })
}

/// The line appended to every spawn brief so children know where the shared plan lives.
pub const TEAM_BRIEF_LINE: &str = "the plan is `.rally/team.md`, committed on the task branch; append to your section and commit it with your work, do not rewrite another agent's.";

/// What opens the model ladder block of a new child's brief: the offer is a hint the Lead weighs,
/// never a rule it must obey.
pub const LADDER_BRIEF_INTRO: &str =
    "Legal cheaper models for a helper (cheapest first; a hint, not a rule — choose the cheapest that can do the job, never above your own model's price):";

/// The staffing block for a new child's brief, or `None` when the host offered nothing. The task
/// profile lines (HO-31) and the model ladder are separate blocks: the profile describes the
/// task, the ladder the models, and only the latter opens with [`LADDER_BRIEF_INTRO`].
fn ladder_note(ladder: &[String]) -> Option<String> {
    if ladder.is_empty() {
        return None;
    }
    let is_profile = |line: &String| line.starts_with("task profile:") || line.starts_with("triage:");
    let mut out = String::new();
    let profile: Vec<&String> = ladder.iter().filter(|l| is_profile(l)).collect();
    if !profile.is_empty() {
        out.push_str("\n\nStaffing read of this task (deterministic, a hint):");
        for line in profile {
            out.push_str("\n- ");
            out.push_str(line);
        }
    }
    let rungs: Vec<&String> = ladder.iter().filter(|l| !is_profile(l)).collect();
    if !rungs.is_empty() {
        out.push_str(&format!("\n\n{LADDER_BRIEF_INTRO}"));
        for line in rungs {
            out.push_str("\n- ");
            out.push_str(line);
        }
    }
    Some(out)
}

/// The `name` pattern (`^[a-z][a-z0-9_-]{0,31}$`): a lowercase letter, then up to 31 more of
/// lowercase letters, digits, `_` and `-`. Pure so the rule is testable without a host.
fn valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    s.len() <= 32 && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// The name a child gets when the model does not pass one: the description, lowercased, with every
/// run of other characters collapsed to a single `-`, trimmed, and fitted to the pattern.
///
/// The `agent-` prefix for a description that does not start with a letter is applied **before**
/// the truncation, so the result is always a valid [`valid_name`] — a 32-character name that starts
/// with a digit would otherwise become 38 characters when prefixed.
fn slug(description: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in description.chars() {
        if c.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        return "agent".into();
    }
    if !out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.insert_str(0, "agent-");
    }
    out.truncate(32);
    out
}

/// `base`, or the first free `-2` … `-99` suffix of it. `None` when all 98 suffixed names are taken.
///
/// A suffixed name is fitted back to 32 characters by shortening the stem, so a suffixed name is
/// still addressable by a later control call.
fn unique_name(base: &str, taken: &[String]) -> Option<String> {
    let free = |candidate: &str| !taken.iter().any(|t| t == candidate);
    if free(base) {
        return Some(base.to_string());
    }
    for n in 2..=99u32 {
        let suffix = format!("-{n}");
        let room = 32 - suffix.len();
        let stem = &base[..room.min(base.len())];
        let candidate = format!("{stem}{suffix}");
        if free(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Count sessions actually running in `session_id`'s family tree, excluding the caller.
///
/// Historical non-archived children remain in session history but do not consume the active
/// concurrency cap. The walk goes to the root first — a caller can be anywhere in the tree — then
/// breadth-first down. The caller is never counted: it is the one spawning, so its own busy turn
/// is not "another active subagent" (and would otherwise trip the team-triage guard on a nested
/// child's first spawn).
async fn tree_size(host: &dyn ToolHost, session_id: &str) -> Result<u64, String> {
    let mut root = session_id.to_string();
    let mut seen = std::collections::HashSet::from([root.clone()]);
    loop {
        let session = host.session_get(&root).await?;
        match session.parent_id {
            // A host that reports a cycle must not hang the walk.
            Some(parent) if seen.insert(parent.clone()) => root = parent,
            _ => break,
        }
    }
    let mut count = 0u64;
    let mut visited = std::collections::HashSet::from([root.clone()]);
    let mut queue = std::collections::VecDeque::from([root]);
    while let Some(id) = queue.pop_front() {
        for child in host.session_children(&id).await? {
            if !visited.insert(child.id.clone()) {
                continue;
            }
            if child.id != session_id && host.subagent_running(&child.id).await {
                count += 1;
            }
            queue.push_back(child.id);
        }
    }
    Ok(count)
}

/// The name a **new** child is given: the model's, validated, or the description's slug, made unique
/// among the caller's direct children.
///
/// The name is claimed by reading the siblings and then writing it once the child exists. Two
/// simultaneous spawns with the same explicit name can therefore both pass this check and both take
/// it; the next spawn sees the collision and suffixes. That is not atomic — the session store has no
/// compare-and-set on metadata — and it is deliberate: a name is a handle, not a lock.
async fn claim_name(host: &dyn ToolHost, session_id: &str, input: &Input) -> Result<String, ToolError> {
    let base = match &input.name {
        Some(name) if !valid_name(name) => {
            return Err(ToolError::new(format!(
                "Invalid subagent name \"{name}\". Use ^[a-z][a-z0-9_-]{{0,31}}$: a lowercase letter, then up to 31 lowercase letters, digits, \"_\" or \"-\"."
            )));
        }
        Some(name) => name.clone(),
        None => slug(&input.description),
    };
    // A host that cannot list children cannot prove a collision either; the default is no siblings.
    let taken: Vec<String> =
        host.session_children(session_id).await.unwrap_or_default().into_iter().filter_map(|c| c.name).collect();
    unique_name(&base, &taken).ok_or_else(|| {
        ToolError::new(format!(
            "No free subagent name for \"{base}\": its siblings already use \"{base}\" and every suffix from -2 to -99. Pass a different name."
        ))
    })
}

/// What `execute` does about seeding. A pure decision, so the "a follow-up never re-seeds" rule is
/// testable without a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// New child, seeded with the one-line prefix.
    Fresh,
    /// New child, seeded with the parent's completed turns.
    Fork,
    /// New child, seeded by a pointer to the parent's turns rather than a copy (Phase A′).
    Seed,
    /// Existing child: its prompt as written, whatever `context` says.
    FollowUp,
}

fn plan(context: Context, existing: bool) -> Plan {
    match (context, existing) {
        (_, true) => Plan::FollowUp,
        (Context::Fork, false) => Plan::Fork,
        (Context::Seed, false) => Plan::Seed,
        (Context::Fresh, false) => Plan::Fresh,
    }
}

pub struct SubagentTool;

impl SubagentTool {
    pub(crate) async fn resolve_model(&self, ctx: &ToolContext, input: &str) -> Result<ModelRef, ToolError> {
        let reference = parse_model(input).ok_or_else(|| {
            ToolError::new(format!("Invalid model \"{input}\". Use \"providerID/modelID\" or \"providerID/modelID#variant\"."))
        })?;
        let unable = |m: String| ToolError::with_cause("Unable to list models", ErrorCause::Error(m));
        let matches = |m: &crate::host::ModelSummary| m.provider_id == reference.provider_id && m.id == reference.id;
        let models = ctx.host.models_available().await.map_err(unable)?;
        let Some(model) = models.iter().find(|m| matches(m)) else {
            // `models.available(["image", "decision"])`: image models are listed first.
            let mut other = None;
            for (kind, article) in [("image", "an image"), ("decision", "a decision")] {
                if ctx.host.models_list(&[kind.to_string()]).await.map_err(unable)?.iter().any(matches) {
                    other = Some(article);
                    break;
                }
            }
            return Err(ToolError::new(match other {
                Some(article) => format!(
                    "Model \"{}/{}\" is {article} model; subagents need a chat model. Use the models tool to find one.",
                    reference.provider_id, reference.id
                ),
                None => format!(
                    "Model \"{}/{}\" is not available. Use the models tool to see what is available.",
                    reference.provider_id, reference.id
                ),
            }));
        };
        // The allowlist is checked before the variant checks: a model outside `experimental.subagent_models`
        // is refused whatever its variant, so the user hears the bound, not a variant mismatch.
        if let Some(allowed) = &ctx.config.subagent_models
            && !allowed.is_empty()
            && !model_allowed(&format!("{}/{}", reference.provider_id, reference.id), allowed)
        {
            return Err(ToolError::new(format!(
                "MODEL_ROUTE_NOT_ALLOWED: \"{}/{}\" is not in experimental.subagent_models. Allowed: {}.",
                reference.provider_id, reference.id, allowed.join(", ")
            )));
        }
        if let Some(variant) = &reference.variant {
            if !model.variants.iter().any(|v| v == variant) {
                return Err(ToolError::new(if model.variants.is_empty() {
                    format!("Model \"{}/{}\" has no variants. Omit the variant.", reference.provider_id, reference.id)
                } else {
                    format!(
                        "Variant \"{variant}\" is not available for \"{}/{}\". Available: {}.",
                        reference.provider_id,
                        reference.id,
                        model.variants.join(", ")
                    )
                }));
            }
        }
        Ok(reference)
    }
}

#[async_trait]
impl Tool for SubagentTool {
    fn name(&self) -> &str {
        "subagent"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::Coordination
    }

    fn definition(&self, ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("subagent", description(ctx.subagents.as_deref()), include_str!("../../schemas/subagent.json"))
    }

    /// `tool.execute.before`: strip empty `model` / `sessionID`.
    fn prepare_input(&self, input: Value) -> Value {
        let Value::Object(mut map) = input else { return input };
        if map.get("model") == Some(&json!("")) {
            map.remove("model");
        }
        if map.get("sessionID") == Some(&json!("")) {
            map.remove("sessionID");
        }
        Value::Object(map)
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let host = &ctx.host;
        let team = host.team_session(&ctx.session_id).await.map_err(ToolError::new)?;
        match &team {
            Some(team) if team.root_session_id == ctx.session_id && team.role == "lead" => {
                if input.generation_id.as_deref() != Some(team.generation_id.as_str()) {
                    return Err(ToolError::new("TEAM_SPAWN_DENIED: pass the active generationID to admit the child before its first turn"));
                }
                host.team_tool_authorize(&ctx.session_id, "subagent", crate::host::TeamToolCapability::Coordination)
                    .await.map_err(|m| ToolError::new(format!("TEAM_TOOL_DENIED: {m}")))?;
                let members = host.team_members(&team.root_session_id, &team.generation_id, &ctx.session_id)
                    .await.map_err(|m| ToolError::new(format!("TEAM_SPAWN_DENIED: {m}")))?;
                if input.session_id.is_none()
                    && members.iter().filter(|member| member.role == "member").count() >= crate::host::TEAM_MAX_MEMBERS
                {
                    return Err(ToolError::new("TEAM_MEMBER_LIMIT: this generation already has 8 admitted workers"));
                }
            }
            Some(_) => return Err(ToolError::new("TEAM_SPAWN_DENIED: only the root Lead may spawn members into this generation")),
            None if input.generation_id.is_some() => {
                return Err(ToolError::new("TEAM_SPAWN_DENIED: generationID is stale or this Lead has no open generation"));
            }
            None => {
                host.team_tool_authorize(&ctx.session_id, "subagent", crate::host::TeamToolCapability::OpaqueWrite)
                    .await.map_err(|m| ToolError::new(format!("TEAM_TOOL_DENIED: {m}")))?;
            }
        }
        let parent = host
            .session_get(&ctx.session_id)
            .await
            .map_err(|m| ToolError::with_cause(format!("Parent session not found: {}", ctx.session_id), ErrorCause::Error(m)))?;
        let mut current = parent.clone();
        let mut depth = 0u64;
        while let Some(parent_id) = current.parent_id.clone() {
            depth += 1;
            current = host
                .session_get(&parent_id)
                .await
                .map_err(|m| ToolError::with_cause(format!("Parent session not found: {parent_id}"), ErrorCause::Error(m)))?;
        }
        let limit = ctx.config.subagent_depth.unwrap_or(1);
        if depth >= limit {
            return Err(ToolError::new(format!(
                "Subagent depth limit reached ({limit}). Increase \"experimental.subagent_depth\" to allow nested subagents."
            )));
        }
        let agent = host
            .agent_resolve(&input.agent)
            .await
            .map_err(|m| ToolError::with_cause(format!("Unknown agent: {}", input.agent), ErrorCause::Error(m)))?
            .ok_or_else(|| ToolError::new(format!("Unknown agent: {}", input.agent)))?;
        if agent.mode == "primary" {
            return Err(ToolError::new(format!("Agent {} cannot run as a subagent", input.agent)));
        }
        // Lineage authority: a child may spawn an agent only if **every** ancestor allows it. The flat
        // `assert` below is the enforcement at this position; this is the additional intersection, and a
        // host that cannot answer defers (`unwrap_or(true)`) rather than breaking a working spawn.
        if !host.subagent_spawn_allowed(&ctx.session_id, &agent.id).await.unwrap_or(true) {
            return Err(ToolError::new(format!(
                "Agent {} is not allowed by this session's lineage. A child cannot spawn an agent an ancestor denies.",
                agent.id
            )));
        }
        super::assert(&ctx, "subagent", vec![agent.id.clone()], Some(vec![agent.id.clone()]), None)
            .await
            .map_err(super::perm(format!("Subagent denied: {}", agent.id)))?;
        let existing = match &input.session_id {
            None => None,
            Some(id) => Some(
                host.session_get(id)
                    .await
                    .map_err(|m| ToolError::with_cause(format!("Subagent session not found: {id}"), ErrorCause::Error(m)))?,
            ),
        };
        if let Some(existing) = &existing {
            if existing.parent_id.as_deref() != Some(ctx.session_id.as_str()) {
                return Err(ToolError::new(format!("Session {} is not a child of the current session", existing.id)));
            }
            if let (Some(team), Some(generation_id)) = (&team, input.generation_id.as_deref()) {
                let members = host.team_members(&team.root_session_id, generation_id, &ctx.session_id)
                    .await.map_err(|m| ToolError::new(format!("TEAM_SPAWN_DENIED: {m}")))?;
                if !members.iter().any(|member| member.session_id == existing.id) {
                    return Err(ToolError::new("TEAM_SPAWN_DENIED: follow-up target is not an admitted member"));
                }
            }
        }
        // The ceiling counts running subagents across the caller's whole tree, and only when one is
        // configured: `experimental.subagent_max_active` unset means no ceiling at all. Only a new child
        // grows the count: a follow-up reuses a child already in it, so refusing it at the cap would
        // strand the team.
        if existing.is_none() {
            let active = tree_size(host.as_ref(), &ctx.session_id)
                .await
                .map_err(|m| ToolError::with_cause("Unable to count active subagents", ErrorCause::Error(m)))?;
            if let Some(limit) = ctx.config.subagent_max_active {
                if active >= limit {
                    return Err(ToolError::new(format!(
                        "Subagent limit reached ({active} active of {limit}). Wait for a child to finish, or raise \"experimental.subagent_max_active\"."
                    )));
                }
            }
            // A team is the expensive path: a second-or-later child of a task is only spawned when
            // the task profile says the work warrants helpers. A first child is never refused, and
            // the guard is off when `experimental.subagent_triage` is false. `forceTeam` is the
            // user's override and the only way past the guard; it must say why, and never raises
            // the ceiling above.
            if active > 0 && ctx.config.subagent_triage {
                if input.force_team.unwrap_or(false) {
                    let reason = input
                        .force_team_reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty())
                        .ok_or_else(|| {
                            ToolError::new(
                                "forceTeam needs a forceTeamReason: say why this task warrants helpers triage would refuse",
                            )
                        })?;
                    // Recorded: the log here and the child's brief below both carry it.
                    tracing::info!(session = %ctx.session_id, %reason, "subagent: forceTeam overrides triage");
                } else {
                    host.subagent_team_allowed(&ctx.session_id, active).await.map_err(ToolError::new)?;
                }
            }
        }
        // A new child's name is claimed here, before it exists: a taken name suffixes rather than fails.
        let name = match existing.is_none() {
            true => Some(claim_name(host.as_ref(), &ctx.session_id, &input).await?),
            // A follow-up keeps whatever name it was given; renaming it would break the handle the Lead holds.
            false => None,
        };
        let override_model = match &input.model {
            Some(m) => Some(self.resolve_model(&ctx, m).await?),
            None => None,
        };
        if let Some(existing) = &existing {
            let switched = existing.agent.as_deref() != Some(agent.id.as_str());
            let model = override_model.clone().or_else(|| if switched { agent.model.clone() } else { None });
            let fail = |m: String| ToolError::with_cause(format!("Failed to switch subagent session: {}", existing.id), ErrorCause::Error(m));
            if switched {
                host.session_switch_agent(&existing.id, &agent.id).await.map_err(fail)?;
            }
            if let Some(model) = model {
                host.session_switch_model(&existing.id, model).await.map_err(fail)?;
            }
        }
        // A child that is not draining yet must be admitted without waking: the job's resume owns the start, so the
        // period cannot run before its boundary is registered.
        let running = match &existing {
            Some(existing) => host.subagent_running(&existing.id).await,
            None => false,
        };
        // `context: "fork"` seeds a *new* child with this session's completed turns. A follow-up already holds its
        // own history, so it never re-seeds, whatever `context` says.
        let plan = plan(input.context.unwrap_or_default(), existing.is_some());
        let transcript = match plan {
            Plan::Fork => Some(
                host.session_transcript(&ctx.session_id)
                    .await
                    .map_err(|m| ToolError::with_cause("Failed to read the parent transcript", ErrorCause::Error(m)))?,
            ),
            Plan::Fresh | Plan::Seed | Plan::FollowUp => None,
        };
        let model = match &existing {
            Some(_) => None,
            None => override_model.clone().or_else(|| agent.model.clone()).or_else(|| parent.model.clone()),
        };
        let seed = match &transcript {
            Some(transcript) => Seed::Fork { transcript },
            None => Seed::Fresh,
        };
        // Phase D: resolve (and create on first claim) the task worktree before any session exists.
        // A failure here is fatal — never silently share the Lead's directory.
        let root = super::subagent_control::root_session(host.as_ref(), &ctx.session_id).await?;
        let placement = resolve_workspace(host.as_ref(), &ctx, &input, &root).await?;
        let task_note = placement.task.as_ref().map(|_| format!("\n\n{TEAM_BRIEF_LINE}"));
        let prompt_with_team = match task_note {
            Some(note) => format!("{}{}", input.prompt, note),
            None => input.prompt.clone(),
        };
        // A new child is told the cheaper models it may be staffed with. The ladder is a hint from the
        // host, never an override: a host that errors or offers nothing leaves the brief byte-for-byte
        // as it was, and a follow-up child already holds its own history and is not re-briefed.
        let ladder = match (&existing, &model) {
            (None, Some(m)) => host
                .subagent_ladder(&ctx.session_id, &format!("{}/{}", m.provider_id, m.id))
                .await
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let prompt_with_team = match ladder_note(&ladder) {
            Some(note) => format!("{prompt_with_team}{note}"),
            None => prompt_with_team,
        };
        // A forced team says why in the child's brief, so the override is recorded in the
        // conversation rather than only in the parent's log (HO-31).
        let prompt_with_team = match input.force_team_reason.as_deref().map(str::trim).filter(|reason| !reason.is_empty()) {
            Some(reason) if input.force_team.unwrap_or(false) => format!("{prompt_with_team}\n\n[team override: {reason}]"),
            _ => prompt_with_team,
        };
        let prompt_ref = prompt_with_team.as_str();
        let spawn_reservation = if existing.is_none() {
            Some(host.subagent_spawn_reserve(
                &ctx.session_id,
                ctx.config.subagent_max_active,
                input.generation_id.as_deref(),
            ).await.map_err(|m| ToolError::new(format!("SUBAGENT_SPAWN_DENIED: {m}")))?)
        } else {
            None
        };
        let dispatch = Dispatch {
            parent_session_id: &ctx.session_id,
            description: &input.description,
            agent: &input.agent,
            model,
            existing: existing.as_ref(),
            prompt: prompt_ref,
            resume: (!running).then_some(false),
            seed,
            spawn_reservation: spawn_reservation.as_ref(),
        };
        let child = if let Some(directory) = placement.directory.clone() {
            // A task child is created directly in its worktree. The backend seam still owns the
            // seed text; only the session-create call differs (`session_create_in` vs `session_create`).
            let text = super::subagent_backend::seed_text(&dispatch.seed, prompt_ref, dispatch.existing.is_some());
            let child = match host.session_create_in(&ctx.session_id, &input.description, &input.agent, dispatch.model.clone(), Some(directory.clone()))
                .await {
                    Ok(child) => child,
                    Err(error) => {
                        if let Some(reservation) = &spawn_reservation {
                            let _ = host.subagent_spawn_abort(reservation.clone(), None).await;
                        }
                        return Err(ToolError::with_cause(
                            format!("Unable to create the task child in {directory}"),
                            ErrorCause::Error(error),
                        ));
                    }
                };
            super::subagent_backend::start_reserved(&ctx, spawn_reservation.as_ref(), &child, &text, dispatch.resume).await?;
            child
        } else {
            let backend: &dyn Backend = match plan {
                Plan::Fork => &IN_PROCESS_FORK,
                Plan::Fresh | Plan::Seed | Plan::FollowUp => &IN_PROCESS,
            };
            backend.dispatch(&ctx, dispatch).await?
        };
        // Phase A′: the seed is a pointer, written once the child exists. A host that cannot write it
        // leaves the child fresh — a shorter context, never a failed spawn, because the child still
        // has its own brief. Nothing is copied, so the child's store holds only its own turns.
        if plan == Plan::Seed {
            if let Err(error) = host.session_set_seed(&child.id, &ctx.session_id).await {
                tracing::warn!(%error, child = %child.id, "could not record the subagent's seed pointer");
            }
        }
        // The name is stored, not merely returned: it is the handle a later control call addresses this child
        // by, and it rides on `session.created` as `metadata.agentName`. A metadata write that fails is not
        // worth aborting a spawn that already exists — the child works, it is only harder to address.
        if let Some(name) = &name {
            if let Err(error) = host.session_set_name(&child.id, name).await {
                tracing::warn!(%error, session = %child.id, name = %name, "could not record the subagent name");
            }
        }
        let recovery = JobRecovery::Subagent {
            parent_session_id: ctx.session_id.clone(),
            child_session_id: child.id.clone(),
            agent: agent.name.clone(),
            description: input.description.clone(),
            outstanding: None,
        };
        host.subagent_job_start(recovery).await.map_err(|m| ToolError::with_cause(format!("Failed to prompt subagent: {}", child.id), ErrorCause::Error(m)))?;
        let output = background_text(&child.id);
        Ok(ToolResult::text(output.clone())
            .with_output(json!({"sessionID": child.id, "status": "running", "output": output}))
            .with_metadata(meta(vec![("sessionID", json!(child.id)), ("status", json!("running"))])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{AgentSummary, PermissionError, PermissionRequest, SessionSummary, SubagentSpawnReservation};
    use crate::tool::SubagentSummary;
    use crate::tools::subagent_backend;
    use async_trait::async_trait;
    use rally_schema::Message;
    use std::sync::Arc;
    use rally_schema::message::{AssistantContent, CompactionReason, CompactionStatus, ToolState};
    use rally_schema::types::FinishReason;

    #[test]
    fn model_refs() {
        assert_eq!(parse_model("openai/gpt-5#high").unwrap(), ModelRef { id: "gpt-5".into(), provider_id: "openai".into(), variant: Some("high".into()) });
        assert_eq!(parse_model("a/b/c").unwrap().id, "b/c");
        assert!(parse_model("/x").is_none());
        assert!(parse_model("nope").is_none());
        assert!(parse_model("a/b#").is_none());
        assert!(parse_model("a/#v").is_none());
    }

    /// A provider prefix allows every model of that provider; anything else must match exactly; the
    /// `#variant` suffix never decides the match.
    #[test]
    fn model_allowed_rules() {
        let allowed = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // `"p/"` is the whole provider, with or without a variant.
        assert!(model_allowed("p/x", &allowed(&["p/"])));
        assert!(model_allowed("p/x#low", &allowed(&["p/"])));
        assert!(!model_allowed("q/x", &allowed(&["p/"])));
        // An exact entry allows that model only.
        assert!(model_allowed("p/x", &allowed(&["p/x"])));
        assert!(model_allowed("p/x#low", &allowed(&["p/x"])));
        assert!(!model_allowed("p/y", &allowed(&["p/x"])));
        // An exact entry never reaches across providers.
        assert!(!model_allowed("q/x", &allowed(&["p/x"])));
        assert!(!model_allowed("q/xaide", &allowed(&["q/x"])));
        // Several entries: any one match is enough.
        assert!(model_allowed("q/y", &allowed(&["p/", "q/y"])));
        // An empty list allows nothing; the caller is the one that skips the check.
        assert!(!model_allowed("p/x", &allowed(&[])));
    }

    #[test]
    fn hook_description() {
        let list = vec![
            SubagentSummary { id: "review".into(), description: Some("Reviews code".into()) },
            SubagentSummary { id: "explore".into(), description: None },
        ];
        let with_list = description(Some(&list));
        let without = description(None);
        let empty = description(Some(&[]));

        // The triage rule is unconditional: whether a team is warranted does not depend on the list.
        assert!(without.contains(PROMPT_TRIAGE.trim_end()), "{without}");
        assert!(empty.contains(PROMPT_TRIAGE.trim_end()), "{empty}");
        // The staffing rule only rides with a list: with nothing spawnable there is nothing to staff.
        assert!(!without.contains(PROMPT_STAFFING.trim_end()), "{without}");
        assert!(with_list.contains(PROMPT_STAFFING.trim_end()), "{with_list}");

        // The list is sorted, the reviewer rule stays, and staffing comes after the list it staffs.
        let listed = with_list.find("Available subagents:").expect("the list");
        let explored = with_list.find("- explore: This subagent should only be called when explicitly requested.").expect("explore");
        let reviewed = with_list.find("- review: Reviews code").expect("review");
        assert!(listed < explored && explored < reviewed, "{with_list}");
        assert!(with_list.contains(REVIEWER_RULE), "{with_list}");
        let staffing = with_list.find(PROMPT_STAFFING.trim_end()).expect("staffing");
        assert!(reviewed < staffing, "staffing must follow the list it staffs: {with_list}");

        // No paragraph is separated by more than one blank line, whichever assets are involved.
        for out in [&without, &empty, &with_list] {
            assert!(!out.contains("\n\n\n"), "double blank line in: {out}");
        }
        // With no list there is nothing to list, and the description is still not empty.
        assert!(!empty.contains("Available subagents:"), "{empty}");
        assert!(empty.starts_with(DESCRIPTION), "{empty}");
    }

    #[test]
    fn strips_empty_strings() {
        let out = SubagentTool.prepare_input(json!({"agent": "a", "model": "", "sessionID": ""}));
        assert_eq!(out, json!({"agent": "a"}));
    }

    /// The old prefix, verbatim, so `context: "fresh"` cannot drift from today's spawn.
    const FRESH: &str = "You are a subagent spawned by another session.\nDo the thing";

    fn user(text: &str) -> Message {
        Message::User {
            id: "msg_user".into(),
            metadata: None,
            time: rally_schema::message::Created::default(),
            text: text.into(),
            files: None,
            agents: None,
            skills: None,
        }
    }

    fn assistant(content: Vec<AssistantContent>, finish: Option<FinishReason>) -> Message {
        Message::Assistant(Box::new(rally_schema::message::Assistant {
            id: "msg_assistant".into(),
            metadata: None,
            time: Default::default(),
            agent: "build".into(),
            model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
            content,
            snapshot: None,
            finish,
            raw_finish: None,
            native: None,
            cost: None,
            tokens: None,
            error: None,
            retry: None,
        }))
    }

    fn text(text: &str) -> AssistantContent {
        AssistantContent::Text { text: text.into(), native: None }
    }

    fn tool(name: &str) -> AssistantContent {
        AssistantContent::Tool {
            id: "call_1".into(),
            name: name.into(),
            executed: Some(true),
            native: None,
            state: ToolState::Completed { input: Default::default(), content: Vec::new(), metadata: None },
            time: Default::default(),
        }
    }

    /// One completed turn: the user's ask, then a settled assistant reply.
    fn completed_turn() -> Vec<Message> {
        vec![
            user("Add rate limiting to /api/quote"),
            assistant(vec![text("I'll add a middleware.")], Some(FinishReason::Stop)),
        ]
    }

    #[test]
    fn fork_renders_transcript_and_task() {
        let transcript = subagent_backend::transcript(&completed_turn());
        let out = subagent_backend::fork_text(&transcript, "Write the middleware");
        assert!(out.starts_with("<parent-transcript>\n"), "{out}");
        assert!(out.contains("user: Add rate limiting to /api/quote"), "{out}");
        assert!(out.contains("assistant: I'll add a middleware."), "{out}");
        assert!(out.contains("</parent-transcript>"), "{out}");
        assert!(out.contains("You are a subagent. Continue from the transcript above and do the task below."), "{out}");
        assert!(out.ends_with("<task>Write the middleware</task>"), "{out}");
        // `render` is the same thing straight from messages.
        assert_eq!(subagent_backend::render(&completed_turn(), "Write the middleware"), out);
    }

    #[test]
    fn fresh_keeps_todays_prefix() {
        // `context` omitted and `context: "fresh"` both take the fresh path and produce the old string.
        assert_eq!(plan(Context::default(), false), Plan::Fresh);
        assert_eq!(plan(Context::Fresh, false), Plan::Fresh);
        // A′'s seed is a third plan, and a follow-up still overrides every one of them.
        assert_eq!(plan(Context::Seed, false), Plan::Seed);
        assert_eq!(plan(Context::Seed, true), Plan::FollowUp);
        assert_eq!(subagent_backend::seed_text(&Seed::Fresh, "Do the thing", false), FRESH);
        assert_eq!(subagent_backend::fresh("Do the thing"), FRESH);
        // No transcript is read at all, so an empty one is the same string.
        assert_eq!(subagent_backend::fork_text("", "Do the thing"), FRESH);
        assert_eq!(subagent_backend::fork_text("  \n ", "Do the thing"), FRESH);
    }

    #[test]
    fn empty_transcript_falls_back_to_fresh() {
        // No completed turns: no empty `<parent-transcript></parent-transcript>` block.
        assert_eq!(subagent_backend::render(&[], "Do the thing"), FRESH);
        // An in-flight turn alone is not a completed turn either.
        let in_flight = vec![user("Add rate limiting"), assistant(vec![tool("read")], Some(FinishReason::ToolCalls))];
        assert_eq!(subagent_backend::render(&in_flight, "Do the thing"), FRESH);
    }

    #[test]
    fn transcript_keeps_only_assistant_text() {
        let messages = vec![
            user("Add rate limiting"),
            assistant(
                vec![
                    AssistantContent::Reasoning { text: "secret chain of thought".into(), native: None, time: None },
                    text("I'll add a middleware."),
                    tool("read"),
                    text("Done."),
                ],
                Some(FinishReason::Stop),
            ),
        ];
        let out = subagent_backend::transcript(&messages);
        assert_eq!(out, "user: Add rate limiting\n\nassistant: I'll add a middleware.\nDone.");
        assert!(!out.contains("secret chain of thought"));
        assert!(!out.contains("read"));
    }

    #[test]
    fn transcript_drops_the_in_flight_turn() {
        let mut messages = completed_turn();
        // The parent's current turn: its user message, a tool step, and a partial assistant.
        messages.push(user("now also cover /api/search"));
        messages.push(assistant(vec![tool("grep")], Some(FinishReason::ToolCalls)));
        messages.push(assistant(vec![text("half a sent")], None));
        let out = subagent_backend::transcript(&messages);
        assert_eq!(out, "user: Add rate limiting to /api/quote\n\nassistant: I'll add a middleware.");
        assert!(!out.contains("/api/search"));
        assert!(!out.contains("half a sent"));
    }

    #[test]
    fn follow_up_never_reseeds() {
        // Whatever `context` says, an existing child keeps its own history.
        assert_eq!(plan(Context::Fork, true), Plan::FollowUp);
        assert_eq!(plan(Context::Fresh, true), Plan::FollowUp);
        // And the seed renderer agrees: a follow-up gets the prompt as written.
        assert_eq!(subagent_backend::seed_text(&Seed::Fork { transcript: "user: hi" }, "Do the thing", true), "Do the thing");
        assert_eq!(subagent_backend::seed_text(&Seed::Fresh, "Do the thing", true), "Do the thing");
    }

    #[test]
    fn transcript_renders_a_compaction_checkpoint() {
        let checkpoint = Message::Compaction(Box::new(rally_schema::message::Compaction {
            id: "msg_compaction".into(),
            metadata: None,
            time: Default::default(),
            status: CompactionStatus::Completed {
                reason: CompactionReason::Auto,
                model: None,
                native: None,
                summary: "The parent explored the quote endpoint.".into(),
                cost: None,
                tokens: None,
            },
        }));
        // A loaded window that starts at a checkpoint keeps what the parent compacted away.
        let mut messages = vec![checkpoint];
        messages.extend(completed_turn());
        let out = subagent_backend::transcript(&messages);
        assert!(out.starts_with("user: [Summary of earlier conversation] The parent explored the quote endpoint."), "{out}");
        assert!(out.contains("user: Add rate limiting to /api/quote"), "{out}");
        // And a parent still in its first turn keeps only the checkpoint, not the in-flight turn.
        let first_turn = vec![
            Message::Compaction(Box::new(rally_schema::message::Compaction {
                id: "msg_compaction".into(),
                metadata: None,
                time: Default::default(),
                status: CompactionStatus::Completed {
                    reason: CompactionReason::Auto,
                    model: None,
                    native: None,
                    summary: "Earlier work.".into(),
                    cost: None,
                    tokens: None,
                },
            })),
            user("now do the next thing"),
        ];
        let out = subagent_backend::transcript(&first_turn);
        assert_eq!(out, "user: [Summary of earlier conversation] Earlier work.");
    }

    #[test]
    fn native_compaction_still_renders_its_summary() {
        // A native compaction replays `native.messages` for the parent (`lower.rs`), but the seed becomes the
        // child's first *user message text*, so a provider-signed window cannot be injected. This pins the
        // deliberate fidelity gap: the summary is what the child sees.
        let mut native = rally_schema::Metadata::new();
        native.insert("messages".into(), json!([{"role": "user", "content": "verbatim window"}]));
        let checkpoint = Message::Compaction(Box::new(rally_schema::message::Compaction {
            id: "msg_compaction".into(),
            metadata: None,
            time: Default::default(),
            status: CompactionStatus::Completed {
                reason: CompactionReason::Auto,
                model: None,
                native: Some(native),
                summary: "The parent explored the quote endpoint.".into(),
                cost: None,
                tokens: None,
            },
        }));
        let out = subagent_backend::transcript(&[checkpoint]);
        assert_eq!(out, "user: [Summary of earlier conversation] The parent explored the quote endpoint.");
    }

    #[test]
    fn context_parses_from_input() {
        let parse = |value: Value| -> Context {
            let input: Input = decode(value).unwrap();
            input.context.unwrap_or_default()
        };
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p"})), Context::Fresh);
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p", "context": "fresh"})), Context::Fresh);
        assert_eq!(parse(json!({"agent": "a", "description": "d", "prompt": "p", "context": "fork"})), Context::Fork);
        assert!(decode::<Input>(json!({"agent": "a", "description": "d", "prompt": "p", "context": "nope"})).is_err());
    }

    #[test]
    fn schema_declares_context() {
        let (input, _) = crate::tool::schema_json(include_str!("../../schemas/subagent.json"));
        let context = &input["properties"]["context"];
        assert_eq!(context["enum"], json!(["fresh", "fork", "seed"]));
        assert_eq!(context["default"], json!("fresh"));
        // Optional: adding it must not change the required set.
        assert_eq!(input["required"], json!(["agent", "description", "prompt"]));
    }

    #[test]
    fn schema_declares_name() {
        let (input, _) = crate::tool::schema_json(include_str!("../../schemas/subagent.json"));
        assert_eq!(input["properties"]["name"]["type"], json!("string"));
        assert_eq!(input["properties"]["name"]["pattern"], json!("^[a-z][a-z0-9_-]{0,31}$"));
        assert_eq!(input["required"], json!(["agent", "description", "prompt"]), "`name` stays optional");
    }

    #[test]
    fn names_match_the_pattern() {
        for ok in ["a", "review", "review-2", "a_b", "a1", "x-9_y"] {
            assert!(valid_name(ok), "{ok} should be valid");
        }
        let too_long = "a".repeat(33);
        for bad in ["Review", "2review", "-x", too_long.as_str(), "has space", "", "_x", "a.b"] {
            assert!(!valid_name(bad), "{bad:?} should be invalid");
        }
        // 32 is the longest accepted.
        assert!(valid_name(&"a".repeat(32)));
        assert!(!valid_name(&"a".repeat(33)));
    }

    #[test]
    fn names_slugify_the_description() {
        assert_eq!(slug("Do the thing"), "do-the-thing");
        assert_eq!(slug("a -- b"), "a-b", "a run of separators collapses to one dash");
        assert_eq!(slug("  trim me  "), "trim-me", "leading and trailing separators are trimmed");
        assert_eq!(slug("Fix /api/quote: rate limiting"), "fix-api-quote-rate-limiting");
        // A description that does not start with a letter is prefixed, then fitted.
        assert_eq!(slug("2 things"), "agent-2-things");
        assert_eq!(slug("2".repeat(40).as_str()).len(), 32);
        assert!(valid_name(&slug("2".repeat(40).as_str())), "the prefixed result is still valid");
        assert_eq!(slug("!!!"), "agent");
        assert_eq!(slug(""), "agent");
        // Truncation never leaves a trailing dash that the pattern would reject (it would not), and
        // never exceeds 32 characters.
        assert_eq!(slug(&"word ".repeat(20)).len(), 32);
        assert!(valid_name(&slug(&"word ".repeat(20))));
    }

    #[test]
    fn names_suffix_on_collision() {
        let taken = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(unique_name("a", &taken(&[])).as_deref(), Some("a"));
        assert_eq!(unique_name("a", &taken(&["a"])).as_deref(), Some("a-2"));
        assert_eq!(unique_name("a", &taken(&["a", "a-2"])).as_deref(), Some("a-3"));
        // The suffix is fitted: the stem is shortened so the name stays within 32 characters.
        let long = "a".repeat(32);
        let suffixed = unique_name(&long, &taken(&[long.as_str()])).unwrap();
        assert_eq!(suffixed.len(), 32);
        assert!(suffixed.ends_with("-2"));
        assert!(valid_name(&suffixed));
        // Every suffix taken → None, not a panic and not an invalid name.
        let all: Vec<String> = std::iter::once("a".to_string())
            .chain((2..=99).map(|n| format!("a-{n}")))
            .collect();
        assert_eq!(unique_name("a", &all), None);
    }

    /// The smallest host a spawn needs, plus the one thing these tests observe: every
    /// `subagent_team_allowed` call, as `(session_id, active)`.
    #[derive(Default)]
    struct GuardHost {
        children: std::sync::Mutex<Vec<SessionSummary>>,
        running: std::sync::Mutex<std::collections::HashSet<String>>,
        guard_calls: std::sync::Mutex<Vec<(String, u64)>>,
        /// When set, the guard refuses with this string (the `TEAM_NOT_JUSTIFIED: …` the host returns).
        refuse: Option<String>,
        created: std::sync::Mutex<usize>,
        /// The chat models `models_available` answers with (none unless a test sets one).
        models: Vec<crate::host::ModelSummary>,
        /// The rung lines `subagent_ladder` offers (empty: the default host answer).
        ladder: Vec<String>,
        /// When set, `subagent_ladder` fails with this string.
        ladder_err: Option<String>,
        /// Every prompt `session_prompt` received, in order.
        prompts: std::sync::Mutex<Vec<String>>,
        /// Reservation lifecycle, in order.
        lifecycle: std::sync::Mutex<Vec<String>>,
        /// When set, initial prompt submission fails to exercise reservation abort.
        prompt_error: Option<String>,
        /// `(child, parent)` of every `session_set_seed` call (Phase A′).
        seeds: std::sync::Mutex<Vec<(String, String)>>,
        /// When set, `session_set_seed` fails, so the "a pointer is best effort" path is exercised.
        seeds_fail: bool,
    }

    fn session(id: &str) -> Result<SessionSummary, String> {
        let parent_id = match id {
            "ses_test" => None,
            "ses_child" => Some("ses_test".to_string()),
            other => return Err(format!("session not found: {other}")),
        };
        Ok(SessionSummary {
            id: id.to_string(),
            parent_id,
            agent: Some("build".into()),
            model: None,
            name: None,
            directory: "/mock".into(),
        })
    }

    #[async_trait]
    impl ToolHost for GuardHost {
        async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
            Ok(())
        }

        async fn session_get(&self, session_id: &str) -> Result<SessionSummary, String> {
            session(session_id)
        }

        async fn session_children(&self, session_id: &str) -> Result<Vec<SessionSummary>, String> {
            Ok(if session_id == "ses_test" { self.children.lock().unwrap().clone() } else { Vec::new() })
        }

        async fn subagent_running(&self, session_id: &str) -> bool {
            self.running.lock().unwrap().contains(session_id)
        }

        async fn session_create(
            &self,
            _parent_id: &str,
            _title: &str,
            _agent: &str,
            _model: Option<ModelRef>,
        ) -> Result<SessionSummary, String> {
            *self.created.lock().unwrap() += 1;
            session("ses_child")
        }

        async fn subagent_spawn_reserve(
            &self,
            _parent_session_id: &str,
            _max_active: Option<u64>,
            generation_id: Option<&str>,
        ) -> Result<SubagentSpawnReservation, String> {
            self.lifecycle.lock().unwrap().push("reserve".into());
            Ok(SubagentSpawnReservation { id: "guard-reservation".into(), generation_id: generation_id.map(str::to_string) })
        }

        async fn subagent_spawn_admit(
            &self,
            _reservation: &SubagentSpawnReservation,
            _child_session_id: &str,
        ) -> Result<Option<crate::host::TeamMember>, String> {
            self.lifecycle.lock().unwrap().push("admit".into());
            Ok(None)
        }

        async fn subagent_spawn_finish(
            &self,
            _reservation: SubagentSpawnReservation,
            _child_session_id: &str,
        ) -> Result<(), String> {
            self.lifecycle.lock().unwrap().push("finish".into());
            Ok(())
        }

        async fn subagent_spawn_abort(
            &self,
            _reservation: SubagentSpawnReservation,
            _unstarted_child_session_id: Option<&str>,
        ) -> Result<(), String> {
            self.lifecycle.lock().unwrap().push(format!("abort:{}", _unstarted_child_session_id.unwrap_or("none")));
            Ok(())
        }

        async fn session_prompt(&self, _session_id: &str, text: &str, _resume: Option<bool>) -> Result<(), String> {
            self.prompts.lock().unwrap().push(text.to_string());
            self.lifecycle.lock().unwrap().push("prompt".into());
            match &self.prompt_error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        }

        async fn session_set_seed(&self, session_id: &str, parent_id: &str) -> Result<(), String> {
            if self.seeds_fail {
                return Err("no kv".into());
            }
            self.seeds.lock().unwrap().push((session_id.to_string(), parent_id.to_string()));
            Ok(())
        }

        async fn agent_resolve(&self, name: &str) -> Result<Option<AgentSummary>, String> {
            Ok(Some(AgentSummary {
                id: name.to_string(),
                name: name.to_string(),
                mode: "subagent".into(),
                hidden: false,
                description: None,
                model: None,
            }))
        }

        async fn subagent_team_allowed(&self, session_id: &str, active: u64) -> Result<(), String> {
            self.guard_calls.lock().unwrap().push((session_id.to_string(), active));
            match &self.refuse {
                Some(message) => Err(message.clone()),
                None => Ok(()),
            }
        }

        async fn models_available(&self) -> Result<Vec<crate::host::ModelSummary>, String> {
            Ok(self.models.clone())
        }

        async fn subagent_ladder(&self, _session_id: &str, _model: &str) -> Result<Vec<String>, String> {
            match &self.ladder_err {
                Some(message) => Err(message.clone()),
                None => Ok(self.ladder.clone()),
            }
        }
    }

    fn guard_context(dir: &std::path::Path, host: Arc<GuardHost>) -> ToolContext {
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global.bin = dir.join(".bin");
        global.home = dir.join(".home");
        ToolContext {
            session_id: "ses_test".into(),
            message_id: "msg_test".into(),
            call_id: "call_1".into(),
            agent: "build".into(),
            directory: dir.to_path_buf(),
            worktree: dir.to_path_buf(),
            project_id: "prj".into(),
            workspace_id: None,
            global: Arc::new(global),
            cancel: tokio_util::sync::CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: Arc::new(crate::tool::ToolConfig::default()),
            host,
        }
    }

    fn spawn_input() -> Value {
        json!({"agent": "general", "description": "do a thing", "prompt": "the task"})
    }

    /// The same spawn naming a model, so a new child has a resolved model to price a ladder against.
    fn spawn_input_with_model() -> Value {
        json!({"agent": "general", "description": "do a thing", "prompt": "the task", "model": "p/x"})
    }

    #[tokio::test]
    async fn reserved_spawn_admits_before_prompt_and_releases_after_prompt_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost::default());
        SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await.unwrap();
        assert_eq!(
            host.lifecycle.lock().unwrap().iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["reserve", "admit", "prompt", "finish"],
            "the slot remains reserved through admission and the first prompt"
        );
    }

    #[tokio::test]
    async fn failed_initial_prompt_aborts_the_unstarted_reserved_member() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            prompt_error: Some("inbox unavailable".into()),
            ..Default::default()
        });
        let error = SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await.unwrap_err();
        assert!(error.message.contains("Failed to prompt subagent"));
        assert_eq!(
            host.lifecycle.lock().unwrap().iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["reserve", "admit", "prompt", "abort:ses_child"],
            "prompt failure releases the slot and retires the unstarted child"
        );
    }

    /// A first child is delegation, never a team: the guard is not consulted at all.
    #[tokio::test]
    async fn first_child_never_asks_the_team_guard() {
        let dir = tempfile::tempdir().unwrap();
        // A host that would refuse a team if it were asked.
        let host = Arc::new(GuardHost { refuse: Some("TEAM_NOT_JUSTIFIED: solo work".into()), ..Default::default() });
        let out = SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await;
        assert!(out.is_ok(), "a first child is never refused: {:?}", out.err().map(|e| e.message));
        assert!(host.guard_calls.lock().unwrap().is_empty(), "the guard is not called with no live children");
        assert_eq!(*host.created.lock().unwrap(), 1, "the first child is created");
    }

    /// A second-or-later child is a team: the guard is asked with the live count, and its refusal is the
    /// tool's error, verbatim, so the model reads `TEAM_NOT_JUSTIFIED: <reason>`.
    #[tokio::test]
    async fn second_child_asks_the_guard_and_surfaces_its_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            refuse: Some("TEAM_NOT_JUSTIFIED: a single-file edit is solo work".into()),
            ..Default::default()
        });
        let err = SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await.unwrap_err();
        assert_eq!(err.message, "TEAM_NOT_JUSTIFIED: a single-file edit is solo work");
        assert_eq!(*host.guard_calls.lock().unwrap(), vec![("ses_test".to_string(), 1)], "the guard sees the live count");
        assert_eq!(*host.created.lock().unwrap(), 0, "a refused team spawns nothing");
    }

    /// The guard allowing a team lets the second child through.
    #[tokio::test]
    async fn second_child_spawns_when_the_guard_allows_it() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            ..Default::default()
        });
        SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await.unwrap();
        assert_eq!(*host.guard_calls.lock().unwrap(), vec![("ses_test".to_string(), 1)]);
        assert_eq!(*host.created.lock().unwrap(), 1);
    }

    /// `experimental.subagent_triage: false` turns the guard off: a second child spawns without asking.
    #[tokio::test]
    async fn triage_off_disables_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            refuse: Some("TEAM_NOT_JUSTIFIED: solo work".into()),
            ..Default::default()
        });
        let mut ctx = guard_context(dir.path(), host.clone());
        ctx.config = Arc::new(crate::tool::ToolConfig { subagent_triage: false, ..Default::default() });
        SubagentTool.execute(spawn_input(), ctx).await.unwrap();
        assert!(host.guard_calls.lock().unwrap().is_empty(), "the guard is off, so it is never asked");
        assert_eq!(*host.created.lock().unwrap(), 1);
    }

    /// `forceTeam` is the user's override: a task the guard would refuse is spawned when the caller sets
    /// it, and the guard is not asked at all.
    #[tokio::test]
    async fn a_forced_team_skips_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            refuse: Some("TEAM_NOT_JUSTIFIED: small task".into()),
            ..Default::default()
        });
        let ctx = guard_context(dir.path(), host.clone());
        // Without the override the same call is refused.
        let err = SubagentTool.execute(spawn_input(), ctx).await.unwrap_err();
        assert_eq!(err.message, "TEAM_NOT_JUSTIFIED: small task");
        assert_eq!(*host.created.lock().unwrap(), 0);
        assert_eq!(*host.guard_calls.lock().unwrap(), vec![("ses_test".to_string(), 1)], "the guard is asked");
        // With it, the guard is skipped and the child is created. The override must say why, and
        // the reason is recorded in the child's brief.
        host.guard_calls.lock().unwrap().clear();
        let mut input = spawn_input();
        input["forceTeam"] = json!(true);
        input["forceTeamReason"] = json!("the user asked for a team");
        SubagentTool.execute(input, guard_context(dir.path(), host.clone())).await.unwrap();
        assert!(host.guard_calls.lock().unwrap().is_empty(), "a forced team never asks the guard");
        assert_eq!(*host.created.lock().unwrap(), 1, "a forced team creates the child");
        let prompts = host.prompts.lock().unwrap().clone();
        assert!(prompts.iter().any(|p| p.contains("[team override: the user asked for a team]")), "{prompts:?}");
    }

    /// `forceTeam` must say why: without a reason the override is refused and nothing is created.
    #[tokio::test]
    async fn a_forced_team_requires_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            refuse: Some("TEAM_NOT_JUSTIFIED: small task".into()),
            ..Default::default()
        });
        let mut input = spawn_input();
        input["forceTeam"] = json!(true);
        let err = SubagentTool.execute(input, guard_context(dir.path(), host.clone())).await.unwrap_err();
        assert!(err.message.contains("forceTeamReason"), "error: {}", err.message);
        assert_eq!(*host.created.lock().unwrap(), 0, "no child without a reason");
        assert!(host.guard_calls.lock().unwrap().is_empty(), "the guard is not asked either");
    }

    /// `forceTeam` is not a way past the ceiling: the live-session cap is checked first and still refuses.
    #[tokio::test]
    async fn force_team_does_not_bypass_the_ceiling() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(vec![session("ses_child").unwrap()]),
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            ..Default::default()
        });
        let mut ctx = guard_context(dir.path(), host.clone());
        ctx.config = Arc::new(crate::tool::ToolConfig { subagent_max_active: Some(1), ..Default::default() });
        let mut input = spawn_input();
        input["forceTeam"] = json!(true);
        let err = SubagentTool.execute(input, ctx).await.unwrap_err();
        assert_eq!(
            err.message,
            "Subagent limit reached (1 active of 1). Wait for a child to finish, or raise \"experimental.subagent_max_active\"."
        );
        assert_eq!(*host.created.lock().unwrap(), 0, "a capped spawn creates nothing");
        assert!(host.guard_calls.lock().unwrap().is_empty(), "the ceiling refuses before the guard is asked");
    }

    #[tokio::test]
    async fn historical_children_do_not_consume_active_slots() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(
                (0..53)
                    .map(|i| SessionSummary {
                        id: format!("ses_history_{i}"),
                        parent_id: Some("ses_test".into()),
                        agent: Some("general".into()),
                        model: None,
                        name: None,
                        directory: "/mock".into(),
                    })
                    .collect(),
            ),
            ..Default::default()
        });
        let mut ctx = guard_context(dir.path(), host.clone());
        ctx.config = Arc::new(crate::tool::ToolConfig { subagent_max_active: Some(24), ..Default::default() });

        SubagentTool.execute(spawn_input(), ctx.clone()).await.unwrap();
        SubagentTool.execute(spawn_input(), ctx).await.unwrap();

        assert_eq!(*host.created.lock().unwrap(), 2);
        assert!(host.guard_calls.lock().unwrap().is_empty(), "idle historical children are not active teammates");
    }

    #[tokio::test]
    async fn no_configured_ceiling_allows_more_than_eight_running_children() {
        let dir = tempfile::tempdir().unwrap();
        let mut children = Vec::new();
        let mut running = std::collections::HashSet::new();
        for index in 0..9 {
            let id = format!("ses_running_{index}");
            children.push(SessionSummary {
                id: id.clone(),
                parent_id: Some("ses_test".into()),
                agent: Some("general".into()),
                model: None,
                name: None,
                directory: "/mock".into(),
            });
            running.insert(id);
        }
        let host = Arc::new(GuardHost {
            children: std::sync::Mutex::new(children),
            running: std::sync::Mutex::new(running),
            ..Default::default()
        });
        // `ToolConfig::default()` leaves `subagent_max_active` unset: no ceiling.
        SubagentTool.execute(spawn_input(), guard_context(dir.path(), host.clone())).await.unwrap();

        assert_eq!(*host.created.lock().unwrap(), 1, "nine running children do not refuse a spawn with no ceiling");
        assert_eq!(
            *host.guard_calls.lock().unwrap(),
            vec![("ses_test".to_string(), 9)],
            "the triage guard still sees the running count (it is not the ceiling)"
        );
    }

    #[tokio::test]
    async fn follow_up_to_running_child_is_allowed_at_the_active_cap() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            running: std::sync::Mutex::new(std::collections::HashSet::from(["ses_child".into()])),
            ..Default::default()
        });
        let mut ctx = guard_context(dir.path(), host.clone());
        ctx.config = Arc::new(crate::tool::ToolConfig { subagent_max_active: Some(1), ..Default::default() });
        let mut input = spawn_input();
        input["agent"] = json!("build");
        input["sessionID"] = json!("ses_child");

        SubagentTool.execute(input, ctx).await.unwrap();

        assert_eq!(*host.created.lock().unwrap(), 0, "follow-up reuses the existing session");
        assert_eq!(*host.lifecycle.lock().unwrap(), vec!["prompt"], "follow-ups do not reserve another slot");
    }

    /// A first child is delegation, never a team: `forceTeam` changes nothing and the guard stays unasked.
    #[tokio::test]
    async fn force_team_is_ignored_for_a_first_child() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost { refuse: Some("TEAM_NOT_JUSTIFIED: solo work".into()), ..Default::default() });
        let mut input = spawn_input();
        input["forceTeam"] = json!(true);
        SubagentTool.execute(input, guard_context(dir.path(), host.clone())).await.unwrap();
        assert!(host.guard_calls.lock().unwrap().is_empty(), "the guard is not called with no live children");
        assert_eq!(*host.created.lock().unwrap(), 1);
    }

    fn chat_model(provider_id: &str, id: &str) -> crate::host::ModelSummary {
        crate::host::ModelSummary {
            provider_id: provider_id.into(),
            id: id.into(),
            name: id.into(),
            family: None,
            released: 0.0,
            variants: vec![],
            cost: json!([]),
            status: "active".into(),
            input: vec![],
        }
    }

    /// The host with one chat model `p/x`, so a spawn naming it gets past model resolution.
    fn allowlist_host() -> Arc<GuardHost> {
        Arc::new(GuardHost { models: vec![chat_model("p", "x")], ..Default::default() })
    }

    /// A model outside `experimental.subagent_models` is refused by name, before anything is created, and
    /// `resolve_model` is the one that refuses it.
    #[tokio::test]
    async fn subagent_models_refuses_a_model_outside_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let host = allowlist_host();
        let mut ctx = guard_context(dir.path(), host.clone());
        ctx.config = Arc::new(crate::tool::ToolConfig {
            subagent_models: Some(vec!["other/".into()]),
            ..Default::default()
        });
        // `resolve_model` itself.
        let err = SubagentTool.resolve_model(&ctx, "p/x").await.unwrap_err();
        assert!(
            err.message.starts_with("MODEL_ROUTE_NOT_ALLOWED:"),
            "the error is the allowlist's: {}",
            err.message
        );
        assert_eq!(err.message, "MODEL_ROUTE_NOT_ALLOWED: \"p/x\" is not in experimental.subagent_models. Allowed: other/.");
        // And through a spawn, which creates nothing.
        let mut input = spawn_input();
        input["model"] = json!("p/x");
        let err = SubagentTool.execute(input, ctx).await.unwrap_err();
        assert!(err.message.starts_with("MODEL_ROUTE_NOT_ALLOWED:"), "{}", err.message);
        assert_eq!(*host.created.lock().unwrap(), 0, "a refused model spawns nothing");
    }

    /// A model inside the list resolves as before: an exact entry and a provider prefix both pass.
    #[tokio::test]
    async fn subagent_models_allows_a_model_inside_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = guard_context(dir.path(), allowlist_host());
        for allowed in [vec!["p/x".to_string()], vec!["other/".to_string(), "p/".to_string()]] {
            ctx.config = Arc::new(crate::tool::ToolConfig { subagent_models: Some(allowed), ..Default::default() });
            let resolved = SubagentTool.resolve_model(&ctx, "p/x").await.unwrap();
            assert_eq!(resolved.provider_id, "p");
            assert_eq!(resolved.id, "x");
        }
    }

    /// No bound (or an empty one) leaves `resolve_model` exactly as it was.
    #[tokio::test]
    async fn subagent_models_unset_or_empty_allows_any_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = guard_context(dir.path(), allowlist_host());
        for allowed in [None, Some(Vec::new())] {
            ctx.config = Arc::new(crate::tool::ToolConfig { subagent_models: allowed, ..Default::default() });
            assert_eq!(SubagentTool.resolve_model(&ctx, "p/x").await.unwrap().id, "x");
        }
    }

    fn ladder_lines() -> Vec<String> {
        vec![
            "p/small — $0.5/2 per M tok — lookup".to_string(),
            "p/mid — $3/12 per M tok — bounded".to_string(),
        ]
    }

    /// A host that offers a ladder puts it in a new child's first prompt, after the team line.
    #[tokio::test]
    async fn a_new_child_is_briefed_with_the_model_ladder() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost { ladder: ladder_lines(), models: vec![chat_model("p", "x")], ..Default::default() });
        SubagentTool.execute(spawn_input_with_model(), guard_context(dir.path(), host.clone())).await.unwrap();
        let prompts = host.prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 1, "a new child receives exactly one prompt");
        let prompt = &prompts[0];
        assert!(prompt.contains("Legal cheaper models for a helper"), "{prompt}");
        for line in ladder_lines() {
            assert!(prompt.contains(&format!("\n- {line}")), "missing rung {line}: {prompt}");
        }
        assert!(prompt.ends_with(&format!("- {}", ladder_lines()[1])), "the ladder closes the brief: {prompt}");
    }

    /// The default host answer offers nothing, so the brief is exactly what it was before the ladder.
    #[tokio::test]
    async fn an_empty_ladder_leaves_the_brief_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost { models: vec![chat_model("p", "x")], ..Default::default() });
        SubagentTool.execute(spawn_input_with_model(), guard_context(dir.path(), host.clone())).await.unwrap();
        let prompts = host.prompts.lock().unwrap().clone();
        assert_eq!(prompts, vec![subagent_backend::fresh("the task")], "today's brief, byte for byte");
        assert!(!prompts[0].contains("Legal cheaper models"), "{}", prompts[0]);
    }

    /// The ladder is a hint: a host that cannot compute one still spawns the child.
    #[tokio::test]
    async fn a_failing_ladder_never_blocks_a_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost {
            ladder_err: Some("catalog unavailable".into()),
            models: vec![chat_model("p", "x")],
            ..Default::default()
        });
        let out = SubagentTool.execute(spawn_input_with_model(), guard_context(dir.path(), host.clone())).await;
        assert!(out.is_ok(), "the hint never fails a spawn: {:?}", out.err().map(|e| e.message));
        assert_eq!(*host.created.lock().unwrap(), 1);
        let prompts = host.prompts.lock().unwrap().clone();
        assert_eq!(prompts, vec![subagent_backend::fresh("the task")]);
    }

    /// The block itself: nothing for an empty ladder, one bullet per rung otherwise.
    #[test]
    fn ladder_note_renders_one_bullet_per_rung() {
        assert_eq!(ladder_note(&[]), None);
        let note = ladder_note(&ladder_lines()).unwrap();
        assert!(note.starts_with("\n\n"), "{note}");
        assert!(note.contains(LADDER_BRIEF_INTRO), "{note}");
        assert_eq!(
            note,
            format!(
                "\n\n{LADDER_BRIEF_INTRO}\n- p/small — $0.5/2 per M tok — lookup\n- p/mid — $3/12 per M tok — bounded"
            )
        );
    }

    /// The task profile (HO-31) is a separate block from the model ladder: it leads, and a
    /// profile-only list does not claim to be a list of models.
    #[test]
    fn ladder_note_separates_the_profile_from_the_rungs() {
        let lines = vec![
            "task profile: team (files 2, ambiguity 0)".to_string(),
            "triage: solo task; a team is not justified".to_string(),
            "p/small — $0.5/2 per M tok — lookup".to_string(),
        ];
        let note = ladder_note(&lines).unwrap();
        let profile = note.find("Staffing read of this task").expect("profile block");
        let intro = note.find(LADDER_BRIEF_INTRO).expect("ladder block");
        assert!(profile < intro, "{note}");
        assert!(note.contains("- task profile: team (files 2, ambiguity 0)"), "{note}");
        assert!(note.contains("- p/small"), "{note}");
        // Only profile lines: no model ladder intro.
        let note = ladder_note(&["triage: solo task".to_string()]).unwrap();
        assert!(!note.contains(LADDER_BRIEF_INTRO), "{note}");
        assert!(note.contains("Staffing read of this task") && note.contains("triage: solo task"), "{note}");
    }

    /// A′: `context: "seed"` writes a pointer and never reads the transcript, so a large parent
    /// costs one metadata row instead of a second copy of its turns.
    #[tokio::test]
    async fn a_seeded_child_records_a_pointer_and_copies_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost::default());
        let input = json!({"agent": "general", "description": "do a thing", "prompt": "the task", "context": "seed"});
        SubagentTool.execute(input, guard_context(dir.path(), host.clone())).await.unwrap();

        assert_eq!(host.seeds.lock().unwrap().clone(), vec![("ses_child".to_string(), "ses_test".to_string())]);
        let prompts = host.prompts.lock().unwrap().clone();
        assert_eq!(prompts, vec![subagent_backend::fresh("the task")], "the child's first message is just its brief");
    }

    /// The pointer is best effort: a host that cannot store it leaves a working, fresh child rather
    /// than failing a spawn that already exists.
    #[tokio::test]
    async fn a_seed_pointer_that_cannot_be_written_still_spawns() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(GuardHost { seeds_fail: true, ..Default::default() });
        let input = json!({"agent": "general", "description": "do a thing", "prompt": "the task", "context": "seed"});
        let out = SubagentTool.execute(input, guard_context(dir.path(), host.clone())).await;
        assert!(out.is_ok(), "{:?}", out.err().map(|e| e.message));
        assert_eq!(*host.created.lock().unwrap(), 1);
    }

    /// The temporary index must be unique per call, including calls that start in the same
    /// millisecond from different threads.
    ///
    /// This is the bug it guards: the path used to be `pid + now_ms`. Every commit in one process
    /// shares the pid, so two plans committed in the same millisecond asked for the same file; git's
    /// `<index>.lock` made the loser fail with `Unable to create ...: File exists`, its commit never
    /// landed, and `write_team_file` only logged that. A task branch then carried one commit instead
    /// of two and the plan commit was silently absent.
    ///
    /// Written against the path function rather than through two real commits on purpose: the
    /// interleaving that trips the old code is a same-millisecond collision, which a barrier placed
    /// before the whole spawn step does not reproduce (the threads drift by milliseconds doing file
    /// I/O first). Calling the function directly makes the property under test explicit and the
    /// result deterministic, instead of a race that passes when the timer happens to move.
    #[test]
    fn the_plan_index_path_is_unique_per_call() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            assert!(seen.insert(plan_index_path()), "a repeated temporary index path");
        }
    }

    #[test]
    fn the_plan_index_path_is_unique_across_threads_starting_together() {
        use std::sync::{Arc, Barrier};
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    plan_index_path()
                })
            })
            .collect();
        let paths: Vec<_> = handles.into_iter().map(|h| h.join().expect("no panic")).collect();
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), paths.len(), "two threads asked for the same temporary index");
    }
}
