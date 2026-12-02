//! Everything tools need from core (`ToolHost`). Core implements this trait once per
//! Location/session runtime. Every method has a default that reports the capability as
//! unavailable, so integration can be incremental.

use std::collections::HashMap;
use std::path::PathBuf;

use async_trait::async_trait;
use futures::future::BoxFuture;
use rally_schema::{Metadata, ModelRef, event::Envelope};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `source: {type:"tool", messageID, id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionSource {
    #[serde(rename = "messageID")]
    pub message_id: String,
    #[serde(rename = "id")]
    pub call_id: String,
}

/// `Permission.assert` input.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    pub session_id: String,
    pub agent: Option<String>,
    pub action: String,
    pub resources: Vec<String>,
    /// What an "always" reply persists. `None` when the leaf passes no `save` (question).
    pub save: Option<Vec<String>>,
    pub metadata: Option<Metadata>,
    pub source: PermissionSource,
}

/// `Permission.assert` failures.
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionError {
    /// User declined (defect tunnel; ends the step).
    Declined,
    /// Declined with feedback (`Permission.CorrectedError`): model-visible feedback.
    Corrected { feedback: String },
    /// A deny rule matched (`Permission.BlockedError`): its message.
    Blocked { message: String },
    /// Location shut down while waiting.
    LocationClosed,
    /// Session not found or other error.
    Other { message: String },
}

impl PermissionError {
    /// Convert into the cause/defect form leaves use.
    pub fn into_tool_error(self, leaf_message: impl Into<String>) -> crate::tool::ToolError {
        use crate::tool::{ErrorCause, ToolError};
        match self {
            PermissionError::Declined => ToolError::declined(),
            PermissionError::LocationClosed => ToolError::location_closed(),
            PermissionError::Corrected { feedback } => {
                ToolError::with_cause(leaf_message, ErrorCause::PermissionRejected(feedback))
            }
            PermissionError::Blocked { message } => {
                ToolError::with_cause(leaf_message, ErrorCause::PermissionRejected(message))
            }
            PermissionError::Other { message } => ToolError::with_cause(leaf_message, ErrorCause::Error(message)),
        }
    }
}

/// `Form.Field` option.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `Form.Field`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormField {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `string` | `multiselect`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    pub options: Vec<FormOption>,
    pub custom: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormRequest {
    pub session_id: String,
    pub title: String,
    pub metadata: Metadata,
    pub fields: Vec<FormField>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FormResponse {
    /// Answers keyed by field key (string, array of strings, ...).
    Answered(Metadata),
    Cancelled { message: Option<String> },
}

/// `Skill.Info` subset.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// Absolute path of the skill file, or a `skill://<id>/SKILL.md` URI for a skill that lives in memory.
    pub path: PathBuf,
    pub content: String,
    /// The in-memory files of a `skill://` skill besides `SKILL.md` (`Skill.files`), by path from its root.
    pub files: Vec<(String, String)>,
}

/// Session summary for subagent/opencode tools.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub parent_id: Option<String>,
    pub agent: Option<String>,
    pub model: Option<ModelRef>,
    /// The name this child was spawned under (`metadata.agentName`); `None` for a
    /// session that was never named.
    pub name: Option<String>,
    /// The session's location directory (`session.location.directory`).
    pub directory: String,
}

/// `Agent.Info` subset.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentSummary {
    pub id: String,
    pub name: String,
    /// `primary` | `subagent` | `all`.
    pub mode: String,
    pub hidden: bool,
    pub description: Option<String>,
    pub model: Option<ModelRef>,
}

/// A model entry from `models.available()` / `model.list()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSummary {
    pub provider_id: String,
    pub id: String,
    pub name: String,
    pub family: Option<String>,
    /// Release timestamp ms (0 when unknown).
    pub released: f64,
    pub variants: Vec<String>,
    /// `Model.Info.cost` encoded JSON.
    pub cost: Value,
    /// `alpha` | `beta` | `deprecated` | `active`.
    pub status: String,
    /// `capabilities.input` (`text`, `image`, ...).
    pub input: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderSummary {
    pub id: String,
    pub name: String,
}

/// One device from Rally Connect's fleet snapshot, as exposed to agents.
///
/// This is deliberately a *public* projection: the relay's device record also carries an X25519
/// public key and account material, none of which may ever reach a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetDevice {
    pub id: String,
    pub name: String,
    /// Whether the relay saw the device recently (`ONLINE_WINDOW_MS`).
    pub online: bool,
    /// Epoch millis the relay last saw the device; `0` when never seen.
    pub last_seen: u64,
    /// Agent CLIs the device advertises to the relay.
    pub agents: Vec<String>,
}

/// Job recovery descriptor (`Job.Recovery`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum JobRecovery {
    #[serde(rename = "shell")]
    Shell {
        #[serde(rename = "sessionID")]
        session_id: String,
        #[serde(rename = "shellID")]
        shell_id: String,
        command: String,
    },
    #[serde(rename = "subagent")]
    Subagent {
        #[serde(rename = "parentSessionID")]
        parent_session_id: String,
        #[serde(rename = "childSessionID")]
        child_session_id: String,
        agent: String,
        description: String,
        /// The child's background work still running when it reported (`outstanding`, 2.3.1 #64026): a report's
        /// state and its still-running list come from this snapshot. Absent before the report and on older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outstanding: Option<Vec<serde_json::Value>>,
    },
    /// A background `experimental_image_generate` job.
    #[serde(rename = "image")]
    Image {
        #[serde(rename = "sessionID")]
        session_id: String,
        path: String,
        model: String,
    },
}

/// `Job.Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Running,
    Completed,
    Error,
    Cancelled,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Running => "running",
            JobStatus::Completed => "completed",
            JobStatus::Error => "error",
            JobStatus::Cancelled => "cancelled",
        }
    }
}

/// `Job.Info`.
#[derive(Debug, Clone, PartialEq)]
pub struct JobInfo {
    pub id: String,
    pub kind: String,
    pub title: Option<String>,
    pub status: JobStatus,
    pub started_at: u64,
    pub completed_at: Option<u64>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub notification_id: Option<String>,
}

/// `Job.start` input. `run` resolves to the job output text or an error message.
pub struct JobStart {
    pub id: String,
    pub kind: String,
    pub title: Option<String>,
    pub metadata: Metadata,
    pub recovery: Option<JobRecovery>,
    pub run: BoxFuture<'static, Result<String, String>>,
}

/// `Job.block` result.
#[derive(Debug, Clone, PartialEq)]
pub enum JobBlockResult {
    Finished(JobInfo),
    Backgrounded(JobInfo),
}

/// `sessions.synthetic(...)` input (background completion notifications).
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticMessage {
    pub id: Option<String>,
    pub session_id: String,
    pub description: String,
    pub text: String,
    pub metadata: Metadata,
    /// Admitted outside any location: upstream 2.3.0 tells a session how a shell command ended from the shell
    /// service's own scope, which outlives the location (`shell.watch`), so the notice's events carry none.
    pub unlocated: bool,
}

/// Shell invocation passed through the `shell.create.before` plugin hook.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellInvocation {
    pub command: String,
    pub cwd: String,
    pub timeout: u64,
    pub shell: String,
    pub env: HashMap<String, String>,
}

/// Worktree removal failure classes (`opencode.ts removeFailure`).
#[derive(Debug, Clone, PartialEq)]
pub enum WorktreeRemoveError {
    DirectoryUnavailable,
    InvalidDirectory,
    StrategyUnavailable { strategy: String },
    ForceRequired,
    Other(String),
}

/// MCP tool call content part.
#[derive(Debug, Clone, PartialEq)]
pub enum McpContent {
    Text(String),
    /// image/audio/blob data (base64) with its mime; `uri` names an embedded resource's blob.
    Data { data: String, mime: String, uri: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpCallResult {
    pub content: Vec<McpContent>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum McpCallError {
    /// `MCP.NotFoundError` (server).
    NotFound { server: String },
    /// `MCP.ToolCallError` (message).
    ToolCall { message: String },
    Other(String),
}

pub fn unsupported(what: &str) -> String {
    format!("{what} is not available")
}

/// Core services a tool may call.
#[async_trait]
pub trait ToolHost: Send + Sync {
    // ---------------------------------------------------------------- permissions & forms
    async fn ask_permission(&self, request: PermissionRequest) -> Result<(), PermissionError>;

    /// `Permission.assertNotDenied`: fails only on a deny, never asks.
    async fn check_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    /// `Permission.allows`: true only when the rules already allow the request; never asks.
    async fn permission_allows(&self, _request: PermissionRequest) -> bool {
        false
    }

    async fn ask_form(&self, _request: FormRequest) -> Result<FormResponse, String> {
        Err(unsupported("forms"))
    }

    /// The web search service of the session's location (`None`: the tool's own service).
    fn websearch(&self) -> Option<std::sync::Arc<crate::websearch::WebSearch>> {
        None
    }

    // ---------------------------------------------------------------- instructions (read tool)
    /// `SessionInstructions.load({sessionID, paths})` for nested AGENTS.md files.
    async fn load_instructions(&self, _session_id: &str, _paths: Vec<PathBuf>) -> Result<(), String> {
        Ok(())
    }

    // ---------------------------------------------------------------- skills
    async fn get_skill(&self, _id: &str) -> Result<Option<SkillInfo>, String> {
        Err(unsupported("skills"))
    }

    async fn list_skills(&self) -> Result<Vec<SkillInfo>, String> {
        Ok(Vec::new())
    }

    /// Confirm a skill named only by `<server>:<skill://…/SKILL.md>` through the server that serves it
    /// (`skills/get`, without reading any file). `None`: the id is not such an address.
    async fn resolve_skill(&self, _id: &str) -> Result<Option<SkillInfo>, String> {
        Ok(None)
    }

    /// One file of an MCP skill, by path relative to the skill's root. `None`: not an MCP skill file.
    async fn read_skill_file(&self, _id: &str, _file: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }

    // ---------------------------------------------------------------- sessions / agents / models
    async fn session_get(&self, _session_id: &str) -> Result<SessionSummary, String> {
        Err(unsupported("sessions"))
    }

    /// A session's direct children. Used by `subagent` to check name uniqueness and to
    /// count the active tree against the ceiling.
    async fn session_children(&self, _session_id: &str) -> Result<Vec<SessionSummary>, String> {
        Err(unsupported("sessions"))
    }

    /// Record `name` as a session's `agentName` metadata entry.
    async fn session_set_name(&self, _session_id: &str, _name: &str) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    /// Record that this child's context is seeded from `parent_id`'s completed turns up to now
    /// (Phase A′, `context: "seed"`). The child stores a pointer, not a copy: `history::load`
    /// prepends the prefix. The default records nothing, so the child is simply fresh.
    async fn session_set_seed(&self, _session_id: &str, _parent_id: &str) -> Result<(), String> {
        Ok(())
    }

    async fn session_create(
        &self,
        _parent_id: &str,
        _title: &str,
        _agent: &str,
        _model: Option<ModelRef>,
    ) -> Result<SessionSummary, String> {
        Err(unsupported("sessions"))
    }

    /// Create a child in `directory` when supplied (phase D's task worktree). The default ignores
    /// it and calls [`ToolHost::session_create`], so hosts without location overrides keep working.
    async fn session_create_in(
        &self,
        parent_id: &str,
        title: &str,
        agent: &str,
        model: Option<ModelRef>,
        _directory: Option<String>,
    ) -> Result<SessionSummary, String> {
        self.session_create(parent_id, title, agent, model).await
    }

    async fn session_switch_agent(&self, _session_id: &str, _agent: &str) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    async fn session_switch_model(&self, _session_id: &str, _model: ModelRef) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    /// `sessions.prompt({sessionID, text, resume?})`.
    async fn session_prompt(&self, _session_id: &str, _text: &str, _resume: Option<bool>) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    /// The session's completed turns, rendered as a plain `user`/`assistant` transcript: the seed of a
    /// forked subagent. The in-flight turn is never included (a child is spawned during a parent turn).
    async fn session_transcript(&self, _session_id: &str) -> Result<String, String> {
        Err(unsupported("transcripts"))
    }

    /// Whether `session_id` may mutate `path`. Phase D's claim guard: the default allows everything
    /// so enforcement stays off for hosts that do not track claims. `CoreHost` implements the real
    /// check and returns `FILE_CLAIMED_BY: <name> (expires <…>)` for a live claim held by another
    /// subagent.
    async fn claim_check(&self, _session_id: &str, _path: &std::path::Path) -> Result<(), String> {
        Ok(())
    }

    async fn session_interrupt(&self, _session_id: &str) -> Result<(), String> {
        Ok(())
    }

    async fn session_rename(&self, _session_id: &str, _title: &str) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    /// `session.move({sessionID, directory, delivery:"steer"})`.
    async fn session_move(&self, _session_id: &str, _directory: &str) -> Result<(), String> {
        Err(unsupported("sessions"))
    }

    async fn session_synthetic(&self, _message: SyntheticMessage) -> Result<(), String> {
        Ok(())
    }

    /// Session environment variables (`SessionEnvironment.get`); `None` → process env.
    async fn session_environment(&self, _session_id: &str) -> Option<HashMap<String, String>> {
        None
    }

    async fn agent_resolve(&self, _name: &str) -> Result<Option<AgentSummary>, String> {
        Err(unsupported("agents"))
    }

    async fn models_available(&self) -> Result<Vec<ModelSummary>, String> {
        Err(unsupported("models"))
    }

    /// Enabled models of the given types (`ctx.model.list({types})`), chat when none are given.
    async fn models_list(&self, _types: &[String]) -> Result<Vec<ModelSummary>, String> {
        Err(unsupported("models"))
    }

    async fn providers_list(&self) -> Result<Vec<ProviderSummary>, String> {
        Err(unsupported("providers"))
    }

    /// The last Connect fleet snapshot this process fetched. The tool is read-only: the host owns
    /// the fetch and the cache; a host without Connect support reports the capability unavailable.
    async fn fleet_devices(&self) -> Result<Vec<FleetDevice>, String> {
        Err(unsupported("fleet devices"))
    }

    /// `Generate.image` at the session's location: a `Generate.ImageRequest` JSON body in, the
    /// `Generate.ImageResult` JSON out; a failure is the generate error's message.
    async fn generate_image(&self, _request: Value) -> Result<Value, String> {
        Err(unsupported("image generation"))
    }

    // ---------------------------------------------------------------- jobs
    async fn job_start(&self, start: JobStart) -> Result<JobInfo, String> {
        // Default: run inline in the background with no job registry.
        let info = JobInfo {
            id: start.id.clone(),
            kind: start.kind.clone(),
            title: start.title.clone(),
            status: JobStatus::Running,
            started_at: crate::util::now_ms(),
            completed_at: None,
            output: None,
            error: None,
            notification_id: None,
        };
        tokio::spawn(start.run);
        Ok(info)
    }

    /// Wait for the job; `Backgrounded` when the user moves it to the background.
    async fn job_block(&self, _id: &str, _session_id: &str) -> Result<Option<JobBlockResult>, String> {
        Err(unsupported("jobs"))
    }

    async fn job_background(&self, _id: &str) -> Result<Option<JobInfo>, String> {
        Ok(None)
    }

    async fn job_wait(&self, _id: &str) -> Result<Option<JobInfo>, String> {
        Ok(None)
    }

    async fn job_cancel(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    async fn job_complete_background(&self, _notification_id: &str) -> Result<(), String> {
        Ok(())
    }

    /// `SubagentJob.start(recovery)`.
    async fn subagent_job_start(&self, _recovery: JobRecovery) -> Result<(), String> {
        Ok(())
    }

    /// Whether the child session is draining in this process or its subagent job is still running
    /// (`sessions.active.has(id) || jobs.get(id)?.status === "running"`).
    async fn subagent_running(&self, _session_id: &str) -> bool {
        false
    }

    /// Whether `agent_id` may be spawned from this position, judged against the caller's
    /// **whole lineage**: a grant on the parent does not imply a grant on the child.
    ///
    /// The default answers `true` — a host with no lineage information defers to the
    /// per-call permission check. `CoreHost` implements the real intersection.
    async fn subagent_spawn_allowed(&self, _session_id: &str, _agent_id: &str) -> Result<bool, String> {
        Ok(true)
    }

    /// Whether a **team** spawn is justified for the caller's current task. The guard is about teams,
    /// not delegation: a first child is always allowed, and only a second-or-later child of the same
    /// task can be refused. `active` is the live size of the caller's tree, counted the way the
    /// `subagent_max_active` ceiling does.
    ///
    /// The default allows everything, so every existing host keeps working; `CoreHost` applies triage.
    async fn subagent_team_allowed(&self, _session_id: &str, _active: u64) -> Result<(), String> {
        Ok(())
    }

    /// Cheaper models legal for `model`, cheapest first, as one short line per rung for a spawn brief
    /// (`"provider/model — $x/$y per M tok — suits <kind>"`). Empty when the host cannot offer any, which
    /// leaves today's brief unchanged. A hint, never an override: the Lead still chooses.
    async fn subagent_ladder(&self, _session_id: &str, _model: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Subscribe to the host's session event bus. `wait_agent` listens for
    /// `session.inbox.delivered` events on the caller's session; a host with no bus
    /// reports the capability unavailable and the tool returns a benign timeout.
    ///
    /// The boxed receiver yields shared [`Envelope`] values, the same type the real bus
    /// broadcasts. The default returns `None` so every existing host keeps working.
    fn session_event_subscribe(&self) -> Option<tokio::sync::broadcast::Receiver<std::sync::Arc<Envelope>>> {
        None
    }

    // ---------------------------------------------------------------- shell
    /// `shell.create.before` plugin hook.
    async fn shell_create_before(&self, _invocation: &mut ShellInvocation) -> Result<(), String> {
        Ok(())
    }

    // ---------------------------------------------------------------- subagent team state (kv)
    /// Read a `(root session, task)` worktree record. Phase D keys it as
    /// `subagent-task:<rootSessionID>:<task>`; the default reports no record, so a host without kv
    /// simply creates a worktree on every spawn (but never silently shares the Lead's directory).
    async fn task_worktree_get(&self, _root_session_id: &str, _task: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// Store a `(root session, task)` worktree record. The first claimant wins because the tool
    /// holds a per-task mutex (`with_task_lock`); the host's kv `set` is the durable write.
    async fn task_worktree_set(&self, _root_session_id: &str, _task: &str, _record: Value) -> Result<(), String> {
        Ok(())
    }

    /// All live claim records under `subagent-claim:<rootSessionID>:`.
    async fn claim_scan(&self, _root_session_id: &str) -> Result<Vec<(String, Value)>, String> {
        Ok(Vec::new())
    }

    async fn claim_get(&self, _root_session_id: &str, _path: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    async fn claim_set(&self, _root_session_id: &str, _path: &str, _record: Value) -> Result<(), String> {
        Ok(())
    }

    async fn claim_remove(&self, _root_session_id: &str, _path: &str) -> Result<(), String> {
        Ok(())
    }

    // ---------------------------------------------------------------- team task board (Phase E)
    /// Read one board row under `team:<rootSessionID>:task:<id>`. The default reports no row, so a
    /// host without kv serves an empty board rather than failing every call.
    async fn team_task_get(&self, _root_session_id: &str, _id: u64) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// Store a board row. The tool takes the same keyed mutex Phase D uses (one per board root), so a
    /// revision read then written is not interleaved with another update of the same row.
    async fn team_task_set(&self, _root_session_id: &str, _id: u64, _record: Value) -> Result<(), String> {
        Ok(())
    }

    /// Every board row under `team:<rootSessionID>:`.
    async fn team_task_scan(&self, _root_session_id: &str) -> Result<Vec<(String, Value)>, String> {
        Ok(Vec::new())
    }

    // ---------------------------------------------------------------- worktrees
    /// The parent directory a task worktree is created under:
    /// `experimental.worktree_parent` (or `worktree.directory`), as an absolute path. The default
    /// defers to the host's own default parent.
    async fn worktree_parent(&self, _project_id: &str) -> Option<String> {
        None
    }

    /// Create a worktree from an explicit source directory on a named branch, and register it so
    /// `worktree_list` / `worktree_remove` see it. Phase D's task worktrees need both, which the
    /// generic `worktree_create(project_id, name)` cannot express (it picks a slug branch and the
    /// project's canonical checkout itself).
    ///
    /// Returns `{directory, branch}`. The default reports the capability unavailable: a host that
    /// cannot isolate must make `subagent` fail with a typed error, not silently share the Lead's
    /// directory ([`ToolHost::session_create_in`] covers hosts that can place sessions but cannot
    /// create worktrees).
    async fn worktree_create_from(
        &self,
        _project_id: &str,
        _from: &str,
        _branch: &str,
        _name: &str,
        _parent: Option<&str>,
    ) -> Result<Value, String> {
        Err(unsupported("task worktrees"))
    }

    async fn worktree_create(&self, _project_id: &str, _name: &str) -> Result<Value, String> {
        Err(unsupported("worktrees"))
    }

    async fn worktree_list(&self, _project_id: &str) -> Result<Value, String> {
        Err(unsupported("worktrees"))
    }

    async fn worktree_remove(&self, _project_id: &str, _directory: &str, _force: bool) -> Result<(), WorktreeRemoveError> {
        Err(WorktreeRemoveError::Other(unsupported("worktrees")))
    }

    // ---------------------------------------------------------------- MCP
    async fn mcp_servers(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// `{resources, templates}` across all servers.
    async fn mcp_resource_catalog(&self) -> Result<Value, String> {
        Err(unsupported("MCP"))
    }

    /// `{resources, templates}` for one server.
    async fn mcp_resources(&self, _server: &str) -> Result<Value, String> {
        Err(unsupported("MCP"))
    }

    /// `Mcp.ResourceContent` (`{server, uri, contents}`) or `None` when not connected.
    async fn mcp_read_resource(&self, _server: &str, _uri: &str) -> Result<Option<Value>, String> {
        Err(unsupported("MCP"))
    }

    async fn mcp_call_tool(
        &self,
        _server: &str,
        _name: &str,
        _args: Value,
        _session_id: &str,
    ) -> Result<McpCallResult, McpCallError> {
        Err(McpCallError::Other(unsupported("MCP")))
    }

    // ---------------------------------------------------------------- formatter support
    /// `Npm.which(pkg)` (may install the package).
    async fn npm_which(&self, _package: &str) -> Option<String> {
        None
    }

    // ---------------------------------------------------------------- file change notifications
    /// Called after mutation tools changed files (watchers/LSP when they exist upstream).
    async fn files_changed(&self, _session_id: &str, _paths: &[PathBuf]) {}
}
