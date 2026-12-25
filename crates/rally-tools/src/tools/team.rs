//! Phase E — the shared board as compare-and-set tools (the design notes,
//! "Phase E — The shared board as tools").
//!
//! `.rally/team.md` (Phase D) is the committed, human-readable picture of a task. It is written once
//! and merged; it is not a place two agents can safely update the same row from. This module is the
//! structured board for the case the plan reserved for it: agents dividing *unknown* work with no
//! human in the loop, where two writers can otherwise silently overwrite each other's task rows.
//!
//! The guarantees, in the order they matter:
//!
//! - **Revision check (CAS).** Every mutation carries `expectedRevision`. A stale write is refused
//!   with `TEAM_TASK_STALE_REVISION` instead of losing the other agent's change.
//! - **Dependencies.** A task is claimable only while `pending` or `in_progress` (an owner may
//!   re-claim its own row) and every `dependsOn` is `complete`, checked *after* ownership so the
//!   refusal names the real reason.
//! - **Cap.** 256 non-deleted tasks per root, with a typed error rather than unbounded growth.
//! - **Ownership.** A claim names the owner; releasing a task another agent owns is refused. The
//!   board is therefore advertised to **every** session, not only to a task root: the Lead creates
//!   the rows and each teammate claims its own. (Phase C's control tools stay lead-only — they act
//!   *on* children; a board row is acted on by its holder.)
//!
//! Storage is rally's own kv store under `team:<rootSessionID>:task:<n>`, which is where Phase D's
//! claims already live ([`super::subagent_control`]). No new event, no schema change: the board is
//! rebuildable from logged tool results, which is the trade the plan chose (decision 9).

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::subagent::with_task_lock;
use super::subagent_control::root_session;
use crate::host::{TeamReviewUpdate, TeamTaskMutation, ToolHost};
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode};

/// The maximum number of live tasks one root may hold. Non-deleted tasks count; a deleted one frees
/// its slot, because the history it leaves behind is the `deleted` flag on the record itself.
const MAX_TASKS: usize = 256;

/// `status` values a task may hold. `pending` → `in_progress` → `complete`; `deleted` is terminal.
const STATUSES: [&str; 4] = ["pending", "in_progress", "complete", "deleted"];

/// One board row.
///
/// The named fields are the ones this tool owns. A row the host writes during a collaboration
/// generation also carries host-authoritative metadata this tool never sets: `generationID`, the
/// `review` (status, summary, findings, correctionRounds, round, reviewer, ...), `ownerHistory`,
/// `lastOwnerSession`, and whatever the host adds later. `extra` holds every field the typed
/// projection does not name, so `team_task_get`/`team_task_list` return the row the host stored
/// (the Lead routes a review's summary and findings from it) and a legacy read-modify-write
/// round-trips that metadata instead of silently erasing it.
///
/// It grants no mutation authority: the only source of an extra field is the stored row itself.
/// `CreateInput` and `UpdateInput` are `deny_unknown_fields`, so a model cannot name `review`,
/// `generationID` or any other host field as input and have it written.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Task {
    /// The row's number within its root; never reused, so a stale reference is detectably stale.
    id: u64,
    title: String,
    #[serde(default)]
    details: String,
    status: String,
    #[serde(default)]
    owner: Option<String>,
    /// The session that claimed it, so ownership survives a rename and can be compared to a caller.
    #[serde(default)]
    owner_session: Option<String>,
    #[serde(default)]
    depends_on: Vec<u64>,
    /// Paths the task owns for writes in an active collaboration generation. The host reserves them
    /// atomically when the task is claimed and checks canonical paths on every scoped mutation.
    #[serde(default)]
    write_scopes: Vec<String>,
    /// Incremented on every successful mutation. A writer must present the revision it read.
    revision: u64,
    /// Host-owned fields this tool does not type (review rounds and findings, generation
    /// membership, owner history, …). Kept verbatim through get/list and read-modify-write
    /// mutations: a board tool must not silently strip data another core service owns, and
    /// enumerating host attributes would reintroduce that defect with the next host field.
    /// Typed fields always win on serialize because flatten only receives keys they did not
    /// consume, so an extra can never override `owner` or `revision`.
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

impl Task {
    fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

fn typed(message: impl Into<String>, code: &str) -> ToolError {
    // The typed code goes first so the model can branch on it without parsing prose; the sentence
    // after it is what a human reads in the transcript.
    ToolError::new(format!("{code}: {}", message.into()))
}

async fn read_board(host: &dyn ToolHost, root: &str) -> Result<Vec<Task>, ToolError> {
    let entries = host.team_task_scan(root).await.map_err(|m| {
        ToolError::with_cause("Unable to read the task board", ErrorCause::Error(m))
    })?;
    let mut tasks: Vec<Task> = entries
        .into_iter()
        .filter_map(|(_, value)| serde_json::from_value::<Task>(value).ok())
        .collect();
    tasks.sort_by_key(|t| t.id);
    Ok(tasks)
}

async fn read_task(host: &dyn ToolHost, root: &str, id: u64) -> Result<Option<Task>, ToolError> {
    host.team_task_get(root, id)
        .await
        .map_err(|m| ToolError::with_cause(format!("Unable to read task {id}"), ErrorCause::Error(m)))?
        .map(|value| {
            serde_json::from_value::<Task>(value).map_err(|e| {
                ToolError::with_cause(format!("Task {id} is not a readable board row"), ErrorCause::Error(e.to_string()))
            })
        })
        .transpose()
}

async fn write_task(host: &dyn ToolHost, root: &str, task: &Task) -> Result<TeamTaskMutation, ToolError> {
    host.team_task_set(root, task.id, task.to_json())
        .await
        .map_err(|m| ToolError::with_cause(format!("Unable to write task {}", task.id), ErrorCause::Error(m)))
}

/// The next free id: one past the highest ever used, including deleted rows, so a stale reference
/// can never come to mean a different task.
fn next_id(tasks: &[Task]) -> u64 {
    tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1
}

// ---------------------------------------------------------------------------------------------
// team_task_create
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateInput {
    title: String,
    #[serde(default)]
    details: String,
    #[serde(default)]
    depends_on: Vec<u64>,
    #[serde(default)]
    write_scopes: Vec<String>,
}

pub struct CreateTool;

#[async_trait]
impl Tool for CreateTool {
    fn name(&self) -> &str { "team_task_create" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_task_create", CREATE_DESCRIPTION, include_str!("../../schemas/team_task_create.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: CreateInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if let Some(team) = ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)? {
            if team.root_session_id != root || team.role != "lead" {
                return Err(typed("only this generation's Lead may create or assign tasks", "TEAM_TASK_DENIED"));
            }
            let create = serde_json::to_value(&input).map_err(|e| ToolError::new(e.to_string()))?;
            let mutation = ctx.host.team_task_create(&root, &team.generation_id, &ctx.session_id, create)
                .await.map_err(ToolError::new)?;
            return Ok(ToolResult::default().with_output(json!({
                "task": mutation.task,
                "boardRevision": mutation.board_revision,
            })));
        }
        if input.title.trim().is_empty() {
            return Err(typed("a task needs a title", "TEAM_TASK_INVALID"));
        }
        // One lock per board: the id is `max + 1`, so two simultaneous creates would otherwise both
        // pick the same number and silently lose a row.
        let _guard = with_task_lock(&format!("team:{root}")).await;
        let tasks = read_board(ctx.host.as_ref(), &root).await?;
        let live = tasks.iter().filter(|t| t.status != "deleted").count();
        if live >= MAX_TASKS {
            return Err(typed(
                format!("this task already has {live} live tasks; {MAX_TASKS} is the cap. Complete or delete one first"),
                "TEAM_TASK_LIMIT",
            ));
        }
        // A dependency must name a row that exists, so a typo cannot create a task nobody can claim.
        let known: HashSet<u64> = tasks.iter().map(|t| t.id).collect();
        if let Some(missing) = input.depends_on.iter().find(|id| !known.contains(id)) {
            return Err(typed(format!("no task {missing} to depend on"), "TEAM_TASK_INVALID"));
        }
        let task = Task {
            id: next_id(&tasks),
            title: input.title.trim().to_string(),
            details: input.details,
            status: "pending".into(),
            owner: None,
            owner_session: None,
            depends_on: input.depends_on,
            write_scopes: input.write_scopes,
            revision: 0,
            extra: Default::default(),
        };
        let mutation = write_task(ctx.host.as_ref(), &root, &task).await?;
        Ok(ToolResult::default().with_output(json!({
            "task": mutation.task,
            "boardRevision": mutation.board_revision,
        })))
    }
}

// ---------------------------------------------------------------------------------------------
// team_task_list
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListInput {
    /// When set, only rows in this status. Deleted rows are omitted unless this is `"deleted"`.
    #[serde(default)]
    status: Option<String>,
}

pub struct ListTool;

#[async_trait]
impl Tool for ListTool {
    fn name(&self) -> &str { "team_task_list" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_task_list", LIST_DESCRIPTION, include_str!("../../schemas/team_task_list.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: ListInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if let Some(status) = input.status.as_deref().filter(|s| !STATUSES.contains(s)) {
            return Err(typed(format!("{status:?} is not a task status"), "TEAM_TASK_INVALID"));
        }
        let tasks = read_board(ctx.host.as_ref(), &root).await?;
        let rows: Vec<Value> = tasks
            .iter()
            .filter(|t| match input.status.as_deref() {
                Some(wanted) => t.status == wanted,
                None => t.status != "deleted",
            })
            .map(Task::to_json)
            .collect();
        Ok(ToolResult::default().with_output(json!({"tasks": rows})))
    }
}

// ---------------------------------------------------------------------------------------------
// team_task_get
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetInput {
    id: u64,
}

pub struct GetTool;

#[async_trait]
impl Tool for GetTool {
    fn name(&self) -> &str { "team_task_get" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_task_get", GET_DESCRIPTION, include_str!("../../schemas/team_task_get.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: GetInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        let Some(task) = read_task(ctx.host.as_ref(), &root, input.id).await? else {
            return Err(typed(format!("no task {}", input.id), "TEAM_TASK_NOT_FOUND"));
        };
        Ok(ToolResult::default().with_output(json!({"task": task.to_json()})))
    }
}

// ---------------------------------------------------------------------------------------------
// team_task_update
// ---------------------------------------------------------------------------------------------

/// What an update may change. Every field is optional; `None` means "leave it alone", which is why
/// the status is an `Option<String>` rather than a defaulted enum.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateInput {
    id: u64,
    /// The revision the caller read. A write that does not match is refused, never merged.
    expected_revision: u64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    details: Option<String>,
    #[serde(default)]
    status: Option<String>,
    /// Claim the task. The caller's session becomes the owner, so a later release can be checked.
    #[serde(default)]
    claim: bool,
    /// Drop the claim; only the owner may.
    #[serde(default)]
    release: bool,
    #[serde(default)]
    depends_on: Option<Vec<u64>>,
    #[serde(default)]
    write_scopes: Option<Vec<String>>,
}

pub struct UpdateTool;

#[async_trait]
impl Tool for UpdateTool {
    fn name(&self) -> &str { "team_task_update" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::Coordination }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("team_task_update", UPDATE_DESCRIPTION, include_str!("../../schemas/team_task_update.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: UpdateInput = decode(input)?;
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if let Some(team) = ctx.host.team_session(&ctx.session_id).await.map_err(ToolError::new)? {
            if team.root_session_id != root {
                return Err(typed("active generation does not match this task root", "TEAM_TASK_DENIED"));
            }
            if input.claim {
                if input.release || input.title.is_some() || input.details.is_some() || input.status.is_some()
                    || input.depends_on.is_some() || input.write_scopes.is_some()
                {
                    return Err(typed("claim must be a standalone task operation", "TEAM_TASK_INVALID"));
                }
                // One durable core operation must validate dependencies/revision, assign ownership,
                // and reserve every declared write scope. The in-process row lock below is not an
                // authorization or exclusivity boundary.
                let mutation = ctx.host.team_task_claim(
                    &root,
                    &team.generation_id,
                    input.id,
                    &ctx.session_id,
                    input.expected_revision,
                ).await.map_err(|m| ToolError::new(m))?;
                return Ok(ToolResult::default().with_output(json!({
                    "task": mutation.task,
                    "boardRevision": mutation.board_revision,
                })));
            }
            let update = serde_json::to_value(&input).map_err(|e| ToolError::new(e.to_string()))?;
            let mutation = ctx.host.team_task_update(
                &root,
                &team.generation_id,
                input.id,
                &ctx.session_id,
                update,
            ).await.map_err(|m| ToolError::new(m))?;
            return Ok(ToolResult::default().with_output(json!({
                "task": mutation.task,
                "boardRevision": mutation.board_revision,
            })));
        }
        // The lock is what makes `expectedRevision` a compare-and-swap rather than a check that can
        // be raced: without it two updates read revision 0 and both write revision 1.
        let _guard = with_task_lock(&format!("team:{root}")).await;
        let Some(mut task) = read_task(ctx.host.as_ref(), &root, input.id).await? else {
            return Err(typed(format!("no task {}", input.id), "TEAM_TASK_NOT_FOUND"));
        };

        // CAS first: every other refusal would be about a version of the row the caller has not seen.
        if task.revision != input.expected_revision {
            return Err(typed(
                format!(
                    "task {} is at revision {}, not {}; re-read it and retry",
                    task.id, task.revision, input.expected_revision
                ),
                "TEAM_TASK_STALE_REVISION",
            ));
        }
        if task.status == "deleted" {
            return Err(typed(format!("task {} is deleted", task.id), "TEAM_TASK_INVALID"));
        }

        if input.claim && input.release {
            return Err(typed("claim and release are mutually exclusive", "TEAM_TASK_INVALID"));
        }

        // Claim: the gate is status and dependencies, and ownership is checked first so a task held by
        // someone else does not report a dependency problem that is not the real reason.
        if input.claim {
            if let Some(owner) = task.owner_session.as_deref() {
                if owner != ctx.session_id {
                    return Err(typed(
                        format!(
                            "task {} is claimed by {}",
                            task.id,
                            task.owner.as_deref().unwrap_or(owner)
                        ),
                        "TEAM_TASK_OWNED",
                    ));
                }
            }
            if task.status != "pending" && task.status != "in_progress" {
                return Err(typed(
                    format!("task {} is {}, so it cannot be claimed", task.id, task.status),
                    "TEAM_TASK_BLOCKED",
                ));
            }
            if !task.depends_on.is_empty() {
                let board = read_board(ctx.host.as_ref(), &root).await?;
                let incomplete: Vec<u64> = task
                    .depends_on
                    .iter()
                    .copied()
                    .filter(|id| board.iter().find(|t| t.id == *id).is_none_or(|t| t.status != "complete"))
                    .collect();
                if !incomplete.is_empty() {
                    let names: Vec<String> = incomplete.iter().map(u64::to_string).collect();
                    return Err(typed(
                        format!("task {} is blocked on {} (not complete)", task.id, names.join(", ")),
                        "TEAM_TASK_BLOCKED",
                    ));
                }
            }
            task.owner = Some(ctx.agent.clone());
            task.owner_session = Some(ctx.session_id.clone());
            if task.status == "pending" {
                task.status = "in_progress".into();
            }
        }

        if input.release {
            let mine = task.owner_session.as_deref() == Some(ctx.session_id.as_str());
            if !mine {
                return Err(typed(
                    format!(
                        "task {} is not yours to release; it is held by {}",
                        task.id,
                        task.owner.as_deref().unwrap_or("nobody")
                    ),
                    "TEAM_TASK_OWNED",
                ));
            }
            task.owner = None;
            task.owner_session = None;
            if task.status == "in_progress" {
                task.status = "pending".into();
            }
        }

        if let Some(status) = input.status.as_deref() {
            if !STATUSES.contains(&status) {
                return Err(typed(format!("{status:?} is not a task status"), "TEAM_TASK_INVALID"));
            }
            if status == "complete" {
                // Only the holder may call it done; otherwise any agent could mark another's work
                // finished and unblock its own dependencies on a lie.
                if task.owner_session.as_deref() != Some(ctx.session_id.as_str()) {
                    return Err(typed(
                        format!("task {} is not yours to complete", task.id),
                        "TEAM_TASK_OWNED",
                    ));
                }
            }
            task.status = status.to_string();
            if status == "complete" {
                task.owner = None;
                task.owner_session = None;
            }
        }

        if let Some(depends) = input.depends_on {
            let board = read_board(ctx.host.as_ref(), &root).await?;
            let known: HashSet<u64> = board.iter().map(|t| t.id).collect();
            if let Some(missing) = depends.iter().find(|id| !known.contains(id)) {
                return Err(typed(format!("no task {missing} to depend on"), "TEAM_TASK_INVALID"));
            }
            if depends.contains(&task.id) {
                return Err(typed("a task cannot depend on itself", "TEAM_TASK_INVALID"));
            }
            task.depends_on = depends;
        }
        if let Some(scopes) = input.write_scopes {
            task.write_scopes = scopes;
        }
        if let Some(title) = input.title {
            if title.trim().is_empty() {
                return Err(typed("a task needs a title", "TEAM_TASK_INVALID"));
            }
            task.title = title.trim().to_string();
        }
        if let Some(details) = input.details {
            task.details = details;
        }

        task.revision = task.revision.saturating_add(1);
        let mutation = write_task(ctx.host.as_ref(), &root, &task).await?;
        Ok(ToolResult::default().with_output(json!({
            "task": mutation.task,
            "boardRevision": mutation.board_revision,
        })))
    }
}

// ---------------------------------------------------------------------------------------------
// team_review_update
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReviewInput {
    #[serde(rename = "generationID")]
    generation_id: String,
    #[serde(rename = "taskID")]
    task_id: u64,
    expected_board_revision: u64,
    review: TeamReviewUpdate,
}

pub struct ReviewTool;

#[async_trait]
impl Tool for ReviewTool {
    fn name(&self) -> &str { "team_review_update" }
    fn options(&self) -> ToolOptions { ToolOptions::direct() }
    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::Coordination
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition(
            "team_review_update",
            REVIEW_DESCRIPTION,
            include_str!("../../schemas/team_review_update.json"),
        )
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: ReviewInput = decode(input)?;
        let team = ctx.host.team_session(&ctx.session_id).await
            .map_err(|m| ToolError::new(format!("TEAM_REVIEW_DENIED: {m}")))?
            .ok_or_else(|| typed("caller is not an active reviewer member", "TEAM_REVIEW_DENIED"))?;
        if team.role != "reviewer" || team.generation_id != input.generation_id {
            return Err(typed(
                "caller must be an admitted reviewer in the specified active generation",
                "TEAM_REVIEW_DENIED",
            ));
        }
        let root = root_session(ctx.host.as_ref(), &ctx.session_id).await?;
        if root != team.root_session_id {
            return Err(typed("reviewer membership does not match the task root", "TEAM_REVIEW_DENIED"));
        }

        // This is an early, user-facing check only. Core repeats reviewer membership, task role,
        // ownership, expected board revision and review-round checks atomically with the mutation.
        let task = ctx.host.team_task_get(&root, input.task_id).await
            .map_err(|m| ToolError::with_cause("Unable to read the task for review", ErrorCause::Error(m)))?
            .ok_or_else(|| typed(format!("no task {}", input.task_id), "TEAM_TASK_NOT_FOUND"))?;
        if task.get("generationID").and_then(Value::as_str) != Some(input.generation_id.as_str()) {
            return Err(typed("task does not belong to this review generation", "TEAM_TASK_NOT_FOUND"));
        }
        if task.get("ownerSession").and_then(Value::as_str) == Some(ctx.session_id.as_str())
            || task.get("lastOwnerSession").and_then(Value::as_str) == Some(ctx.session_id.as_str())
        {
            return Err(typed("a task owner cannot review or approve their own task", "TEAM_REVIEW_SELF_APPROVAL"));
        }
        input.review.validate().map_err(ToolError::new)?;

        let mutation = ctx.host.team_review_update(
            &root,
            &input.generation_id,
            &ctx.session_id,
            input.task_id,
            input.expected_board_revision,
            input.review,
        ).await.map_err(ToolError::new)?;
        Ok(ToolResult::default().with_output(json!({
            "task": mutation.task,
            "boardRevision": mutation.board_revision,
        })))
    }
}

// ---------------------------------------------------------------------------------------------

const CREATE_DESCRIPTION: &str = "Create a row on the team's shared task board. During an active collaboration generation, only the Lead may create/assign tasks; `writeScopes` become enforced path ownership, not documentation. A task created here starts pending; dependencies must be complete before a teammate can claim it. Updates use expectedRevision to avoid lost writes.";
const LIST_DESCRIPTION: &str = "List the team's shared task board, oldest first. Deleted rows are omitted unless you ask for status \"deleted\". Read-only.";
const GET_DESCRIPTION: &str = "Read one task board row by id, including its current revision. Read it before updating it: an update must present the revision it read. Read-only.";
const UPDATE_DESCRIPTION: &str = "Update a task board row. `expectedRevision` must be the revision you read; a stale value is refused with TEAM_TASK_STALE_REVISION. In an active generation, claiming atomically assigns the task and all declared write scopes; blocked dependencies prevent eligibility and writes. Only the task owner may update or complete it, except Lead-authorized reassignment.";
const REVIEW_DESCRIPTION: &str = "Submit an explicit review for a task in your active generation. Only an admitted reviewer may use this tool, and reviewers cannot review their own task. `expectedBoardRevision` is the root board revision returned by the last mutation, not the task row revision. Set `review.status` explicitly; an empty findings list never implies approval. Core bounds review/correction rounds and atomically publishes the updated board.";

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(CreateTool),
        Arc::new(ListTool),
        Arc::new(GetTool),
        Arc::new(UpdateTool),
        Arc::new(ReviewTool),
    ]
}
