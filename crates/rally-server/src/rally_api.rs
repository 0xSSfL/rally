//! rally-owned extensions to the HTTP API (not in `assets/openapi.json`).
//!
//! Reading the database has to happen on the machine that holds it, so the TUI calls these endpoints on whichever
//! server it is currently talking to — for a remote environment, the relay-backed loopback proxy forwards them like
//! any other call. One code path for local and remote: no chat op, no special case.
//!
//! * `GET  /api/rally/import/sources` → `{"sources": [{id, name, path, sessions, messages, available, reason?}]}`
//! * `POST /api/rally/import` `{"source": "opencode"}` → `{importedSessions, skippedSessions, importedMessages,
//!   skippedMessages, skippedEvents}`
//! * `GET  /api/rally/usage/records?from=&to=` → `{"records": [{providerID, modelID, sessionID, timeCreated,
//!   tokens: {input, output, reasoning, cache: {read, write}}, cost, credentialLabel?}]}`
//! * `GET  /api/rally/provider-health` → `{generatedAt, records: [{providerID, account?, modelID, state,
//!   available, retryAt?, remainingMs?, failures, lastOk?, lastError?, errorKind?, quota?, slots?,
//!   nextFallback?}], nextChangeAt?, lastFailover?, chain, failoverEnabled}` — passive observations from
//!   this machine's health registry, sanitized (labels/states/kinds only, never credentials or raw
//!   provider errors); `POST /api/rally/provider-health/action` `{action, providerID, account?, modelID, sessionID?}` (`resume_wait` + `sessionID` resumes that session's parked retry/quota wait now)
//!   → `{ok, message, health}` for clear-cooldown / retry-now / manual test-provider.
//! * Local-model presets: `GET /api/rally/local-presets` → `{presets: [{id, name, providerId,
//!   modelId, effort?, temperature?, contextTokens?, template, createdAt, updatedAt}],
//!   activePresetId?, previousSelection?}` (Ollama/LM Studio/vLLM only — a preset can never name a
//!   cloud or paid provider), `POST /api/rally/local-presets` create/edit, `DELETE
//!   /api/rally/local-presets/{id}`, `POST /api/rally/local-presets/apply` `{id, currentSelection}`
//!   records the displaced selection so `POST /api/rally/local-presets/revert` can restore it, and
//!   `POST /api/rally/local-presets/probe` `{providerId, modelId?, firstToken?}` → `{endpoint,
//!   reachable, pingMs?, firstTokenMs?, modelFound?, message}` timing the local endpoint only.
//! * `GET  /api/rally/factory/snapshot` → `{"tasks": [{key, root, slug, directory, branch, created, createdBy, teamTasks?}],
//!   "claims": [{key, root, path, owner, sessionID, expires}], "teamBoards": [{rootSessionID, generationID, status,
//!   revision, tasks, claims, messages}]}`
//! * `POST /api/rally/project` `{"name"?, "path", "mode": "existing"|"create", "gitInit"?, "gitUrl"?}` → the
//!   opened/created project in the same shape as one `GET /api/project` item, plus `alreadyExists`,
//!   `directoryExisted`, `createdDirectory` and `directory` (the canonicalised folder that was asked for, which
//!   can differ from `canonical` for a subfolder or a second clone of a known repository). `201` when the
//!   project row is new, `200` when it already existed. There is no `POST /api/project` in the spec surface:
//!   projects otherwise appear implicitly when a session resolves its location, which gave the GUI no way to
//!   add, create or clone a folder — or to learn that the folder was invalid.
//! * `DELETE /api/rally/project/{id}` (optional body `{"excludeFolders": [path, …]}`) →
//!   `{"deletedSessions": n}` — deletes the project row, its worktree rows and every root thread
//!   the project owns (subagent children cascade with their parent, exactly like
//!   `DELETE /api/session/{id}`). Files on disk are never touched. `excludeFolders` names
//!   GUI-local-only project folders the server has no row for: threads inside them belong to
//!   that local project, never to the deleted one, so they survive (re-recorded under `global`
//!   when they were recorded under the deleted id). The shared `global` project is refused
//!   (`400`), an unknown id is a `404`, and a thread that appears under the project while it is
//!   being deleted aborts the project deletion with `409` instead of cascade-deleting silently;
//!   there is no archive-only substitute — archiving a project stays a GUI-local presentation
//!   choice.
//!
//! * Memory: `GET /api/rally/memory/status?path=` → `{path, exists, isVault, noteCount, message}` —
//!   checks a folder on this (control) machine is an Obsidian vault; read-only, counts notes only.
//! * Memory learning loop (opt-in, control machine only; the vault is never copied to an
//!   environment): `GET|PUT /api/rally/memory/config`, `POST /api/rally/memory/search`
//!   (ranked, excerpt-capped retrieval), `GET|POST /api/rally/memory/proposals`,
//!   `POST /api/rally/memory/proposals/{id}/decision` (owner-reviewed write-back), and
//!   `POST /api/rally/memory/session-end` (lesson capture into the same queue).
//! * Environments: `GET /api/rally/environments` → `[{id, name, kind, status, detail?, url?, ssh?,
//!   harnesses?}]` (Local plus the saved `machines.json` entries; a password is never returned),
//!   `POST /api/rally/environments` `{name, ssh?|url?, password?}` → `{environment, test:{ok, tested,
//!   message}}`, `DELETE /api/rally/environments/{name}` → `204` (Local/relay are not deletable).
//! * Working functions are always on by default; there is no feature-toggle
//!   endpoint or Settings page. Opting out is advanced config only.
//! * Sandbox: `GET /api/rally/sandbox` → `{enabled, source, bwrapAvailable, detail, allowedDomains,
//!   deniedDomains, allowLocalPorts, allowSshAgent, autoAllowBash, landlockAvailable}` (the
//!   owner's `features.sandbox` state — on by default, `source` says how — the bubblewrap
//!   self-test and the network policy),
//!   `POST /api/rally/sandbox` `{allowedDomains?, deniedDomains?, allowLocalPorts?,
//!   allowSshAgent?, autoAllowBash?}` writes only the policy to the sandbox store and
//!   returns the same status; activation itself is advanced config only. Blocked hosts surface as
//!   denials for the after-turn approval card: `GET /api/rally/sandbox/denials` →
//!   `{denials: [{id, host, port, command, cwd, workspace, sessionId, createdAt, status}]}`,
//!   `POST /api/rally/sandbox/denials/{id}` `{action: "allow_once"|"always"|"deny", retry?}` →
//!   `{denial, retryShellId?, retryError?}` (retry re-runs the original command sandboxed).
//! * Custom models: `GET /api/rally/custom-models` → `{providers: [{providerId, providerName,
//!   baseUrl, canonicalProviderId?, accountLabel?, hasApiKey, models: [{modelId, name, context?,
//!   output?, tools, imageInput, imageOutput, disabled}]}]}` (the owner's `rally.json` providers
//!   only; a saved API key is never returned, only `hasApiKey`), `GET /api/rally/provider-catalog`
//!   → `{providers: [{providerId, name, baseUrl?, package?, env, models: [{modelId, name,
//!   context?, output?, tools, imageInput, imageOutput, disabled}]}]}` (every catalog
//!   provider/model, for the Add-model picker), `POST /api/rally/custom-models/test`
//!   `{providerId?, baseUrl, apiKey?, modelId?}` → `{ok, status, message, modelFound?,
//!   models: [{modelId, name?}]}` (probes `GET {baseUrl}/models`; `models` is what the endpoint
//!   listed, empty when the probe failed), `PUT /api/rally/custom-models` → the same
//!   `{providers}` list, in two forms: the legacy single-model form `{providerId, providerName,
//!   baseUrl, apiKey?, clearApiKey?, modelId, originalModelId?, name, context?, output?, tools,
//!   imageInput, imageOutput, disabled}` (create/update/rename one model) and the account batch
//!   form `{providerId, providerName, baseUrl, apiKey?, clearApiKey?, canonicalProviderId?,
//!   accountLabel?, package?, models: [{modelId, name?, context?, output?, tools, imageInput,
//!   imageOutput, disabled}], replaceModels?}` (upsert a whole account — one config provider
//!   entry per account, so distinct accounts keep distinct credentials/models; an empty
//!   `baseUrl` with a `canonicalProviderId` inherits the catalog provider's base URL, and an
//!   omitted `package` inherits its package; `replaceModels` deletes existing models the batch
//!   does not list). The key always goes to the credential store, never the config file.
//!   `POST /api/rally/custom-models/delete` `{providerId, modelId}` → the same list (removing a
//!   provider's last model removes the provider and its saved key), and
//!   `POST /api/rally/custom-models/delete-provider` `{providerId}` → the same list (removes the
//!   whole provider entry and its saved keys).
//! * Extensions: `GET /api/rally/extensions` → `{skills: [source], plugins: [entry],
//!   policies: [{action, resource, effect}], configFile, shadowedByJsonc}` (the owner's
//!   `rally.json` only; only schema-valid entries are projected — a plugin entry is a string
//!   or `{package, hasOptions?}` with its options redacted to presence, policies only
//!   `skill.use`/`plugin.use` allow/deny; empty arrays when the file or keys are absent;
//!   `shadowedByJsonc` warns a `rally.jsonc` beside it outranks it at load time),
//!   `POST /api/rally/extensions`
//!   `{kind: "skill"|"plugin", action: "install"|"remove"|"disable"|"enable", value}` →
//!   `{ok, changed, restartRequired, skills, plugins, policies}` (`changed: false` = a
//!   deduplicated no-op, nothing written). Config only: install/remove edit the
//!   `skills[]`/`plugins[]` arrays, disable/enable add/remove a `skill.use`/`plugin.use` deny
//!   policy (wildcard-aware: disable appends a deny unless the effective decision is already
//!   deny, enable appends a winning allow when a wildcard deny would still block); nothing is
//!   downloaded or executed here, so a change takes effect on restart /
//!   next config load (`restartRequired` is always `true`).
//! * Scheduler: `GET|POST /api/rally/scheduler`, `PUT|DELETE /api/rally/scheduler/{id}`,
//!   `POST /api/rally/scheduler/{id}/{pause,resume,run}`, `GET /api/rally/scheduler/{id}/history`
//!   — GUI management over automations (incl. disabled-directory listing, edit, run-now, history).
//!   Create/edit do not settle permission asks unattended: shell/code approval asks surface in
//!   the owner session. Run-now/delete require explicit GUI confirmation client-side.
//! * GitHub panel + worktree lifecycle: `GET /api/rally/github/status`, confirm-gated
//!   `POST /api/rally/github/{push,pr}`, `GET /api/rally/worktree/inspect`, confirm-gated
//!   `POST /api/rally/worktree/{merge,cleanup}` — server shells the user's own `git`/`gh`,
//!   no stored tokens, mutations only after explicit GUI confirmation.
//!
//! These are rally extras, not spec operations: nothing here is generated, and [`crate::router::api_router`] mounts
//! them beside the OpenAPI routes. A server that has no [`RallyApi`] registered answers `501 ServiceUnavailable`
//! (never `404`) because the TUI reads `404`/`501` as "that machine's rally is too old for this" and says so.

use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::error::ApiError;

/// One importable app, as the server's machine sees it. Plain wire data: `rally-server` has no dependency on
/// `rally-core`, so the binary maps its own types onto these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSource {
    pub id: String,
    pub name: String,
    pub path: String,
    pub sessions: u64,
    pub messages: u64,
    pub available: bool,
    /// Why an unavailable source cannot be imported; `None` when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What an import did, counted the same way the CLI counts it: `skipped_*` are rows that were already present,
/// never rows that were invented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub imported_sessions: u64,
    pub skipped_sessions: u64,
    pub imported_messages: u64,
    pub skipped_messages: u64,
    pub skipped_events: u64,
}

/// One assistant message's recorded usage, as the server's machine sees it. Plain wire data for the same reason as
/// [`ImportSource`]: `rally-server` does not depend on `rally-core`, so the binary maps its own types onto these.
///
/// The field names mirror `rally_core::provider_usage::UsageRecord` on the wire: the ids keep upstream's `ID`
/// suffix (`providerID`, not `providerId`), so the TUI's wire type and the CLI's JSON agree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecordRow {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    #[serde(rename = "modelID")]
    pub model_id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    /// When the message was created, epoch ms: the daily/hourly chart buckets on it.
    pub time_created: i64,
    pub tokens: UsageTokensRow,
    pub cost: f64,
    /// Only set when the caller could attribute a row to one credential; `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_label: Option<String>,
}

/// Token totals of one record, shaped like the store's `tokens` object (`reasoning` separate from `output`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTokensRow {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache: UsageCacheRow,
}

/// Cache reads/writes of one record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCacheRow {
    pub read: u64,
    pub write: u64,
}

/// One task worktree record from the factory floor. Only the fields the read-only view needs: no credentials,
/// config or arbitrary kv rows ever reach this wire type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryTaskRow {
    /// `subagent-task:<root>:<slug>`, the kv key this row came from.
    pub key: String,
    pub root: String,
    pub slug: String,
    pub directory: String,
    pub branch: String,
    /// Epoch ms the worktree was registered.
    pub created: i64,
    pub created_by: String,
    /// Root-scoped collaboration task rows. Older implementations may omit the projection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team_tasks: Vec<FactoryBoardTaskRow>,
}

/// Minimal read-only task projection for the factory view. Lifecycle/status strings are preserved
/// verbatim; the server does not infer success or a review pass from absent findings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryBoardTaskRow {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(rename = "ownerSessionID", alias = "ownerSession", default)]
    pub owner_session_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<u64>,
    #[serde(default)]
    pub write_scopes: Vec<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub review: Option<FactoryReviewRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryReviewRow {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub findings: Vec<FactoryReviewFindingRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryReviewFindingRow {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub summary: String,
    #[serde(rename = "reviewerSessionID", alias = "reviewerSessionId", default)]
    pub reviewer_session_id: Option<String>,
}

/// One persisted collaboration generation, including a board that has no task worktree row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryTeamBoardRow {
    pub root_session_id: String,
    pub generation_id: String,
    pub status: String,
    pub revision: u64,
    #[serde(default)]
    pub tasks: Vec<FactoryBoardTaskRow>,
    #[serde(default)]
    pub claims: Vec<FactoryTeamClaimRow>,
    /// Delivery evidence for this generation's directed messages.
    #[serde(default)]
    pub messages: Vec<FactoryTeamMessageRow>,
}

/// One directed team message's durable delivery evidence.
///
/// The states come from rows that already exist in rally's own database and are never upgraded:
/// `queued`/`steered` while the message is still in the recipient's inbox (the stored delivery
/// mode), and `delivered` once the inbox row has been materialized into the recipient's transcript.
/// A message with no surviving row is simply absent; the projection never infers success.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryTeamMessageRow {
    /// Inbox/message id; the same id the send tool returns as `messageID`.
    pub id: String,
    #[serde(rename = "senderSessionID", default)]
    pub sender_session_id: String,
    #[serde(rename = "targetSessionID", default)]
    pub target_session_id: String,
    /// `queued` | `steered` | `delivered`.
    pub state: String,
    /// Epoch ms the message was enqueued or delivered.
    pub created: i64,
}

/// Allowlisted live claim projection scoped to one generation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryTeamClaimRow {
    pub path: String,
    pub owner: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub expires: u64,
    #[serde(default)]
    pub task_id: Option<u64>,
}

/// One live path claim from the factory floor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryClaimRow {
    /// `subagent-claim:<root>:<path>`, the kv key this row came from.
    pub key: String,
    pub root: String,
    pub path: String,
    pub owner: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    /// Epoch ms after which the claim is no longer held.
    pub expires: u64,
}

/// `{"tasks": [...], "claims": [...], "teamBoards": [...]}` — the read-only floor's view of one server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactorySnapshot {
    pub tasks: Vec<FactoryTaskRow>,
    pub claims: Vec<FactoryClaimRow>,
    /// Persisted collaboration boards, independent of whether a worktree task row exists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team_boards: Vec<FactoryTeamBoardRow>,
}

/// How `POST /api/rally/project` should treat `path`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectCreateMode {
    /// The folder must already exist; register/open it as a project.
    Existing,
    /// Create the folder (its parent must exist), or clone `gitUrl` into it. A folder that already
    /// exists is opened as-is and reported through `directoryExisted`, never emptied or overwritten.
    Create,
}

/// The body of `POST /api/rally/project`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateRequest {
    /// Display name to persist; omitted/blank keeps any name the project already has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Absolute folder path on the server's machine. Relative paths are a `400`, never resolved
    /// against the server's working directory.
    pub path: String,
    pub mode: ProjectCreateMode,
    /// Run `git init` in the folder. Only ever when explicitly requested; ignored when cloning
    /// (a clone is already a repository).
    #[serde(default)]
    pub git_init: bool,
    /// Clone this repository into `path` (create mode only). `https`/`ssh`/`git` URLs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_url: Option<String>,
}

/// What `POST /api/rally/project` did, beside the project row itself.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectCreateOutcome {
    /// The project in the `GET /api/project` item shape (`id`, `canonical`, `vcs?`, `name?`, …).
    pub project: serde_json::Value,
    /// The project row (same identity or same canonical directory) was already registered:
    /// nothing was duplicated, the existing row is returned.
    pub already_exists: bool,
    /// Create mode found the folder already on disk and opened it instead of creating it.
    pub directory_existed: bool,
    /// This call created the folder (or cloned into it).
    pub created_directory: bool,
    /// The canonicalised folder that was asked for. Differs from the project's `canonical` when a
    /// subfolder of a repository was added or a known repository was cloned a second time; callers
    /// scope new sessions to this directory.
    pub directory: String,
}


/// The optional body of `DELETE /api/rally/project/{id}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectDeleteRequest {
    /// Folders of GUI-local-only projects (no server row). A thread inside
    /// one of these belongs to that local project in the sidebar, so the
    /// backend must not count or delete it as the target's. Absolute paths
    /// only; the backend validates and caps the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_folders: Vec<String>,
}

/// What `DELETE /api/rally/project/{id}` did. `deletedSessions` counts the
/// root threads removed; their subagent children cascade with them and are
/// not counted separately, so the number matches the confirm dialog's
/// "N threads will be deleted".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleteOutcome {
    pub deleted_sessions: u64,
}

/// How an environment is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentKind {
    Local,
    Ssh,
    Url,
    Relay,
}

/// What the server last knew about an environment's reachability. `available`
/// means configured and selectable but not probed; `unknown` means there was
/// nothing to probe (an SSH host, or a relay device with no address).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentStatus {
    Connected,
    Available,
    Offline,
    Unknown,
}

/// One selectable environment. Plain wire data; never carries a password —
/// the saved credential stays in `machines.json` on the server's machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentInfo {
    pub id: String,
    pub name: String,
    pub kind: EnvironmentKind,
    pub status: EnvironmentStatus,
    /// Human-readable address/state line (`http://10.0.0.4:4096`, `ssh laptop`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// A `rally serve` already listening here (kind `url` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// SSH alias/host (kind `ssh` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    /// Agent CLIs the environment reported, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
}

/// `GET /api/rally/sandbox`: the owner's `features.sandbox` state (on by default;
/// `source` is `default` | `config` | `env`, legacy `experimental.sandbox` still read),
/// whether the bubblewrap jail actually works on this machine (cached self-test),
/// a human-readable detail line (version/proc mode, or why it is unavailable), and the network
/// policy the jail's proxy enforces. The policy fields default when absent so a status written
/// by an older server still decodes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatus {
    pub enabled: bool,
    /// How `enabled` was decided: `default` (on, loud fallback where bubblewrap is
    /// unavailable), `config` (explicit in the owner's file; `true` is fail-closed),
    /// or `env` (`RALLY_FLAGS`). Defaults for payloads from older servers.
    #[serde(default = "default_sandbox_source")]
    pub source: String,
    pub bwrap_available: bool,
    pub detail: String,
    /// Exact hosts (`api.example.com`) or wildcards (`*.example.com`) the proxy lets through.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Hosts refused even when an allowed pattern would match.
    #[serde(default)]
    pub denied_domains: Vec<String>,
    /// Localhost ports sandboxed commands may reach (dev servers); empty = none.
    #[serde(default)]
    pub allow_local_ports: Vec<u16>,
    /// Pass the owner's SSH agent socket into the jail (git-over-SSH).
    #[serde(default)]
    pub allow_ssh_agent: bool,
    /// Skip the shell permission prompt for commands that run inside the jail.
    #[serde(default)]
    pub auto_allow_bash: bool,
    /// The kernel offers Landlock (the jail's second wall) on this machine.
    #[serde(default)]
    pub landlock_available: bool,
}

fn default_sandbox_source() -> String {
    "default".to_string()
}

/// The body of `POST /api/rally/sandbox`: every field optional, only the present ones change.
/// Activation is deliberately absent: the sandbox is always on by default and opting out is
/// advanced config only. Present fields replace the matching policy field in the sandbox store. Domains are exact hosts or `*.domain` (no
/// scheme, port or path); ports are `1..=65535` — anything else is a typed `400`, and nothing
/// is persisted when validation fails. Ports decode as `u32` so an out-of-range value gets
/// that typed error instead of a bare decode failure.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SandboxUpdateRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denied_domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_local_ports: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_ssh_agent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_allow_bash: Option<bool>,
}

/// One host a sandboxed command tried to reach and the proxy refused, queued for the owner's
/// after-turn approval card (`GET /api/rally/sandbox/denials`).
///
/// Scoping: every agent runs its own sandbox instance (its session + worktree), and a denial
/// belongs to exactly that instance — `sessionId` and `workspace` name it, so the card can
/// show whose command was refused and where. An approval is scoped to that session/host pair;
/// resolving a denial can never widen another (child) session's jail, and a retry re-runs
/// only inside this denial's own `workspace`/`sessionId` scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDenial {
    pub id: String,
    pub host: String,
    pub port: u16,
    /// The exact command that was refused, so an allow can re-run it verbatim.
    pub command: String,
    pub cwd: String,
    /// The jail's writable workspace the command ran (and a retry re-runs) in.
    pub workspace: String,
    /// The session whose command was refused, when known.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Epoch ms the refusal was recorded.
    pub created_at: u64,
    /// `pending` until the owner decides, then the recorded decision.
    pub status: String,
}

/// The body of `POST /api/rally/sandbox/denials/{id}`. Deliberately closed
/// (`deny_unknown_fields`): the caller names only the decision — host, workspace and session
/// come from the recorded denial, never from the request, so an approval cannot be re-scoped
/// onto another agent's sandbox instance or widened beyond the refused host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SandboxDenialResolveRequest {
    /// `allow_once` (this session), `always` (persist to policy) or `deny`.
    pub action: String,
    /// Re-run the original command sandboxed after an allow. Absent means retry (the card's
    /// "Allow once" exists to retry); `false` records the decision without re-running.
    /// Ignored for `deny` — a denied command never re-runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<bool>,
}

/// What resolving a denial did: the denial as recorded after the decision, plus the retry
/// shell's id when one was started, or why the retry could not start. A failed retry is data,
/// not an error response — the decision itself still landed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDenialResolveOutcome {
    pub denial: SandboxDenial,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_shell_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_error: Option<String>,
}

/// One projected `policies[]` entry (`GET /api/rally/extensions`): only schema-valid
/// `skill.use`/`plugin.use` statements with an `allow`/`deny` effect are projected.
/// Other policies (provider/tool/…) and malformed entries stay in the file untouched
/// and are never returned or edited by this endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPolicy {
    pub action: String,
    pub resource: String,
    pub effect: String,
}

/// `GET /api/rally/extensions`: the skills/plugins configuration of the owner's own
/// `rally.json`, projected to schema-valid entries only — skill sources (`skills[]`
/// strings, the `{paths, urls}` object form flattened), plugin entries (legacy `plugin[]`
/// folded in first, then `plugins[]`; each a string or `{package, hasOptions?}` — options
/// themselves are never returned, they can hold secrets) and `skill.use`/`plugin.use`
/// allow/deny policies. Schema-invalid entries are dropped from the projection but
/// preserved verbatim in the file by writes. Empty arrays when the file or a key is
/// absent. `configFile` is the file read/written; `shadowedByJsonc` is true when a
/// `rally.jsonc` beside it exists and outranks it at load time, so the GUI can warn
/// that these entries may not be the ones in effect.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtensionsState {
    pub skills: Vec<String>,
    pub plugins: Vec<serde_json::Value>,
    pub policies: Vec<ExtensionPolicy>,
    pub config_file: String,
    pub shadowed_by_jsonc: bool,
}

/// The body of `POST /api/rally/extensions`. `kind` is `skill` or `plugin`; `action` is
/// `install` (append to `skills[]`/`plugins[]`, deduplicated), `remove` (delete the
/// matching config entry only — no `-value` marker is written), `disable` (append a
/// `skill.use`/`plugin.use` deny policy for `value`, unless the effective — wildcard-aware —
/// decision is already deny) or `enable` (remove the exact deny, appending a winning allow
/// when a wildcard deny in `policies[]` would still block `value`).
/// `value` is a skill source/id or a plugin npm name/path, stored only as a JSON string
/// (never passed to a shell): non-empty, length-capped, no control characters — spaces,
/// backslashes and URL `?`/`#` are allowed so existing path/URL entries stay manageable.
/// For disable/enable it is a policy resource, so wildcard `*`/`?` are refused. Anything
/// refused is a typed `400` and the config file is left untouched. Fields default to
/// empty so a missing field gets that
/// same typed error instead of a bare decode failure.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtensionsUpdateRequest {
    pub kind: String,
    pub action: String,
    pub value: String,
}

/// The answer of `POST /api/rally/extensions`: the resulting state, flattened beside `ok`,
/// `changed` and `restartRequired`. `changed` is `false` for a deduplicated no-op (already
/// installed, not present to remove, already effectively disabled/enabled) — nothing was
/// written. The write is config-only (nothing is installed or executed), so it takes effect
/// on restart / next config load — `restartRequired` is always `true`, including for a
/// no-op, so the GUI can say so uniformly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionsUpdateOutcome {
    pub ok: bool,
    /// Whether the config file was actually written (`false` = deduplicated no-op).
    #[serde(default)]
    pub changed: bool,
    pub restart_required: bool,
    #[serde(flatten)]
    pub state: ExtensionsState,
}

/// The body of `POST /api/rally/environments`: exactly one of `ssh`/`url`.
/// `password` is write-only — it is stored in `machines.json` and never
/// echoed back (including through `Debug`).
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentCreateRequest {
    pub name: String,
    #[serde(default)]
    pub ssh: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl std::fmt::Debug for EnvironmentCreateRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvironmentCreateRequest")
            .field("name", &self.name)
            .field("ssh", &self.ssh)
            .field("url", &self.url)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// The honest result of checking a just-saved environment. `tested: false`
/// (SSH) means no check ran — `ok` is then false without claiming failure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentTest {
    pub ok: bool,
    pub tested: bool,
    pub message: String,
}

/// What `POST /api/rally/environments` did: the saved environment (no
/// password) plus its connection test.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentCreateOutcome {
    pub environment: EnvironmentInfo,
    pub test: EnvironmentTest,
    /// The entry was new (handler answers `201`); an upsert answers `200`.
    #[serde(skip)]
    pub created: bool,
}


/// What `GET /api/rally/memory/status` found at a folder on the control
/// machine. Read-only: existence, Obsidian-vault shape (`.obsidian/`),
/// and a Markdown note count. No note contents ever leave through here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryVaultStatus {
    pub path: String,
    pub exists: bool,
    pub is_vault: bool,
    pub note_count: u64,
    /// True when counting stopped at the walk cap (count is a floor).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    pub message: String,
}


/// Server-enforced memory preferences, persisted on the control machine
/// (`memory.json` in rally's config dir) — never localStorage-only, so a
/// client cannot grant itself access. Everything defaults **off**: the
/// learning loop is opt-in per capability and per environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryConfig {
    pub vault_path: String,
    pub retrieval_enabled: bool,
    pub writeback_enabled: bool,
    pub lesson_capture_enabled: bool,
    /// environment id (saved machine name) → may query/propose via control.
    pub environment_access: std::collections::BTreeMap<String, bool>,
    /// Recency half-life for retrieval ranking, days (clamped 7..=730).
    pub decay_half_life_days: u32,
    /// Pending proposals expire after this many days (clamped 1..=180).
    pub proposal_ttl_days: u32,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            vault_path: String::new(),
            retrieval_enabled: false,
            writeback_enabled: false,
            lesson_capture_enabled: false,
            environment_access: Default::default(),
            decay_half_life_days: 180,
            proposal_ttl_days: 30,
        }
    }
}

/// `POST /api/rally/memory/search` body. `environment_id` absent/`local`
/// means a session on the control machine; any other id must be a saved
/// environment the owner enabled in [`MemoryConfig::environment_access`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemorySearchRequest {
    pub query: String,
    pub environment_id: Option<String>,
    pub limit: Option<u32>,
    pub include_superseded: bool,
}

/// One ranked retrieval hit. Excerpts are capped server-side and there is
/// no bulk-export route: an environment receives answers, never the vault.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHit {
    /// Vault-relative note path.
    pub path: String,
    pub title: String,
    pub excerpt: String,
    pub score: f64,
    pub modified_ms: i64,
    /// Recency factor in `0..=1` already folded into `score`.
    pub decay: f64,
    /// Human-readable ranking reasons (title match, phrase, recency…).
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchResult {
    pub hits: Vec<MemoryHit>,
    pub scanned: u64,
    pub truncated: bool,
}

/// A proposed vault change. Nothing here has landed in the vault; only an
/// owner `approve` decision writes, jailed to the vault, with a base-hash
/// conflict check when appending to an existing note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryProposalInput {
    pub environment_id: Option<String>,
    pub session_id: Option<String>,
    /// `lesson` (session-end capture) or `note`.
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Vault-relative `.md` target; absent → `Inbox/Agent lessons/<slug>.md`.
    pub target_path: Option<String>,
    pub evidence: Vec<String>,
    /// Hash of the target note the proposer read; mismatch at approval is a
    /// conflict, never a silent overwrite.
    pub base_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryProposal {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub target_path: String,
    pub environment_id: Option<String>,
    pub session_id: Option<String>,
    pub evidence: Vec<String>,
    /// `pending | approved | rejected | expired | conflict`.
    pub status: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// Pending proposals that overlap this one (same target / near-duplicate
    /// title). Approving a conflicted proposal needs `force: true`.
    pub conflict_with: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
}

/// `GET /api/rally/memory/proposals`: the review queue plus the audit tail.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryQueue {
    pub proposals: Vec<MemoryProposal>,
    pub recently_saved: Vec<MemoryProposal>,
}

/// Owner decision on one proposal.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryDecisionRequest {
    /// `approve` or `reject`.
    pub decision: String,
    pub note: Option<String>,
    /// Approve despite a flagged overlap with another pending proposal.
    pub force: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryLessonInput {
    pub title: String,
    pub body: String,
    pub evidence: Vec<String>,
    pub target_path: Option<String>,
}

/// Session-end lesson capture. Hook-friendly: when capture is off (the
/// default) or the environment has no memory access, this answers
/// `enabled: false` with reasons instead of erroring the session teardown.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemorySessionEndRequest {
    pub environment_id: Option<String>,
    pub session_id: Option<String>,
    pub summary: Option<String>,
    pub lessons: Vec<MemoryLessonInput>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySessionEndResult {
    pub enabled: bool,
    pub created: Vec<MemoryProposal>,
    pub skipped: Vec<String>,
}

/// One model of a custom provider (`GET /api/rally/custom-models`). Plain wire data; the
/// capability flags are the model's effective values (config defaults applied server-side).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModelInfo {
    pub model_id: String,
    pub name: String,
    /// `limit.context`, when the config declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    /// `limit.output`, when the config declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    pub tools: bool,
    pub image_input: bool,
    pub image_output: bool,
    pub disabled: bool,
}

/// One provider declared in the owner's `rally.json`. Never carries the API key itself —
/// `has_api_key` only says one is saved (credential store, `env`, or a legacy
/// `settings.apiKey` the next save migrates into the store).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomProviderInfo {
    pub provider_id: String,
    pub provider_name: String,
    /// `settings.baseURL`; empty when the config entry declares none (a canonical account
    /// inheriting the catalog provider's base URL).
    pub base_url: String,
    /// `canonical`: the catalog provider this entry is an account of, when declared. The
    /// catalog inherits that provider's package/settings/model metadata for listed models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_provider_id: Option<String>,
    /// `rallyAccountLabel`: the owner's label for this account (e.g. "Account 1"), when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    pub has_api_key: bool,
    pub models: Vec<CustomModelInfo>,
}

/// One model of a catalog provider (`GET /api/rally/provider-catalog`): the catalog's own
/// metadata, shaped like [`CustomModelInfo`] so the picker can feed it straight into a batch
/// save. `disabled` is the catalog's `!enabled`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalogModel {
    pub model_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    pub tools: bool,
    pub image_input: bool,
    pub image_output: bool,
    pub disabled: bool,
}

/// One catalog provider (`GET /api/rally/provider-catalog`): every service the Add-model
/// picker can offer. `base_url`/`package` are the catalog defaults an account inherits when
/// it does not override them; `env` names the environment variables a key may come from
/// (names only, never values).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalogProvider {
    pub provider_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub env: Vec<String>,
    pub models: Vec<ProviderCatalogModel>,
}

/// One model an endpoint listed in its `/models` answer (the `models` of a
/// [`CustomModelTestResult`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub model_id: String,
    /// The endpoint's display name (`name`/`display_name`), when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One model entry of a batch save (`models` in [`CustomModelSaveRequest`]). An absent
/// `name` keeps the existing entry's name, or falls back to `model_id` for a new model.
/// Omitted capability flags take the catalog defaults (tools and image input on, image
/// output off), like a config entry that declares none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomModelInput {
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    #[serde(default = "default_true")]
    pub tools: bool,
    #[serde(default = "default_true")]
    pub image_input: bool,
    pub image_output: bool,
    pub disabled: bool,
}

fn default_true() -> bool {
    true
}

impl Default for CustomModelInput {
    fn default() -> Self {
        Self {
            model_id: String::new(),
            name: None,
            context: None,
            output: None,
            tools: true,
            image_input: true,
            image_output: false,
            disabled: false,
        }
    }
}

/// The body of `POST /api/rally/custom-models/test`. `api_key` is a freshly typed key to probe
/// with; absent/empty means "use the saved key for `provider_id`" (or no key at all).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomModelTestRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    pub base_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

/// The answer of `POST /api/rally/custom-models/test`: a probe outcome, not an HTTP error —
/// an unreachable or rejecting endpoint is `ok: false` with the reason in `message`.
/// `status` is the endpoint's HTTP status, or `0` when no response arrived. `message` never
/// contains the API key or the endpoint's response body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModelTestResult {
    pub ok: bool,
    pub status: u16,
    pub message: String,
    /// Whether `modelId` was in the endpoint's model list; absent when no model was asked
    /// about or the list could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_found: Option<bool>,
    /// The models the endpoint listed; empty when the probe failed or the list could not
    /// be read.
    #[serde(default)]
    pub models: Vec<DiscoveredModel>,
}

/// The body of `PUT /api/rally/custom-models`, in two forms. Legacy single-model: create or
/// update one model (and its provider) from `model_id`/`name`/…; `original_model_id` renames
/// an existing model to `model_id`. Account batch: when `models` is present (even empty) the
/// batch is upserted as the provider's model list and the single-model fields are ignored;
/// `replace_models` additionally deletes existing models the batch does not list. Either way
/// a blank/absent `api_key` keeps the saved key, `clear_api_key` removes it, and sending both
/// is a `400`.
///
/// Account fields are tri-state: absent leaves the config leaf alone, an empty string removes
/// it, a value writes it. `canonical_provider_id` writes `canonical` (the catalog provider
/// this entry is an account of); `account_label` writes `rallyAccountLabel` and labels the
/// stored credential; `package` writes the provider package. An empty `base_url` is allowed
/// only when a canonical provider is in effect (sent, or already in the config): it removes
/// any `settings.baseURL` override so the catalog base URL is inherited. Likewise an absent
/// `package` with a canonical provider in effect removes any package override; without one
/// the legacy OpenAI-compatible package is written.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomModelSaveRequest {
    pub provider_id: String,
    pub provider_name: String,
    pub base_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_api_key: Option<bool>,
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_model_id: Option<String>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    pub tools: bool,
    pub image_input: bool,
    pub image_output: bool,
    pub disabled: bool,
    /// Catalog provider this entry is an account of; see the type doc for the tri-state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_provider_id: Option<String>,
    /// The owner's label for this account (e.g. "Account 1"); tri-state like above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    /// Provider package override; tri-state like above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Batch model list; present (even empty) selects the account batch form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<CustomModelInput>>,
    /// With `models`: delete existing models the batch does not list.
    pub replace_models: bool,
}

/// The body of `POST /api/rally/custom-models/delete`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomModelDeleteRequest {
    pub provider_id: String,
    pub model_id: String,
}

/// The body of `POST /api/rally/custom-models/delete-provider`: remove the whole provider
/// entry (one account) and its saved keys.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomProviderDeleteRequest {
    pub provider_id: String,
}

/// Requests carrying an API key must never print it, even in a stray `{:?}`.
impl std::fmt::Debug for CustomModelTestRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomModelTestRequest")
            .field("provider_id", &self.provider_id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model_id", &self.model_id)
            .finish()
    }
}

impl std::fmt::Debug for CustomModelSaveRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomModelSaveRequest")
            .field("provider_id", &self.provider_id)
            .field("provider_name", &self.provider_name)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("clear_api_key", &self.clear_api_key)
            .field("model_id", &self.model_id)
            .field("original_model_id", &self.original_model_id)
            .field("name", &self.name)
            .field("context", &self.context)
            .field("output", &self.output)
            .field("tools", &self.tools)
            .field("image_input", &self.image_input)
            .field("image_output", &self.image_output)
            .field("disabled", &self.disabled)
            .field("canonical_provider_id", &self.canonical_provider_id)
            .field("account_label", &self.account_label)
            .field("package", &self.package)
            .field("models", &self.models)
            .field("replace_models", &self.replace_models)
            .finish()
    }
}

/// Scheduler list: every automation plus per-directory `experimental.automations` state,
/// so the GUI can explain disabled directories instead of hiding their schedules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerList {
    pub automations: Vec<serde_json::Value>,
    pub directories: Vec<SchedulerDirectory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerDirectory {
    pub directory: String,
    pub enabled: bool,
    pub exists: bool,
}

/// One held-back executable/loosening definition in a workspace-trust
/// prompt. `detail` is display-safe and secret-masked by the backend
/// (local MCP command contents never appear, remote URLs reduce to
/// scheme+host); the client still renders it as inert text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustHeld {
    /// `mcp | plugin | skill | agent | command | permission | features | shell | …`
    pub kind: String,
    pub detail: String,
}

/// An unapproved workspace's trust prompt: what would run/loosen if the
/// owner trusts it, bound to the exact `fingerprint` of those
/// definitions. Granting must send this fingerprint back; a changed
/// definition set re-prompts instead of inheriting the approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustPrompt {
    /// Display-safe workspace path (control/bidi characters stripped).
    pub workspace: String,
    pub fingerprint: String,
    pub held: Vec<WorkspaceTrustHeld>,
    /// Hashing bound hit: cannot be approved, stays held. The GUI must
    /// say so instead of offering a Trust button that loops.
    #[serde(default)]
    pub truncated: bool,
}

/// `GET /api/rally/workspace-trust?directory=` and the answer of
/// grant/revoke: `trusted: true` with no prompt when the current
/// definitions are approved (or nothing executable exists), otherwise
/// the prompt the GUI must show before anything held can run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustState {
    pub directory: String,
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<WorkspaceTrustPrompt>,
}

/// Body of `POST /api/rally/workspace-trust/grant`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustGrantRequest {
    pub directory: String,
    /// The fingerprint from the prompt the owner reviewed.
    pub fingerprint: String,
}

/// Body of `POST /api/rally/workspace-trust/revoke`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustRevokeRequest {
    pub directory: String,
}

/// One trusted workspace in `GET /api/rally/workspace-trust/list`
/// (Settings → Permissions revoke list).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTrustListEntry {
    /// Display-safe workspace path.
    pub workspace: String,
    /// Canonical directory, for the revoke call.
    pub directory: String,
    /// First 12 chars of the approved fingerprint (display only).
    pub fingerprint_prefix: String,
}

/// The operations, implemented by the binary (`rally-backend`), not by the generated [`crate::Backend`].
///
/// Errors are plain strings: the handler serves them as `500 ImportFailed{message}`, which the TUI shows as the
/// reason an import could not start (an unavailable source, an unreadable database, …).
#[async_trait]
pub trait RallyApi: Send + Sync + 'static {
    /// Every known source on this machine, present or not (an unavailable one carries its reason).
    async fn import_sources(&self) -> Result<Vec<ImportSource>, String>;
    /// Import `source` (`opencode`, `codex`, `claude`) into this machine's rally database.
    async fn import_run(&self, source: &str) -> Result<ImportSummary, String>;
    /// Recorded usage from this machine's database in `[from, to)`, read per assistant message.
    ///
    /// The TUI cannot open the database (it may be talking to another machine), so the range totals it draws must
    /// come from the server: a session's own token total is its whole lifetime, not the selected range.
    async fn usage_records(&self, from: Option<i64>, to: i64) -> Result<Vec<UsageRecordRow>, String>;
    /// Passive provider health from this machine's registry (`GET /api/rally/provider-health`).
    /// Sanitized labels/states/kinds only. Default answers `501`.
    async fn provider_health(&self) -> Result<ProviderHealth, ApiError> {
        Err(unsupported(UNSUPPORTED_PROVIDER_HEALTH))
    }
    /// Owner action on one health row (`POST /api/rally/provider-health/action`):
    /// clear cooldown, retry now, or a manual provider probe. Default answers `501`.
    async fn provider_health_action(
        &self,
        _request: ProviderHealthActionRequest,
    ) -> Result<ProviderHealthActionOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_PROVIDER_HEALTH))
    }
    /// Read-only snapshot of task worktrees and live path claims on this machine. Additive: implementations that do
    /// not override it are still valid and answer `501` through the route's "unregistered" check only when the
    /// whole trait is absent; the built-in default returns an empty snapshot for older impls.
    async fn factory_snapshot(&self) -> Result<FactorySnapshot, String> {
        Ok(FactorySnapshot::default())
    }
    /// Open/create/clone a project folder on this machine and persist it (`POST /api/rally/project`).
    ///
    /// Unlike the import/usage operations, failures are typed [`ApiError`]s with honest statuses —
    /// `400` for a relative/invalid path or clone URL, `404` for a missing folder, `409` when a file
    /// sits where the folder should be — because the caller is a form that shows the message inline.
    /// The default answers `501`, like a server with no [`RallyApi`] at all.
    async fn create_project(&self, _request: ProjectCreateRequest) -> Result<ProjectCreateOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_PROJECT))
    }
    /// Delete a project and every thread it owns (`DELETE /api/rally/project/{id}`).
    ///
    /// Ownership mirrors the GUI sidebar: a root thread belongs to the project
    /// whose folder most specifically contains the thread's directory, else to
    /// the project id recorded on the session. Children cascade through the
    /// same removal as `DELETE /api/session/{id}`. The project and worktree
    /// rows go last; files on disk are never touched. `global` is a typed
    /// `400`, an unknown id a typed `404`. The default answers `501`.
    async fn delete_project(
        &self,
        _id: &str,
        _request: ProjectDeleteRequest,
    ) -> Result<ProjectDeleteOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_PROJECT))
    }
    /// Local plus the saved environments on this machine (`GET /api/rally/environments`).
    /// The default answers `501`, like a server with no [`RallyApi`] at all.
    async fn list_environments(&self) -> Result<Vec<EnvironmentInfo>, ApiError> {
        Err(unsupported(UNSUPPORTED_ENVIRONMENTS))
    }
    /// Save (upsert by name) an environment and test it (`POST /api/rally/environments`).
    async fn create_environment(
        &self,
        _request: EnvironmentCreateRequest,
    ) -> Result<EnvironmentCreateOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_ENVIRONMENTS))
    }
    /// Remove a saved environment by name (`DELETE /api/rally/environments/{name}`).
    /// Local and relay devices are not deletable (`400`).
    async fn delete_environment(&self, _name: &str) -> Result<(), ApiError> {
        Err(unsupported(UNSUPPORTED_ENVIRONMENTS))
    }
    /// Saved local-model presets + applied/previous selection
    /// (`GET /api/rally/local-presets`). Default answers `501`.
    async fn local_presets(&self) -> Result<LocalPresetsState, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// Create/edit one preset (`POST /api/rally/local-presets`), answering
    /// the resulting state. A non-local provider is a typed `400`: a preset
    /// can never route to a cloud or paid provider.
    async fn local_preset_save(
        &self,
        _request: LocalPresetSaveRequest,
    ) -> Result<LocalPresetsState, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// Delete one preset (`DELETE /api/rally/local-presets/{id}`), answering
    /// the resulting state. Deleting the applied preset clears the applied
    /// marker but keeps the recorded previous selection for revert.
    async fn local_preset_delete(&self, _id: &str) -> Result<LocalPresetsState, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// Mark one preset applied, recording the displaced selection
    /// (`POST /api/rally/local-presets/apply`). The client performs the
    /// actual model switch; this records it so it can be reverted.
    async fn local_preset_apply(
        &self,
        _request: LocalPresetApplyRequest,
    ) -> Result<LocalPresetsState, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// Clear the applied marker (`POST /api/rally/local-presets/revert`),
    /// answering the state whose `previousSelection` the client restores.
    async fn local_preset_revert(&self) -> Result<LocalPresetsState, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// Time one local endpoint (`POST /api/rally/local-presets/probe`):
    /// models-list ping, and optionally first-token on a benign 1-token
    /// completion. Local-network endpoints only.
    async fn local_preset_probe(
        &self,
        _request: LocalPresetProbeRequest,
    ) -> Result<LocalPresetProbeResult, ApiError> {
        Err(unsupported(UNSUPPORTED_LOCAL_PRESETS))
    }
    /// The sandbox state (default-on) + bubblewrap availability (`GET /api/rally/sandbox`).
    /// Default answers `501`, like a server with no [`RallyApi`] at all.
    async fn sandbox_status(&self) -> Result<SandboxStatus, ApiError> {
        Err(unsupported(UNSUPPORTED_SANDBOX))
    }
    /// Write only the network policy in the sandbox store (`POST /api/rally/sandbox`),
    /// answering the resulting status. Activation is advanced config only; an explicit
    /// config enable without bubblewrap refuses shell commands (fail-closed), while the
    /// default-on state falls back loudly. Invalid domains/ports are a typed `400`.
    async fn sandbox_update(&self, _request: SandboxUpdateRequest) -> Result<SandboxStatus, ApiError> {
        Err(unsupported(UNSUPPORTED_SANDBOX))
    }
    /// Hosts sandboxed commands were refused, for the approval card
    /// (`GET /api/rally/sandbox/denials`). Default answers `501`.
    async fn sandbox_denials(&self) -> Result<Vec<SandboxDenial>, ApiError> {
        Err(unsupported(UNSUPPORTED_SANDBOX))
    }
    /// Record the owner's decision on one denial (`POST /api/rally/sandbox/denials/{id}`),
    /// re-running the original command sandboxed on an allow unless told not to. Unknown id
    /// is `404`, an unknown action `400`. Default answers `501`.
    async fn sandbox_denial_resolve(
        &self,
        _id: &str,
        _request: SandboxDenialResolveRequest,
    ) -> Result<SandboxDenialResolveOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_SANDBOX))
    }
    /// Skills/plugins/policies as configured in the owner's `rally.json`
    /// (`GET /api/rally/extensions`). Default answers `501`, like a server with no
    /// [`RallyApi`] at all.
    async fn extensions_get(&self) -> Result<ExtensionsState, ApiError> {
        Err(unsupported(UNSUPPORTED_EXTENSIONS))
    }
    /// Install/remove/disable/enable one skill or plugin in the owner's `rally.json`
    /// (`POST /api/rally/extensions`), answering the resulting state. Config only — nothing
    /// is downloaded or executed; validation failures are typed `400`s and persist nothing.
    /// Default answers `501`.
    async fn extensions_update(
        &self,
        _request: ExtensionsUpdateRequest,
    ) -> Result<ExtensionsUpdateOutcome, ApiError> {
        Err(unsupported(UNSUPPORTED_EXTENSIONS))
    }
    /// Check a folder on this machine as the Obsidian memory vault
    /// (`GET /api/rally/memory/status?path=`). Default answers `501`.
    async fn memory_vault_status(&self, _path: &str) -> Result<MemoryVaultStatus, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Server-enforced memory config (`GET /api/rally/memory/config`).
    async fn memory_config(&self) -> Result<MemoryConfig, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Replace the memory config (`PUT /api/rally/memory/config`, owner GUI).
    async fn memory_config_update(&self, _config: MemoryConfig) -> Result<MemoryConfig, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Ranked, excerpt-capped retrieval (`POST /api/rally/memory/search`).
    async fn memory_search(&self, _request: MemorySearchRequest) -> Result<MemorySearchResult, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// The reviewed write-back queue (`GET /api/rally/memory/proposals`).
    async fn memory_proposals(&self) -> Result<MemoryQueue, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Propose a vault change (`POST /api/rally/memory/proposals`); lands
    /// only after owner approval.
    async fn memory_proposal_create(&self, _input: MemoryProposalInput) -> Result<MemoryProposal, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Owner approve/reject (`POST /api/rally/memory/proposals/{id}/decision`).
    async fn memory_proposal_decide(&self, _id: &str, _request: MemoryDecisionRequest) -> Result<MemoryProposal, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Session-end lesson capture (`POST /api/rally/memory/session-end`).
    async fn memory_session_end(&self, _request: MemorySessionEndRequest) -> Result<MemorySessionEndResult, ApiError> {
        Err(unsupported(UNSUPPORTED_MEMORY))
    }
    /// Providers declared in the owner's `rally.json` (`GET /api/rally/custom-models`), with
    /// `hasApiKey` only — never a key. Default answers `501`.
    async fn custom_models_list(&self) -> Result<Vec<CustomProviderInfo>, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Every catalog provider/model (`GET /api/rally/provider-catalog`), for the Add-model
    /// picker. Default answers `501`.
    async fn provider_catalog(&self) -> Result<Vec<ProviderCatalogProvider>, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Probe `GET {baseUrl}/models` (`POST /api/rally/custom-models/test`). A bad endpoint is
    /// an `ok: false` result; only a malformed request is a typed error. Default `501`.
    async fn custom_models_test(&self, _request: CustomModelTestRequest) -> Result<CustomModelTestResult, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Create/update/rename one custom model (`PUT /api/rally/custom-models`), answering the
    /// resulting provider list. Validation failures are typed `400`s and persist nothing.
    /// Default `501`.
    async fn custom_models_save(&self, _request: CustomModelSaveRequest) -> Result<Vec<CustomProviderInfo>, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Remove one custom model (`POST /api/rally/custom-models/delete`), answering the
    /// resulting provider list. Removing a provider's last model removes the provider and
    /// its saved key. Unknown provider/model is `404`. Default `501`.
    async fn custom_models_delete(&self, _request: CustomModelDeleteRequest) -> Result<Vec<CustomProviderInfo>, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Remove a whole provider entry and its saved keys
    /// (`POST /api/rally/custom-models/delete-provider`), answering the resulting provider
    /// list. Unknown provider is `404`. Default `501`.
    async fn custom_models_delete_provider(
        &self,
        _request: CustomProviderDeleteRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        Err(unsupported(UNSUPPORTED_CUSTOM_MODELS))
    }
    /// Scheduler GUI (`/api/rally/scheduler*`). Default answers `501`.
    async fn scheduler_list(&self) -> Result<SchedulerList, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_create(&self, _body: serde_json::Value) -> Result<serde_json::Value, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_update(&self, _id: &str, _body: serde_json::Value) -> Result<serde_json::Value, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_pause(&self, _id: &str) -> Result<serde_json::Value, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_resume(&self, _id: &str) -> Result<serde_json::Value, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_run(&self, _id: &str) -> Result<serde_json::Value, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_history(&self, _id: &str) -> Result<Vec<serde_json::Value>, ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }
    async fn scheduler_delete(&self, _id: &str) -> Result<(), ApiError> { Err(unsupported(UNSUPPORTED_SCHEDULER)) }

    /// Workspace-trust prompt/state for one directory
    /// (`GET /api/rally/workspace-trust?directory=`). Default `501`.
    async fn workspace_trust_status(&self, _directory: &str) -> Result<WorkspaceTrustState, ApiError> {
        Err(unsupported(UNSUPPORTED_WORKSPACE_TRUST))
    }
    /// Approve exactly the fingerprint the owner reviewed
    /// (`POST /api/rally/workspace-trust/grant`); `409` when the
    /// definitions changed since the prompt. Default `501`.
    async fn workspace_trust_grant(
        &self,
        _request: WorkspaceTrustGrantRequest,
    ) -> Result<WorkspaceTrustState, ApiError> {
        Err(unsupported(UNSUPPORTED_WORKSPACE_TRUST))
    }
    /// Stop trusting a workspace (`POST /api/rally/workspace-trust/revoke`).
    /// Default `501`.
    async fn workspace_trust_revoke(
        &self,
        _request: WorkspaceTrustRevokeRequest,
    ) -> Result<WorkspaceTrustState, ApiError> {
        Err(unsupported(UNSUPPORTED_WORKSPACE_TRUST))
    }
    /// Every trusted workspace (`GET /api/rally/workspace-trust/list`).
    /// Default `501`.
    async fn workspace_trust_list(&self) -> Result<Vec<WorkspaceTrustListEntry>, ApiError> {
        Err(unsupported(UNSUPPORTED_WORKSPACE_TRUST))
    }
}

/// `{"sources": [...]}` — the envelope of `GET /api/rally/import/sources`.
#[derive(Debug, Serialize)]
struct SourcesBody {
    sources: Vec<ImportSource>,
}

/// `{"records": [...]}` — the envelope of `GET /api/rally/usage/records`.
#[derive(Debug, Serialize)]
struct RecordsBody {
    records: Vec<UsageRecordRow>,
}

/// The query of `GET /api/rally/usage/records`: epoch ms, `to` required, `from` optional (all time).
#[derive(Debug, Deserialize)]
struct UsageQuery {
    #[serde(default)]
    from: Option<i64>,
    to: Option<i64>,
}

/// One quota window as already known to the server (`GET /api/rally/provider-health`).
/// Unknown quota is represented by the absence of this object, never by zeroes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuotaWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<f64>,
    /// Where the reading came from (`models-endpoint`, `opencode-console`, …).
    pub source: String,
    /// Epoch ms the reading was taken; `stale` when older than its source TTL.
    pub fetched_at: f64,
    pub stale: bool,
}

/// Scheduler slot/RPM view for one account, when the account scheduler knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSlots {
    pub limit: usize,
    pub in_use: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpm: Option<usize>,
}

/// One provider/account/model health row. Sanitized: labels, state and error *kind* only —
/// never credentials, base URLs or raw provider errors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealthRow {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(rename = "modelID")]
    pub model_id: String,
    /// `ok | rate_limited | quota_exhausted | auth_failed | overloaded | unreachable`.
    pub state: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_ms: Option<f64>,
    pub failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<ProviderQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<ProviderSlots>,
    /// Cold-turn next fallback from the configured chain, when determinable (`provider/model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_fallback: Option<String>,
}

/// The last structured failover switch, sanitized like [`ProviderHealthRow`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFailover {
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub from_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_account: Option<String>,
    pub from_model: String,
    pub to_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_account: Option<String>,
    pub to_model: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<f64>,
}

/// `GET /api/rally/provider-health`: passive health observations from this machine's registry.
/// A cache of observations, not a live guarantee — `generated_at` says when it was read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealth {
    pub generated_at: f64,
    pub records: Vec<ProviderHealthRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_change_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failover: Option<ProviderFailover>,
    /// Configured failover chain entries (`provider/model`, `provider/label/model`), if any.
    #[serde(default)]
    pub chain: Vec<String>,
    pub failover_enabled: bool,
    #[serde(default = "default_true")]
    pub exclusive_chain: bool,
    #[serde(default)]
    pub allowed_providers: Vec<String>,
    #[serde(default)]
    pub free_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_per_million: Option<f64>,
    #[serde(default = "default_true")]
    pub wait_for_reset: bool,
    #[serde(default)]
    pub max_wait_ms: f64,
}
/// The body of `POST /api/rally/provider-health/action`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealthActionRequest {
    /// `clear_cooldown | retry_now | test_provider | resume_wait`.
    pub action: String,
    /// Empty only for `resume_wait`, which names a session instead of a health row.
    #[serde(rename = "providerID", default)]
    pub provider_id: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(rename = "modelID", default)]
    pub model_id: String,
    /// `resume_wait`: the session whose parked retry/quota wait resumes now (Retry now).
    #[serde(rename = "sessionID", default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// The answer of `POST /api/rally/provider-health/action`: what happened, plus fresh health.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealthActionOutcome {
    pub ok: bool,
    pub message: String,
    pub health: ProviderHealth,
}

/// One user-authored local-model preset: a discovered local model (Ollama,
/// LM Studio or vLLM only — never a cloud provider) plus the settings the
/// owner chose for it. `effort` is a catalog variant id the model actually
/// offers; `temperature`/`contextTokens` are recorded preferences the local
/// server may honour — Rally does not claim to apply what the catalog does
/// not report as supported. `template` is normal user-authored system/task
/// text, stored verbatim.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPreset {
    pub id: String,
    pub name: String,
    /// `lmstudio` | `ollama` | `vllm` — the only providers a preset may name.
    pub provider_id: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub template: String,
    pub created_at: f64,
    pub updated_at: f64,
}

/// The model selection a preset apply displaced, recorded so applying is
/// reversible: reverting restores exactly this (empty `defaultModel` =
/// server default).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetSelection {
    #[serde(default)]
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// `GET /api/rally/local-presets`: every saved preset plus which one is
/// applied and the selection it displaced.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetsState {
    pub presets: Vec<LocalPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_selection: Option<LocalPresetSelection>,
}

/// The body of `POST /api/rally/local-presets` (create, or edit when `id`
/// names a saved preset).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetSaveRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub provider_id: String,
    pub model_id: String,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub template: String,
}

/// The body of `POST /api/rally/local-presets/apply`: the client's current
/// selection, recorded verbatim as the revert target.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetApplyRequest {
    pub id: String,
    #[serde(default)]
    pub current_selection: LocalPresetSelection,
}

/// The body of `POST /api/rally/local-presets/probe`: time one local
/// endpoint. `firstToken` additionally sends one benign 1-token completion
/// and measures time to first streamed token.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetProbeRequest {
    pub provider_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub first_token: bool,
}

/// `POST /api/rally/local-presets/probe` answer. Unreachable is a normal
/// result (`reachable: false` + reason), never an invented number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPresetProbeResult {
    pub provider_id: String,
    /// The endpoint that was probed (configured base URL or the default
    /// local origin), so the owner can see exactly where it went.
    pub endpoint: String,
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ping_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_found: Option<bool>,
    pub message: String,
}

/// The body of `POST /api/rally/import`.
#[derive(Debug, Deserialize)]
struct ImportBody {
    source: String,
}

/// Message of a `501` for the import endpoints.
pub const UNSUPPORTED: &str = "This rally server has no import support registered; the import must run on a \
                                server built with rally's chat-history importer";

/// Message of a `501` for `/api/rally/workspace-trust*`.
pub const UNSUPPORTED_WORKSPACE_TRUST: &str = "This rally server cannot manage workspace trust; it must be \
                                       managed on a server built with rally's trust store";

/// Message of a `501` for `/api/rally/usage/records`.
pub const UNSUPPORTED_USAGE: &str = "This rally server has no usage support registered; recorded usage must be \
                                      read on a server built with rally's usage recorder";

/// Message of a `501` for `/api/rally/factory/snapshot`.
pub const UNSUPPORTED_FACTORY: &str = "This rally server has no factory support registered; the factory snapshot \
                                        must be read on a server built with rally's factory reader";

/// Message of a `501` for `POST /api/rally/project` and `DELETE /api/rally/project/{id}`.
pub const UNSUPPORTED_PROJECT: &str = "This rally server cannot manage projects; adding or deleting a project must run on \
                                        a server built with rally's project manager";

/// Message of a `501` for `/api/rally/environments`.
pub const UNSUPPORTED_ENVIRONMENTS: &str = "This rally server cannot manage environments; environments must be \
                                            managed on a server built with rally's environment store";

/// Message of a `501` for `/api/rally/sandbox`.
pub const UNSUPPORTED_SANDBOX: &str = "This rally server cannot manage the shell sandbox; it must be \
                                       managed on a server built with rally's sandbox store";

/// Message of a `501` for `/api/rally/extensions`.
pub const UNSUPPORTED_EXTENSIONS: &str = "This rally server cannot manage skills and plugins; they must be \
                                          managed on a server built with rally's extensions store";

/// Message of a `501` for `GET /api/rally/memory/status`.
pub const UNSUPPORTED_MEMORY: &str = "This rally server cannot check a memory vault; the check must run on \
                                      a server built with rally's memory bridge";

/// Message of a `501` for `/api/rally/custom-models`.
pub const UNSUPPORTED_CUSTOM_MODELS: &str = "This rally server cannot manage custom models; they must be \
                                             managed on a server built with rally's custom-model store";

/// Message of a `501` for `/api/rally/scheduler`.
pub const UNSUPPORTED_SCHEDULER: &str = "This rally server cannot manage the scheduler; it must be \
                                        managed on a server built with rally's automation service";

/// Message of a `501` for `/api/rally/provider-health`.
pub const UNSUPPORTED_PROVIDER_HEALTH: &str = "This rally server cannot report provider health; it must be \
                                               read on a server built with rally's health registry";

/// Message of a `501` for `/api/rally/local-presets`.
pub const UNSUPPORTED_LOCAL_PRESETS: &str = "This rally server cannot manage local-model presets; they must be \
                                             managed on a server built with rally's local-preset store";

fn unsupported(message: &str) -> ApiError {
    ApiError::Typed {
        status: StatusCode::NOT_IMPLEMENTED,
        body: serde_json::json!({ "_tag": "ServiceUnavailable", "message": message }),
    }
}

/// A failure the implementation reported, verbatim: the reason is the useful part ("no sessions in this
/// database"), so it is the message instead of a log reference.
fn failed(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        body: serde_json::json!({ "_tag": "ImportFailed", "message": message.into() }),
    }
}

/// `GET /api/rally/import/sources`.
async fn sources(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED).into_response() };
    match rally.import_sources().await {
        Ok(sources) => crate::router::respond::json(StatusCode::OK, &SourcesBody { sources }),
        Err(e) => failed(e).into_response(),
    }
}

/// `POST /api/rally/import`.
///
/// The body is decoded through `Result<Json<_>, JsonRejection>` so a malformed body is the usual
/// `400 InvalidRequestError` JSON rather than axum's default plain-text rejection.
async fn run(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<ImportBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED).into_response() };
    match rally.import_run(&body.source).await {
        Ok(summary) => crate::router::respond::json(StatusCode::OK, &summary),
        Err(e) => failed(e).into_response(),
    }
}

/// `GET /api/rally/usage/records?from=<epoch ms>&to=<epoch ms>`.
///
/// The query is decoded through `Result<Query<_>, QueryRejection>` for the same reason the import body is: a
/// malformed or missing `to` must be the usual `400 InvalidRequestError` JSON, not axum's plain-text rejection.
/// `to` is required because a range always has an end; `from` absent means all time.
async fn records(
    State(app): State<Arc<App>>,
    query: Result<axum::extract::Query<UsageQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let axum::extract::Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(to) = query.to else { return ApiError::invalid_request("Missing query parameter: to").into_response() };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_USAGE).into_response() };
    match rally.usage_records(query.from, to).await {
        Ok(records) => crate::router::respond::json(StatusCode::OK, &RecordsBody { records }),
        Err(e) => failed(e).into_response(),
    }
}

/// `GET /api/rally/factory/snapshot` — the read-only factory floor: task worktrees and live path claims.
///
/// Only the two `subagent-*` prefixes are read, and only the fields the view renders are sent, so this endpoint can
/// never leak credentials, config or an arbitrary kv row.
async fn factory_snapshot(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_FACTORY).into_response() };
    match rally.factory_snapshot().await {
        Ok(snapshot) => crate::router::respond::json(StatusCode::OK, &snapshot),
        Err(e) => failed(e).into_response(),
    }
}

/// `POST /api/rally/project` — open, create or clone a project folder.
///
/// The project row is the body (the `GET /api/project` item shape); the outcome flags ride beside it
/// so the caller can say "already in your projects" or "the folder already existed" honestly.
/// `201` for a newly registered project, `200` when the row already existed.
async fn create_project(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<ProjectCreateRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_PROJECT).into_response() };
    match rally.create_project(body).await {
        Ok(outcome) => {
            let mut project = match outcome.project {
                serde_json::Value::Object(map) => map,
                // The implementation contract is a project object; anything else is its defect,
                // served as one instead of a malformed success body.
                _ => return failed("project creator returned a non-object project").into_response(),
            };
            project.insert("alreadyExists".into(), outcome.already_exists.into());
            project.insert("directoryExisted".into(), outcome.directory_existed.into());
            project.insert("createdDirectory".into(), outcome.created_directory.into());
            project.insert("directory".into(), outcome.directory.into());
            let status = if outcome.already_exists { StatusCode::OK } else { StatusCode::CREATED };
            crate::router::respond::json(status, &serde_json::Value::Object(project))
        }
        Err(error) => error.into_response(),
    }
}


/// `DELETE /api/rally/project/{id}` — delete the project and its threads.
/// Answers `{"deletedSessions": n}`; files on disk are never touched. The
/// body is optional, but when present it must parse strictly: silently
/// ignoring a malformed `excludeFolders` list would delete threads the
/// caller explicitly asked to keep, so it is a `400`, never a default.
async fn delete_project(
    State(app): State<Arc<App>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let request = if body.is_empty() {
        ProjectDeleteRequest::default()
    } else {
        match serde_json::from_slice::<ProjectDeleteRequest>(&body) {
            Ok(request) => request,
            Err(e) => {
                return ApiError::invalid_request(format!(
                    "Invalid project-delete body: {e}. Expected an excludeFolders list of absolute paths, or no body."
                ))
                .into_response();
            }
        }
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_PROJECT).into_response() };
    match rally.delete_project(&id, request).await {
        Ok(outcome) => crate::router::respond::json(StatusCode::OK, &outcome),
        Err(error) => error.into_response(),
    }
}

/// `GET /api/rally/environments` — a bare array, Local first.
async fn list_environments(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_ENVIRONMENTS).into_response() };
    match rally.list_environments().await {
        Ok(environments) => crate::router::respond::json(StatusCode::OK, &environments),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/environments` — upsert by name, then an honest connection
/// test in the same response. `201` when the entry is new, `200` on upsert.
async fn create_environment(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<EnvironmentCreateRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_ENVIRONMENTS).into_response() };
    match rally.create_environment(body).await {
        Ok(outcome) => {
            let status = if outcome.created { StatusCode::CREATED } else { StatusCode::OK };
            crate::router::respond::json(status, &outcome)
        }
        Err(error) => error.into_response(),
    }
}

/// `DELETE /api/rally/environments/{name}` — removes a saved entry (`204`);
/// Local/relay and unknown names are typed errors, never a silent success.
async fn delete_environment(
    State(app): State<Arc<App>>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_ENVIRONMENTS).into_response() };
    match rally.delete_environment(&name).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
}


/// `GET /api/rally/provider-health` — passive health rows from this machine's registry.
async fn provider_health(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_PROVIDER_HEALTH).into_response() };
    match rally.provider_health().await {
        Ok(health) => crate::router::respond::json(StatusCode::OK, &health),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/provider-health/action` — clear cooldown / retry now / test provider.
async fn provider_health_action(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<ProviderHealthActionRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_PROVIDER_HEALTH).into_response() };
    match rally.provider_health_action(body).await {
        Ok(outcome) => crate::router::respond::json(StatusCode::OK, &outcome),
        Err(error) => error.into_response(),
    }
}

/// `GET /api/rally/local-presets` — saved presets + applied/previous selection.
async fn local_presets(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_presets().await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/local-presets` — create/edit one preset.
async fn local_preset_save(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<LocalPresetSaveRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_preset_save(body).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `DELETE /api/rally/local-presets/{id}` — delete one preset.
async fn local_preset_delete(
    State(app): State<Arc<App>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_preset_delete(&id).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/local-presets/apply` — record a preset as applied.
async fn local_preset_apply(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<LocalPresetApplyRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_preset_apply(body).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/local-presets/revert` — clear the applied marker.
async fn local_preset_revert(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_preset_revert().await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/local-presets/probe` — time one local endpoint.
async fn local_preset_probe(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<LocalPresetProbeRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_LOCAL_PRESETS).into_response() };
    match rally.local_preset_probe(body).await {
        Ok(result) => crate::router::respond::json(StatusCode::OK, &result),
        Err(error) => error.into_response(),
    }
}

/// `GET /api/rally/sandbox` — default-on state plus bubblewrap availability.
async fn sandbox_status(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_SANDBOX).into_response() };
    match rally.sandbox_status().await {
        Ok(status) => crate::router::respond::json(StatusCode::OK, &status),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/sandbox` — write policy only, answer the resulting status.
async fn sandbox_update(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<SandboxUpdateRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_SANDBOX).into_response() };
    match rally.sandbox_update(body).await {
        Ok(status) => crate::router::respond::json(StatusCode::OK, &status),
        Err(error) => error.into_response(),
    }
}

/// `{"denials": [...]}` — the envelope of `GET /api/rally/sandbox/denials`.
#[derive(Debug, Serialize)]
struct DenialsBody {
    denials: Vec<SandboxDenial>,
}

/// `GET /api/rally/sandbox/denials` — refused hosts awaiting (or carrying) the owner's decision.
async fn sandbox_denials(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_SANDBOX).into_response() };
    match rally.sandbox_denials().await {
        Ok(denials) => crate::router::respond::json(StatusCode::OK, &DenialsBody { denials }),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/sandbox/denials/{id}` — allow once / always / deny, with optional retry.
async fn sandbox_denial_resolve(
    State(app): State<Arc<App>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<axum::Json<SandboxDenialResolveRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_SANDBOX).into_response() };
    match rally.sandbox_denial_resolve(&id, body).await {
        Ok(outcome) => crate::router::respond::json(StatusCode::OK, &outcome),
        Err(error) => error.into_response(),
    }
}

/// `GET /api/rally/extensions` — skills/plugins/policies from the owner's `rally.json`.
async fn extensions_get(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_EXTENSIONS).into_response() };
    match rally.extensions_get().await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/extensions` — install/remove/disable/enable one skill or plugin
/// (config only), answering `{ok, changed, restartRequired, skills, plugins, policies}`.
async fn extensions_update(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<ExtensionsUpdateRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_EXTENSIONS).into_response() };
    match rally.extensions_update(body).await {
        Ok(outcome) => crate::router::respond::json(StatusCode::OK, &outcome),
        Err(error) => error.into_response(),
    }
}

/// The query of `GET /api/rally/workspace-trust`.
#[derive(Debug, Deserialize)]
struct WorkspaceTrustQuery {
    #[serde(default)]
    directory: Option<String>,
}

/// `GET /api/rally/workspace-trust?directory=` — the trust prompt for
/// one workspace, or `trusted: true` when nothing is held.
async fn workspace_trust_status(
    State(app): State<Arc<App>>,
    query: Result<axum::extract::Query<WorkspaceTrustQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let axum::extract::Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(directory) = query.directory.filter(|p| !p.trim().is_empty()) else {
        return ApiError::invalid_request("Missing query parameter: directory").into_response();
    };
    let Some(rally) = app.rally().cloned() else {
        return unsupported(UNSUPPORTED_WORKSPACE_TRUST).into_response();
    };
    match rally.workspace_trust_status(&directory).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/workspace-trust/grant` — approve the reviewed
/// fingerprint; `409` when definitions changed since the prompt.
async fn workspace_trust_grant(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<WorkspaceTrustGrantRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else {
        return unsupported(UNSUPPORTED_WORKSPACE_TRUST).into_response();
    };
    match rally.workspace_trust_grant(body).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/rally/workspace-trust/revoke`.
async fn workspace_trust_revoke(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<WorkspaceTrustRevokeRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(rally) = app.rally().cloned() else {
        return unsupported(UNSUPPORTED_WORKSPACE_TRUST).into_response();
    };
    match rally.workspace_trust_revoke(body).await {
        Ok(state) => crate::router::respond::json(StatusCode::OK, &state),
        Err(error) => error.into_response(),
    }
}

/// `{"trusted": [...]}` — the envelope of `GET /api/rally/workspace-trust/list`.
#[derive(Debug, Serialize)]
struct WorkspaceTrustListBody {
    trusted: Vec<WorkspaceTrustListEntry>,
}

/// `GET /api/rally/workspace-trust/list` — Settings revoke list.
async fn workspace_trust_list(State(app): State<Arc<App>>) -> Response {
    let Some(rally) = app.rally().cloned() else {
        return unsupported(UNSUPPORTED_WORKSPACE_TRUST).into_response();
    };
    match rally.workspace_trust_list().await {
        Ok(trusted) => {
            crate::router::respond::json(StatusCode::OK, &WorkspaceTrustListBody { trusted })
        }
        Err(error) => error.into_response(),
    }
}

/// The query of `GET /api/rally/memory/status`.
#[derive(Debug, Deserialize)]
struct MemoryStatusQuery {
    #[serde(default)]
    path: Option<String>,
}

/// `GET /api/rally/memory/status?path=` — read-only vault check on the
/// control machine (the vault never moves to an environment).
async fn memory_status(
    State(app): State<Arc<App>>,
    query: Result<axum::extract::Query<MemoryStatusQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let axum::extract::Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(path) = query.path.filter(|p| !p.trim().is_empty()) else {
        return ApiError::invalid_request("Missing query parameter: path").into_response();
    };
    let Some(rally) = app.rally().cloned() else { return unsupported(UNSUPPORTED_MEMORY).into_response() };
    match rally.memory_vault_status(&path).await {
        Ok(status) => crate::router::respond::json(StatusCode::OK, &status),
        Err(error) => error.into_response(),
    }
}


// ---------------------------------------------------------------------------
// Memory learning loop: config / search / reviewed write-back queue.
// Handlers are thin: decode, require a registered implementation, delegate.
// All enforcement (opt-ins, per-environment access, vault jail, caps) lives
// in the implementation on the control machine.
// ---------------------------------------------------------------------------

fn memory_rally(app: &App) -> Result<Arc<dyn RallyApi>, Response> {
    app.rally().cloned().ok_or_else(|| unsupported(UNSUPPORTED_MEMORY).into_response())
}

async fn memory_config(State(app): State<Arc<App>>) -> Response {
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_config().await {
        Ok(config) => crate::router::respond::json(StatusCode::OK, &config),
        Err(error) => error.into_response(),
    }
}

async fn memory_config_update(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<MemoryConfig>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_config_update(body).await {
        Ok(config) => crate::router::respond::json(StatusCode::OK, &config),
        Err(error) => error.into_response(),
    }
}

async fn memory_search(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<MemorySearchRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_search(body).await {
        Ok(result) => crate::router::respond::json(StatusCode::OK, &result),
        Err(error) => error.into_response(),
    }
}

async fn memory_proposals(State(app): State<Arc<App>>) -> Response {
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_proposals().await {
        Ok(queue) => crate::router::respond::json(StatusCode::OK, &queue),
        Err(error) => error.into_response(),
    }
}

async fn memory_proposal_create(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<MemoryProposalInput>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_proposal_create(body).await {
        Ok(proposal) => crate::router::respond::json(StatusCode::CREATED, &proposal),
        Err(error) => error.into_response(),
    }
}

async fn memory_proposal_decide(
    State(app): State<Arc<App>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<axum::Json<MemoryDecisionRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_proposal_decide(&id, body).await {
        Ok(proposal) => crate::router::respond::json(StatusCode::OK, &proposal),
        Err(error) => error.into_response(),
    }
}

async fn memory_session_end(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<MemorySessionEndRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match memory_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.memory_session_end(body).await {
        Ok(result) => crate::router::respond::json(StatusCode::OK, &result),
        Err(error) => error.into_response(),
    }
}

// ---------------------------------------------------------------------------
// Custom models: the owner's `rally.json` providers, managed from the GUI.
// Handlers are thin: decode, require a registered implementation, delegate.
// Validation, the JSONC write and credential handling live in the
// implementation; a saved API key never crosses this wire in either
// direction except the one the owner just typed into a test/save body.
// ---------------------------------------------------------------------------

fn custom_models_rally(app: &App) -> Result<Arc<dyn RallyApi>, Response> {
    app.rally().cloned().ok_or_else(|| unsupported(UNSUPPORTED_CUSTOM_MODELS).into_response())
}

/// `{"providers": [...]}` — the envelope of the custom-models list/save/delete answers.
#[derive(Debug, Serialize)]
struct CustomProvidersBody {
    providers: Vec<CustomProviderInfo>,
}

/// `{"providers": [...]}` — the envelope of the provider-catalog answer.
#[derive(Debug, Serialize)]
struct ProviderCatalogBody {
    providers: Vec<ProviderCatalogProvider>,
}

async fn provider_catalog(State(app): State<Arc<App>>) -> Response {
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.provider_catalog().await {
        Ok(providers) => crate::router::respond::json(StatusCode::OK, &ProviderCatalogBody { providers }),
        Err(error) => error.into_response(),
    }
}

async fn custom_models_list(State(app): State<Arc<App>>) -> Response {
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.custom_models_list().await {
        Ok(providers) => crate::router::respond::json(StatusCode::OK, &CustomProvidersBody { providers }),
        Err(error) => error.into_response(),
    }
}

async fn custom_models_test(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<CustomModelTestRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.custom_models_test(body).await {
        Ok(result) => crate::router::respond::json(StatusCode::OK, &result),
        Err(error) => error.into_response(),
    }
}

async fn custom_models_save(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<CustomModelSaveRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.custom_models_save(body).await {
        Ok(providers) => crate::router::respond::json(StatusCode::OK, &CustomProvidersBody { providers }),
        Err(error) => error.into_response(),
    }
}

async fn custom_models_delete(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<CustomModelDeleteRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.custom_models_delete(body).await {
        Ok(providers) => crate::router::respond::json(StatusCode::OK, &CustomProvidersBody { providers }),
        Err(error) => error.into_response(),
    }
}

async fn custom_models_delete_provider(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<CustomProviderDeleteRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let rally = match custom_models_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.custom_models_delete_provider(body).await {
        Ok(providers) => crate::router::respond::json(StatusCode::OK, &CustomProvidersBody { providers }),
        Err(error) => error.into_response(),
    }
}

// ---------------------------------------------------------------------------
// GitHub panel + worktree lifecycle (GUI cluster D)
//
// The server shells out to the user's own `git` and `gh` in the project
// directory. No tokens are stored or read by rally: `gh` uses whatever auth
// the user already configured for the CLI. Read endpoints never mutate;
// push / open-PR / merge / cleanup each require an explicit `"confirm": true`
// in the body, which the GUI only sends after the user clicks through a
// confirmation dialog. Nothing here runs on a timer or in the background.
// ---------------------------------------------------------------------------

fn typed_error(status: StatusCode, tag: &str, message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status,
        body: serde_json::json!({ "_tag": tag, "message": message.into() }),
    }
}

struct CmdOut {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Run one `git`/`gh` command in `dir`. Spawn failure (binary missing) is an
/// `Err` with a plain reason; a non-zero exit is data, not an error, because
/// "no PR for this branch" and "merge conflict" are answers, not failures.
async fn run_cmd(dir: &std::path::Path, program: &str, args: &[&str]) -> Result<CmdOut, String> {
    let fut = tokio::process::Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .output();
    match tokio::time::timeout(std::time::Duration::from_secs(90), fut).await {
        Ok(Ok(out)) => Ok(CmdOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }),
        Ok(Err(e)) => Err(format!("could not run `{program}`: {e}")),
        Err(_) => Err(format!("`{program} {}` timed out after 90s", args.join(" "))),
    }
}

fn checked_directory(raw: &str) -> Result<std::path::PathBuf, ApiError> {
    let path = std::path::PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(typed_error(StatusCode::BAD_REQUEST, "InvalidRequest", "directory must be an absolute path"));
    }
    if !path.is_dir() {
        return Err(typed_error(StatusCode::NOT_FOUND, "NotFound", format!("directory does not exist: {raw}")));
    }
    Ok(path)
}

/// Branch names we will hand to git as an argument: no leading dash (option
/// injection), no `..`, no whitespace/control, conservative charset.
fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('-')
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains("//")
        && !name.ends_with('/')
        && !name.ends_with(".lock")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | '+'))
}

async fn git(dir: &std::path::Path, args: &[&str]) -> Result<CmdOut, ApiError> {
    run_cmd(dir, "git", args).await.map_err(|e| typed_error(StatusCode::INTERNAL_SERVER_ERROR, "GitError", e))
}

async fn current_branch(dir: &std::path::Path) -> Option<String> {
    let out = run_cmd(dir, "git", &["branch", "--show-current"]).await.ok()?;
    let name = out.stdout.trim().to_string();
    if out.ok && !name.is_empty() { Some(name) } else { None }
}

async fn dirty_files(dir: &std::path::Path) -> Vec<String> {
    match run_cmd(dir, "git", &["status", "--porcelain"]).await {
        Ok(out) if out.ok => out.stdout.lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_string()).collect(),
        _ => Vec::new(),
    }
}

/// `git rev-list --left-right --count A...B` → (behind, ahead) for `@{upstream}...HEAD`.
fn parse_ahead_behind(stdout: &str) -> Option<(u64, u64)> {
    let mut parts = stdout.split_whitespace();
    let behind: u64 = parts.next()?.parse().ok()?;
    let ahead: u64 = parts.next()?.parse().ok()?;
    Some((behind, ahead))
}

/// Normalize `gh pr view --json statusCheckRollup` entries (CheckRun and
/// StatusContext shapes) into one row shape for the panel.
fn normalize_checks(rollup: &serde_json::Value) -> Vec<serde_json::Value> {
    let Some(entries) = rollup.as_array() else { return Vec::new() };
    entries
        .iter()
        .map(|entry| {
            let name = entry["name"].as_str().or_else(|| entry["context"].as_str()).unwrap_or("check");
            // CheckRun: status COMPLETED/IN_PROGRESS/QUEUED + conclusion.
            // StatusContext: state SUCCESS/FAILURE/PENDING/ERROR.
            let (status, conclusion) = if let Some(state) = entry["state"].as_str() {
                match state {
                    "SUCCESS" => ("COMPLETED", Some("SUCCESS")),
                    "FAILURE" | "ERROR" => ("COMPLETED", Some("FAILURE")),
                    _ => ("IN_PROGRESS", None),
                }
            } else {
                (entry["status"].as_str().unwrap_or(""), entry["conclusion"].as_str())
            };
            serde_json::json!({
                "name": name,
                "status": status,
                "conclusion": conclusion,
                "url": entry["detailsUrl"].as_str().or_else(|| entry["targetUrl"].as_str()),
            })
        })
        .collect()
}

fn normalize_comments(comments: &serde_json::Value) -> Vec<serde_json::Value> {
    let Some(entries) = comments.as_array() else { return Vec::new() };
    entries
        .iter()
        .rev()
        .take(20)
        .rev()
        .map(|entry| {
            serde_json::json!({
                "author": entry["author"]["login"].as_str().unwrap_or("unknown"),
                "body": entry["body"].as_str().unwrap_or(""),
                "createdAt": entry["createdAt"].as_str(),
                "url": entry["url"].as_str(),
            })
        })
        .collect()
}

/// `GET /api/rally/github/status?directory=` — branch chip + PR/checks/comments, read-only.
async fn github_status_core(dir: &std::path::Path) -> Result<serde_json::Value, ApiError> {
    let branch = current_branch(dir).await;
    let dirty = dirty_files(dir).await.len();
    let upstream = run_cmd(dir, "git", &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"])
        .await
        .ok()
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_string())
        .filter(|s| !s.is_empty());
    let (ahead, behind) = if upstream.is_some() {
        match run_cmd(dir, "git", &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]).await {
            Ok(out) if out.ok => match parse_ahead_behind(&out.stdout) {
                Some((behind, ahead)) => (Some(ahead), Some(behind)),
                None => (None, None),
            },
            _ => (None, None),
        }
    } else {
        (None, None)
    };

    let mut body = serde_json::json!({
        "directory": dir.display().to_string(),
        "branch": branch,
        "dirtyFiles": dirty,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "ghAvailable": false,
        "repo": null,
        "pr": null,
    });

    if let Err(e) = run_cmd(dir, "gh", &["--version"]).await {
        body["ghError"] = serde_json::json!(format!("{e}. Install the GitHub CLI (gh) to use this panel; rally stores no GitHub tokens."));
        return Ok(body);
    }
    body["ghAvailable"] = serde_json::json!(true);

    match run_cmd(dir, "gh", &["repo", "view", "--json", "nameWithOwner,url,defaultBranchRef"]).await {
        Ok(out) if out.ok => {
            if let Ok(repo) = serde_json::from_str::<serde_json::Value>(&out.stdout) {
                body["repo"] = serde_json::json!({
                    "nameWithOwner": repo["nameWithOwner"],
                    "url": repo["url"],
                    "defaultBranch": repo["defaultBranchRef"]["name"],
                });
            }
        }
        Ok(out) => {
            body["repoError"] = serde_json::json!(out.stderr.trim().lines().next().unwrap_or("gh could not read this repository").to_string());
            return Ok(body);
        }
        Err(e) => {
            body["repoError"] = serde_json::json!(e);
            return Ok(body);
        }
    }

    // PR for the current branch; "no pull requests found" is an honest null.
    match run_cmd(
        dir,
        "gh",
        &[
            "pr", "view", "--json",
            "number,title,url,state,isDraft,mergeable,reviewDecision,baseRefName,headRefName,statusCheckRollup,comments",
        ],
    )
    .await
    {
        Ok(out) if out.ok => {
            if let Ok(pr) = serde_json::from_str::<serde_json::Value>(&out.stdout) {
                body["pr"] = serde_json::json!({
                    "number": pr["number"],
                    "title": pr["title"],
                    "url": pr["url"],
                    "state": pr["state"],
                    "isDraft": pr["isDraft"],
                    "mergeable": pr["mergeable"],
                    "reviewDecision": pr["reviewDecision"],
                    "baseRefName": pr["baseRefName"],
                    "headRefName": pr["headRefName"],
                    "checks": normalize_checks(&pr["statusCheckRollup"]),
                    "comments": normalize_comments(&pr["comments"]),
                });
            }
        }
        Ok(out) => {
            let stderr = out.stderr.trim().to_string();
            if !stderr.to_lowercase().contains("no pull requests found") && !stderr.is_empty() {
                body["prError"] = serde_json::json!(stderr.lines().next().unwrap_or("").to_string());
            }
        }
        Err(e) => body["prError"] = serde_json::json!(e),
    }
    Ok(body)
}

#[derive(Debug, Deserialize)]
struct DirectoryQuery {
    directory: Option<String>,
}

async fn github_status(query: Result<axum::extract::Query<DirectoryQuery>, axum::extract::rejection::QueryRejection>) -> Response {
    let axum::extract::Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(raw) = query.directory else {
        return ApiError::invalid_request("Missing query parameter: directory").into_response();
    };
    let dir = match checked_directory(&raw) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    match github_status_core(&dir).await {
        Ok(body) => crate::router::respond::json(StatusCode::OK, &body),
        Err(e) => e.into_response(),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmBody {
    directory: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
}

fn require_confirm(body: &ConfirmBody) -> Result<std::path::PathBuf, ApiError> {
    if !body.confirm {
        return Err(typed_error(
            StatusCode::BAD_REQUEST,
            "ConfirmationRequired",
            "This action needs explicit confirmation in the GUI first; nothing was run.",
        ));
    }
    checked_directory(&body.directory)
}

async fn parse_confirm_body(
    body: Result<axum::Json<ConfirmBody>, axum::extract::rejection::JsonRejection>,
) -> Result<ConfirmBody, Response> {
    match body {
        Ok(axum::Json(body)) => Ok(body),
        Err(rejection) => Err(ApiError::invalid_request(rejection.body_text()).into_response()),
    }
}

/// `POST /api/rally/github/push` — `git push -u origin HEAD`, never force, confirm-gated.
async fn github_push(body: Result<axum::Json<ConfirmBody>, axum::extract::rejection::JsonRejection>) -> Response {
    let body = match parse_confirm_body(body).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let dir = match require_confirm(&body) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    let Some(branch) = current_branch(&dir).await else {
        return typed_error(StatusCode::CONFLICT, "GitError", "Detached HEAD: there is no branch to push.").into_response();
    };
    match git(&dir, &["push", "-u", "origin", "HEAD"]).await {
        Ok(out) if out.ok => crate::router::respond::json(
            StatusCode::OK,
            &serde_json::json!({ "branch": branch, "output": format!("{}{}", out.stdout, out.stderr).trim() }),
        ),
        Ok(out) => typed_error(
            StatusCode::CONFLICT,
            "GitError",
            format!("git push failed: {}", out.stderr.trim().lines().last().unwrap_or("unknown error")),
        )
        .into_response(),
        Err(e) => e.into_response(),
    }
}

/// `POST /api/rally/github/pr` — `gh pr create`, confirm-gated. Title/body from
/// the GUI dialog; without a title, `--fill` uses the branch's commits.
async fn github_pr_create(body: Result<axum::Json<ConfirmBody>, axum::extract::rejection::JsonRejection>) -> Response {
    let body = match parse_confirm_body(body).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let dir = match require_confirm(&body) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    let title = body.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let mut args: Vec<&str> = vec!["pr", "create"];
    if let Some(title) = title {
        args.push("--title");
        args.push(title);
        args.push("--body");
        args.push(body.body.as_deref().unwrap_or(""));
    } else {
        args.push("--fill");
    }
    match run_cmd(&dir, "gh", &args).await {
        Ok(out) if out.ok => crate::router::respond::json(
            StatusCode::OK,
            &serde_json::json!({ "url": out.stdout.trim().lines().last().unwrap_or(""), "output": out.stdout.trim() }),
        ),
        Ok(out) => typed_error(
            StatusCode::CONFLICT,
            "GitHubError",
            format!("gh pr create failed: {}", out.stderr.trim().lines().next().unwrap_or("unknown error")),
        )
        .into_response(),
        Err(e) => typed_error(StatusCode::INTERNAL_SERVER_ERROR, "GitHubError", e).into_response(),
    }
}

// ---- worktree lifecycle ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct PorcelainWorktree {
    directory: String,
    head: Option<String>,
    branch: Option<String>,
}

/// Parse `git worktree list --porcelain` blocks.
fn parse_worktree_porcelain(stdout: &str) -> Vec<PorcelainWorktree> {
    let mut out = Vec::new();
    let mut current: Option<PorcelainWorktree> = None;
    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(done) = current.take() {
                out.push(done);
            }
            current = Some(PorcelainWorktree { directory: path.to_string(), head: None, branch: None });
        } else if let Some(entry) = current.as_mut() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                entry.head = Some(head.to_string());
            } else if let Some(branch) = line.strip_prefix("branch ") {
                entry.branch = Some(branch.strip_prefix("refs/heads/").unwrap_or(branch).to_string());
            }
        }
    }
    if let Some(done) = current.take() {
        out.push(done);
    }
    out
}

async fn worktree_inspect_core(dir: &std::path::Path) -> Result<serde_json::Value, ApiError> {
    let list = git(dir, &["worktree", "list", "--porcelain"]).await?;
    if !list.ok {
        return Err(typed_error(
            StatusCode::CONFLICT,
            "WorktreeError",
            format!("git worktree list failed: {}", list.stderr.trim().lines().next().unwrap_or("not a git repository?")),
        ));
    }
    let entries = parse_worktree_porcelain(&list.stdout);
    let main_branch = entries.first().and_then(|e| e.branch.clone());
    let mut rows = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let entry_dir = std::path::Path::new(&entry.directory);
        let dirty = if entry_dir.is_dir() { dirty_files(entry_dir).await.len() } else { 0 };
        let (merged, ahead) = match (&entry.branch, &main_branch) {
            (Some(branch), Some(main)) if branch != main => {
                let ancestor = run_cmd(dir, "git", &["merge-base", "--is-ancestor", branch, main])
                    .await
                    .map(|o| o.ok)
                    .unwrap_or(false);
                let ahead = run_cmd(dir, "git", &["rev-list", "--count", &format!("{main}..{branch}")])
                    .await
                    .ok()
                    .filter(|o| o.ok)
                    .and_then(|o| o.stdout.trim().parse::<u64>().ok());
                (ancestor, ahead)
            }
            _ => (false, None),
        };
        rows.push(serde_json::json!({
            "directory": entry.directory,
            "branch": entry.branch,
            "head": entry.head,
            "dirtyFiles": dirty,
            "merged": merged,
            "ahead": ahead,
            "main": index == 0,
        }));
    }
    Ok(serde_json::json!({
        "directory": dir.display().to_string(),
        "mainBranch": main_branch,
        "worktrees": rows,
    }))
}

/// `GET /api/rally/worktree/inspect?directory=` — branch/dirty/merged per worktree.
async fn worktree_inspect(query: Result<axum::extract::Query<DirectoryQuery>, axum::extract::rejection::QueryRejection>) -> Response {
    let axum::extract::Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    let Some(raw) = query.directory else {
        return ApiError::invalid_request("Missing query parameter: directory").into_response();
    };
    let dir = match checked_directory(&raw) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    match worktree_inspect_core(&dir).await {
        Ok(body) => crate::router::respond::json(StatusCode::OK, &body),
        Err(e) => e.into_response(),
    }
}

/// Merge `branch` into the main checkout's branch. Refuses (409, nothing
/// changed) when either side is dirty; on conflict the merge is aborted and
/// the conflicted files are named — the GUI never leaves a half-merge behind.
async fn worktree_merge_core(dir: &std::path::Path, branch: &str) -> Result<serde_json::Value, ApiError> {
    if !valid_branch(branch) {
        return Err(typed_error(StatusCode::BAD_REQUEST, "WorktreeError", format!("Not a branch name rally will merge: {branch}")));
    }
    let inspect = worktree_inspect_core(dir).await?;
    let main_branch = inspect["mainBranch"].as_str().map(str::to_string);
    let Some(main_branch) = main_branch else {
        return Err(typed_error(StatusCode::CONFLICT, "WorktreeError", "The main checkout is on a detached HEAD; check out a branch there first."));
    };
    if branch == main_branch {
        return Err(typed_error(StatusCode::CONFLICT, "WorktreeError", format!("{branch} is already the main checkout's branch.")));
    }
    let main_dirty = dirty_files(dir).await;
    if !main_dirty.is_empty() {
        return Err(typed_error(
            StatusCode::CONFLICT,
            "WorktreeError",
            format!("Refusing to merge: the main checkout has {} uncommitted change(s). Commit or stash them first.", main_dirty.len()),
        ));
    }
    if let Some(row) = inspect["worktrees"].as_array().and_then(|rows| rows.iter().find(|r| r["branch"].as_str() == Some(branch))) {
        let dirty = row["dirtyFiles"].as_u64().unwrap_or(0);
        if dirty > 0 {
            return Err(typed_error(
                StatusCode::CONFLICT,
                "WorktreeError",
                format!("Refusing to merge {branch}: its worktree has {dirty} uncommitted change(s) that would not be in the merge. Commit them there first."),
            ));
        }
    }
    let exists = git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await?;
    if !exists.ok {
        return Err(typed_error(StatusCode::NOT_FOUND, "WorktreeError", format!("No local branch named {branch}.")));
    }
    let merge = git(dir, &["merge", "--no-edit", branch]).await?;
    if merge.ok {
        return Ok(serde_json::json!({
            "merged": branch,
            "into": main_branch,
            "output": merge.stdout.trim(),
        }));
    }
    let conflicted = run_cmd(dir, "git", &["diff", "--name-only", "--diff-filter=U"])
        .await
        .map(|o| o.stdout.lines().map(str::to_string).collect::<Vec<_>>())
        .unwrap_or_default();
    let _ = run_cmd(dir, "git", &["merge", "--abort"]).await;
    if conflicted.is_empty() {
        Err(typed_error(
            StatusCode::CONFLICT,
            "WorktreeError",
            format!("Merge failed and was rolled back: {}", merge.stderr.trim().lines().next().unwrap_or("unknown error")),
        ))
    } else {
        Err(typed_error(
            StatusCode::CONFLICT,
            "WorktreeError",
            format!(
                "Merge of {branch} into {main_branch} conflicts in {} file(s) and was rolled back, nothing changed: {}",
                conflicted.len(),
                conflicted.join(", ")
            ),
        ))
    }
}

/// `POST /api/rally/worktree/merge` `{directory, branch, confirm}`.
async fn worktree_merge(body: Result<axum::Json<ConfirmBody>, axum::extract::rejection::JsonRejection>) -> Response {
    let body = match parse_confirm_body(body).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let dir = match require_confirm(&body) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    let Some(branch) = body.branch.as_deref().filter(|b| !b.is_empty()) else {
        return ApiError::invalid_request("Missing body field: branch").into_response();
    };
    match worktree_merge_core(&dir, branch).await {
        Ok(body) => crate::router::respond::json(StatusCode::OK, &body),
        Err(e) => e.into_response(),
    }
}

/// Remove only worktrees that are clean AND whose branch is already merged
/// into the main branch (`git worktree remove` without `--force`, then
/// `git branch -d`, which itself refuses unmerged branches). Everything else
/// is reported as skipped with its reason.
async fn worktree_cleanup_core(dir: &std::path::Path) -> Result<serde_json::Value, ApiError> {
    let inspect = worktree_inspect_core(dir).await?;
    let main_branch = inspect["mainBranch"].as_str().unwrap_or("main").to_string();
    let mut removed = Vec::new();
    let mut skipped = Vec::new();
    let rows = inspect["worktrees"].as_array().cloned().unwrap_or_default();
    for row in rows {
        if row["main"].as_bool() == Some(true) {
            continue;
        }
        let directory = row["directory"].as_str().unwrap_or("").to_string();
        let branch = row["branch"].as_str().map(str::to_string);
        let dirty = row["dirtyFiles"].as_u64().unwrap_or(0);
        let merged = row["merged"].as_bool() == Some(true);
        let skip = |reason: String| serde_json::json!({ "directory": directory, "branch": branch, "reason": reason });
        if dirty > 0 {
            skipped.push(skip(format!("{dirty} uncommitted change(s) — never force-removed")));
            continue;
        }
        let Some(branch_name) = branch.clone() else {
            skipped.push(skip("detached HEAD, no branch to verify as merged".to_string()));
            continue;
        };
        if !merged {
            skipped.push(skip(format!("{branch_name} is not merged into {main_branch} yet")));
            continue;
        }
        let remove = git(dir, &["worktree", "remove", &directory]).await?;
        if !remove.ok {
            skipped.push(skip(format!("git refused: {}", remove.stderr.trim().lines().next().unwrap_or("unknown error"))));
            continue;
        }
        let delete = git(dir, &["branch", "-d", &branch_name]).await?;
        removed.push(serde_json::json!({
            "directory": directory,
            "branch": branch_name,
            "branchDeleted": delete.ok,
        }));
    }
    Ok(serde_json::json!({ "removed": removed, "skipped": skipped, "mainBranch": main_branch }))
}

/// `POST /api/rally/worktree/cleanup` `{directory, confirm}`.
async fn worktree_cleanup(body: Result<axum::Json<ConfirmBody>, axum::extract::rejection::JsonRejection>) -> Response {
    let body = match parse_confirm_body(body).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let dir = match require_confirm(&body) {
        Ok(dir) => dir,
        Err(e) => return e.into_response(),
    };
    match worktree_cleanup_core(&dir).await {
        Ok(body) => crate::router::respond::json(StatusCode::OK, &body),
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod github_worktree_tests {
    use super::*;

    #[test]
    fn sandbox_source_default() {
        // A sandbox status from an older server (no source) still decodes.
        let old: SandboxStatus = serde_json::from_value(serde_json::json!({
            "enabled": true, "bwrapAvailable": true, "detail": "ok"
        }))
        .unwrap();
        assert_eq!(old.source, "default");
    }

    #[test]
    fn branch_validation_blocks_option_injection() {
        assert!(valid_branch("fix/gui-audit-findings"));
        assert!(valid_branch("feat-1.2_x"));
        assert!(!valid_branch("-rf"));
        assert!(!valid_branch("--upload-pack=touch"));
        assert!(!valid_branch("a..b"));
        assert!(!valid_branch("a b"));
        assert!(!valid_branch(""));
        assert!(!valid_branch("x.lock"));
    }

    #[test]
    fn ahead_behind_parse() {
        assert_eq!(parse_ahead_behind("2\t3\n"), Some((2, 3)));
        assert_eq!(parse_ahead_behind(""), None);
        assert_eq!(parse_ahead_behind("x y"), None);
    }

    #[test]
    fn checks_normalize_both_shapes() {
        let rollup = serde_json::json!([
            {"name": "ci", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://x/1"},
            {"name": "lint", "status": "IN_PROGRESS", "conclusion": null},
            {"context": "legacy", "state": "FAILURE", "targetUrl": "https://x/2"},
            {"context": "pending-ctx", "state": "PENDING"}
        ]);
        let checks = normalize_checks(&rollup);
        assert_eq!(checks.len(), 4);
        assert_eq!(checks[0]["conclusion"], "SUCCESS");
        assert_eq!(checks[1]["status"], "IN_PROGRESS");
        assert_eq!(checks[2]["name"], "legacy");
        assert_eq!(checks[2]["conclusion"], "FAILURE");
        assert_eq!(checks[3]["status"], "IN_PROGRESS");
        assert!(normalize_checks(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn porcelain_parse() {
        let rows = parse_worktree_porcelain(
            "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\nworktree /repo-wt/fix\nHEAD def\nbranch refs/heads/fix/login\n\nworktree /repo-wt/detached\nHEAD 123\ndetached\n",
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].branch.as_deref(), Some("main"));
        assert_eq!(rows[1].branch.as_deref(), Some("fix/login"));
        assert_eq!(rows[2].branch, None);
    }

    fn git_ok(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// Real-git proof: merge refuses dirty, conflict rolls back, cleanup only
    /// removes clean+merged worktrees. Skipped when git is unavailable.
    #[tokio::test]
    async fn merge_and_cleanup_guards_on_real_repo() {
        if std::process::Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_ok(&repo, &["init", "-b", "main"]);
        git_ok(&repo, &["config", "user.email", "t@example.com"]);
        git_ok(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "base\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "base"]);

        // Feature worktree with a commit: merge succeeds.
        let wt = tmp.path().join("wt-feature");
        git_ok(&repo, &["worktree", "add", "-b", "feature", wt.to_str().unwrap()]);
        std::fs::write(wt.join("b.txt"), "feature\n").unwrap();
        git_ok(&wt, &["add", "."]);
        git_ok(&wt, &["commit", "-m", "feature"]);
        let inspect = worktree_inspect_core(&repo).await.expect("inspect");
        assert_eq!(inspect["mainBranch"], "main");
        let feature_row = inspect["worktrees"].as_array().unwrap().iter().find(|r| r["branch"] == "feature").unwrap().clone();
        assert_eq!(feature_row["merged"], false);
        assert_eq!(feature_row["ahead"], 1);
        let merged = worktree_merge_core(&repo, "feature").await.expect("merge feature");
        assert_eq!(merged["into"], "main");
        assert!(repo.join("b.txt").exists());

        // Dirty worktree: merge refused, cleanup skips it.
        let wt_dirty = tmp.path().join("wt-dirty");
        git_ok(&repo, &["worktree", "add", "-b", "dirty-branch", wt_dirty.to_str().unwrap()]);
        std::fs::write(wt_dirty.join("c.txt"), "uncommitted\n").unwrap();
        let refused = worktree_merge_core(&repo, "dirty-branch").await;
        assert!(refused.is_err(), "dirty worktree merge must refuse");

        // Conflicting branch: merge refused + rolled back clean.
        let wt_conflict = tmp.path().join("wt-conflict");
        git_ok(&repo, &["worktree", "add", "-b", "conflict", wt_conflict.to_str().unwrap()]);
        std::fs::write(wt_conflict.join("a.txt"), "theirs\n").unwrap();
        git_ok(&wt_conflict, &["commit", "-am", "theirs"]);
        std::fs::write(repo.join("a.txt"), "ours\n").unwrap();
        git_ok(&repo, &["commit", "-am", "ours"]);
        let conflict = worktree_merge_core(&repo, "conflict").await;
        assert!(conflict.is_err(), "conflicting merge must refuse");
        assert!(dirty_files(&repo).await.is_empty(), "conflict merge must roll back to clean");
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "ours\n");

        // Cleanup: feature (clean+merged) removed; dirty + conflict skipped.
        let cleanup = worktree_cleanup_core(&repo).await.expect("cleanup");
        let removed = cleanup["removed"].as_array().unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0]["branch"], "feature");
        assert_eq!(removed[0]["branchDeleted"], true);
        assert!(!wt.exists());
        let skipped = cleanup["skipped"].as_array().unwrap();
        assert_eq!(skipped.len(), 2, "dirty + unmerged conflict worktrees stay: {skipped:?}");
        assert!(wt_dirty.exists() && wt_conflict.exists());
    }
}


fn scheduler_rally(app: &App) -> Result<Arc<dyn RallyApi>, Response> {
    app.rally().cloned().ok_or_else(|| unsupported(UNSUPPORTED_SCHEDULER).into_response())
}

async fn scheduler_list(State(app): State<Arc<App>>) -> Response {
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.scheduler_list().await {
        Ok(list) => crate::router::respond::json(StatusCode::OK, &list),
        Err(e) => e.into_response(),
    }
}

async fn scheduler_create(State(app): State<Arc<App>>, body: Result<axum::Json<serde_json::Value>, axum::extract::rejection::JsonRejection>) -> Response {
    let axum::Json(body) = match body { Ok(b) => b, Err(r) => return ApiError::invalid_request(r.body_text()).into_response() };
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.scheduler_create(body).await {
        Ok(v) => crate::router::respond::json(StatusCode::CREATED, &v),
        Err(e) => e.into_response(),
    }
}

async fn scheduler_update(State(app): State<Arc<App>>, axum::extract::Path(id): axum::extract::Path<String>, body: Result<axum::Json<serde_json::Value>, axum::extract::rejection::JsonRejection>) -> Response {
    let axum::Json(body) = match body { Ok(b) => b, Err(r) => return ApiError::invalid_request(r.body_text()).into_response() };
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.scheduler_update(&id, body).await {
        Ok(v) => crate::router::respond::json(StatusCode::OK, &v),
        Err(e) => e.into_response(),
    }
}

async fn scheduler_action(State(app): State<Arc<App>>, axum::extract::Path((id, action)): axum::extract::Path<(String, String)>) -> Response {
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    let result = match action.as_str() {
        "pause" => rally.scheduler_pause(&id).await,
        "resume" => rally.scheduler_resume(&id).await,
        "run" => rally.scheduler_run(&id).await,
        _ => return crate::router::not_found().await,
    };
    match result {
        Ok(v) => crate::router::respond::json(StatusCode::OK, &v),
        Err(e) => e.into_response(),
    }
}

async fn scheduler_history(State(app): State<Arc<App>>, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.scheduler_history(&id).await {
        Ok(history) => crate::router::respond::json(StatusCode::OK, &serde_json::json!({ "history": history })),
        Err(e) => e.into_response(),
    }
}

async fn scheduler_delete(State(app): State<Arc<App>>, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    let rally = match scheduler_rally(&app) { Ok(r) => r, Err(r) => return r };
    match rally.scheduler_delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

/// The routes, merged into [`crate::router::api_router`] before its `404` fallback is set. Each route keeps an
/// empty-404 fallback for method mismatches, like the generated ones.
pub(crate) fn routes() -> Router<Arc<App>> {
    let not_found = crate::router::not_found;
    Router::new()
        .route("/api/rally/import/sources", get(sources).fallback(not_found))
        .route("/api/rally/import", post(run).fallback(not_found))
        .route("/api/rally/usage/records", get(records).fallback(not_found))
        .route("/api/rally/provider-health", get(provider_health).fallback(not_found))
        .route("/api/rally/provider-health/action", post(provider_health_action).fallback(not_found))
        .route("/api/rally/local-presets", get(local_presets).post(local_preset_save).fallback(not_found))
        .route("/api/rally/local-presets/apply", post(local_preset_apply).fallback(not_found))
        .route("/api/rally/local-presets/revert", post(local_preset_revert).fallback(not_found))
        .route("/api/rally/local-presets/probe", post(local_preset_probe).fallback(not_found))
        .route("/api/rally/local-presets/{id}", delete(local_preset_delete).fallback(not_found))
        .route("/api/rally/factory/snapshot", get(factory_snapshot).fallback(not_found))
        .route("/api/rally/project", post(create_project).fallback(not_found))
        .route("/api/rally/project/{id}", delete(delete_project).fallback(not_found))
        .route("/api/rally/environments", get(list_environments).post(create_environment).fallback(not_found))
        .route("/api/rally/environments/{name}", delete(delete_environment).fallback(not_found))
        .route("/api/rally/sandbox", get(sandbox_status).post(sandbox_update).fallback(not_found))
        .route("/api/rally/sandbox/denials", get(sandbox_denials).fallback(not_found))
        .route("/api/rally/sandbox/denials/{id}", post(sandbox_denial_resolve).fallback(not_found))
        .route("/api/rally/extensions", get(extensions_get).post(extensions_update).fallback(not_found))
        .route("/api/rally/memory/status", get(memory_status).fallback(not_found))
        .route("/api/rally/memory/config", get(memory_config).put(memory_config_update).fallback(not_found))
        .route("/api/rally/memory/search", post(memory_search).fallback(not_found))
        .route("/api/rally/memory/proposals", get(memory_proposals).post(memory_proposal_create).fallback(not_found))
        .route("/api/rally/memory/proposals/{id}/decision", post(memory_proposal_decide).fallback(not_found))
        .route("/api/rally/memory/session-end", post(memory_session_end).fallback(not_found))
        .route(
            "/api/rally/custom-models",
            get(custom_models_list).put(custom_models_save).fallback(not_found),
        )
        .route("/api/rally/provider-catalog", get(provider_catalog).fallback(not_found))
        .route("/api/rally/custom-models/test", post(custom_models_test).fallback(not_found))
        .route("/api/rally/custom-models/delete", post(custom_models_delete).fallback(not_found))
        .route(
            "/api/rally/custom-models/delete-provider",
            post(custom_models_delete_provider).fallback(not_found),
        )
        .route("/api/rally/scheduler", get(scheduler_list).post(scheduler_create).fallback(not_found))
        .route("/api/rally/scheduler/{id}", put(scheduler_update).delete(scheduler_delete).fallback(not_found))
        .route("/api/rally/scheduler/{id}/history", get(scheduler_history).fallback(not_found))
        .route("/api/rally/scheduler/{id}/{action}", post(scheduler_action).fallback(not_found))
        .route("/api/rally/workspace-trust", get(workspace_trust_status).fallback(not_found))
        .route("/api/rally/workspace-trust/grant", post(workspace_trust_grant).fallback(not_found))
        .route("/api/rally/workspace-trust/revoke", post(workspace_trust_revoke).fallback(not_found))
        .route("/api/rally/workspace-trust/list", get(workspace_trust_list).fallback(not_found))
        .route("/api/rally/github/status", get(github_status).fallback(not_found))
        .route("/api/rally/github/push", post(github_push).fallback(not_found))
        .route("/api/rally/github/pr", post(github_pr_create).fallback(not_found))
        .route("/api/rally/worktree/inspect", get(worktree_inspect).fallback(not_found))
        .route("/api/rally/worktree/merge", post(worktree_merge).fallback(not_found))
        .route("/api/rally/worktree/cleanup", post(worktree_cleanup).fallback(not_found))
}
