//! rally-owned extensions to the HTTP API (not in `assets/openapi.json`).
//!
//! Importing another app's chat history (`session.import` / `/import-app`) has to happen on the machine that holds
//! the database, so the TUI calls these two endpoints on whichever server it is currently talking to — for a remote
//! environment, the relay-backed loopback proxy forwards them like any other call. One code path for local and
//! remote: no chat op, no special case.
//!
//! * `GET  /api/rally/import/sources` → `{"sources": [{id, name, path, sessions, messages, available, reason?}]}`
//! * `POST /api/rally/import` `{"source": "opencode"}` → `{importedSessions, skippedSessions, importedMessages,
//!   skippedMessages, skippedEvents}`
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
///
/// Every field defaults when decoding: the TUI ships with the binary, but a forwarded or recorded body from a
/// different build must not fail to parse over a field that was added or removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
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
#[serde(rename_all = "camelCase", default)]
pub struct ImportSummary {
    pub imported_sessions: u64,
    pub skipped_sessions: u64,
    pub imported_messages: u64,
    pub skipped_messages: u64,
    pub skipped_events: u64,
}

/// The two operations, implemented by the binary (`rally-backend`), not by the generated [`crate::Backend`].
///
/// Errors are plain strings: the handler serves them as `500 ImportFailed{message}`, which the TUI shows as the
/// reason an import could not start (an unavailable source, an unreadable database, …). They are lowercase and
/// carry no trailing period so they compose under the TUI's own title ("Could not import from opencode: …").
///
/// A future operation is a breaking change for any implementation outside this workspace, so the trait is not
/// sealed; it is also not `#[non_exhaustive]`-able (that applies to enums/structs, not traits), and a default
/// method would let a peer silently answer `501`-shaped `Ok`, so every method stays required.
#[async_trait]
pub trait RallyApi: Send + Sync + 'static {
    /// Every known source on this machine, present or not (an unavailable one carries its reason).
    async fn import_sources(&self) -> Result<Vec<ImportSource>, String>;
    /// Import `source` (`opencode`, `codex`, `claude`) into this machine's rally database.
    async fn import_run(&self, source: &str) -> Result<ImportSummary, String>;
}

/// `{"sources": [...]}` — the envelope of `GET /api/rally/import/sources`.
#[derive(Debug, Serialize)]
struct SourcesBody {
    sources: Vec<ImportSource>,
}

/// The body of `POST /api/rally/import`.
#[derive(Debug, Deserialize)]
struct ImportBody {
    source: String,
}

/// Message of a `501` for both endpoints.
pub const UNSUPPORTED: &str = "This rally server has no import support registered; the import must run on a \
                                server built with rally's chat-history importer";

fn unsupported() -> ApiError {
    ApiError::Typed {
        status: StatusCode::NOT_IMPLEMENTED,
        body: serde_json::json!({ "_tag": "ServiceUnavailable", "message": UNSUPPORTED }),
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
    let Some(rally) = app.rally().cloned() else { return unsupported().into_response() };
    match rally.import_sources().await {
        Ok(sources) => crate::router::respond::json(StatusCode::OK, &SourcesBody { sources }),
        Err(e) => failed(e).into_response(),
    }
}

/// `POST /api/rally/import`.
///
/// Registration is checked before the body is decoded, so a server with no importer answers `501` ("this machine
/// cannot import") whatever the body looks like — a `400` there would be read by the TUI as a genuine failure.
/// The body is decoded through `Result<Json<_>, JsonRejection>` so a malformed body is the usual `400
/// InvalidRequestError` JSON rather than axum's default plain-text rejection.
async fn run(
    State(app): State<Arc<App>>,
    body: Result<axum::Json<ImportBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(rally) = app.rally().cloned() else { return unsupported().into_response() };
    let axum::Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => return ApiError::invalid_request(rejection.body_text()).into_response(),
    };
    match rally.import_run(&body.source).await {
        Ok(summary) => crate::router::respond::json(StatusCode::OK, &summary),
        Err(e) => failed(e).into_response(),
    }
}

/// The two routes, merged into [`crate::router::api_router`] before its `404` fallback is set. Each route keeps an
/// empty-404 fallback for method mismatches, like the generated ones.
pub(crate) fn routes() -> Router<Arc<App>> {
    let not_found = crate::router::not_found;
    Router::new()
        .route("/api/rally/import/sources", get(sources).fallback(not_found))
        .route("/api/rally/import", post(run).fallback(not_found))
}
