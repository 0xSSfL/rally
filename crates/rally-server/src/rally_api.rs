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
//! * `GET  /api/rally/factory/snapshot` → `{"tasks": [{key, root, slug, directory, branch, created, createdBy, teamTasks?}],
//!   "claims": [{key, root, path, owner, sessionID, expires}], "teamBoards": [{rootSessionID, generationID, status,
//!   revision, tasks, claims, messages}]}`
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
use axum::routing::{get, post};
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
    /// Read-only snapshot of task worktrees and live path claims on this machine. Additive: implementations that do
    /// not override it are still valid and answer `501` through the route's "unregistered" check only when the
    /// whole trait is absent; the built-in default returns an empty snapshot for older impls.
    async fn factory_snapshot(&self) -> Result<FactorySnapshot, String> {
        Ok(FactorySnapshot::default())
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

/// The body of `POST /api/rally/import`.
#[derive(Debug, Deserialize)]
struct ImportBody {
    source: String,
}

/// Message of a `501` for the import endpoints.
pub const UNSUPPORTED: &str = "This rally server has no import support registered; the import must run on a \
                                server built with rally's chat-history importer";

/// Message of a `501` for `/api/rally/usage/records`.
pub const UNSUPPORTED_USAGE: &str = "This rally server has no usage support registered; recorded usage must be \
                                      read on a server built with rally's usage recorder";

/// Message of a `501` for `/api/rally/factory/snapshot`.
pub const UNSUPPORTED_FACTORY: &str = "This rally server has no factory support registered; the factory snapshot \
                                        must be read on a server built with rally's factory reader";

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

/// The four routes, merged into [`crate::router::api_router`] before its `404` fallback is set. Each route keeps an
/// empty-404 fallback for method mismatches, like the generated ones.
pub(crate) fn routes() -> Router<Arc<App>> {
    let not_found = crate::router::not_found;
    Router::new()
        .route("/api/rally/import/sources", get(sources).fallback(not_found))
        .route("/api/rally/import", post(run).fallback(not_found))
        .route("/api/rally/usage/records", get(records).fallback(not_found))
        .route("/api/rally/factory/snapshot", get(factory_snapshot).fallback(not_found))
}
