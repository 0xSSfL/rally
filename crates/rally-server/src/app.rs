//! Shared server state, readiness and the dispatch gate (readiness + process-level auth).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use regex::Regex;
use serde_json::json;

use crate::auth::{Auth, Pairing, Tickets, unauthorized_response};
use crate::context::{LocationRef, ServerMeta};
use crate::error::{ApiError, json_response};
use crate::generated::Backend;
use crate::router::parse_query;
use crate::webui::WebUi;

/// Lifecycle state of the server process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Starting = 0,
    Ready = 1,
    Failed = 2,
    Stopping = 3,
}

impl Status {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Status::Ready,
            2 => Status::Failed,
            3 => Status::Stopping,
            _ => Status::Starting,
        }
    }
}

pub(crate) struct App {
    pub backend: Arc<dyn Backend>,
    pub meta: Arc<ServerMeta>,
    pub auth: Auth,
    pub pairing: Pairing,
    pub tickets: Tickets,
    pub cors: Vec<String>,
    pub web_ui: Option<Arc<WebUi>>,
    /// rally's own API extras ([`crate::rally_api`]); `None` when the binary registered none.
    rally: Option<Arc<dyn crate::rally_api::RallyApi>>,
    status: AtomicU8,
}

impl App {
    pub fn new(
        backend: Arc<dyn Backend>,
        meta: Arc<ServerMeta>,
        auth: Auth,
        cors: Vec<String>,
        web_ui: Option<Arc<WebUi>>,
    ) -> Self {
        Self {
            backend,
            meta,
            auth,
            pairing: Pairing::new(),
            tickets: Tickets::new(),
            cors,
            web_ui,
            rally: None,
            status: AtomicU8::new(Status::Starting as u8),
        }
    }

    /// Register the implementation behind `/api/rally/*` (called once, before serving).
    pub fn set_rally(&mut self, rally: Arc<dyn crate::rally_api::RallyApi>) {
        self.rally = Some(rally);
    }

    /// The registered [`crate::rally_api::RallyApi`], if any.
    pub fn rally(&self) -> Option<&Arc<dyn crate::rally_api::RallyApi>> {
        self.rally.as_ref()
    }

    pub fn status(&self) -> Status {
        Status::from_u8(self.status.load(Ordering::SeqCst))
    }

    pub fn set_status(&self, s: Status) {
        self.status.store(s as u8, Ordering::SeqCst);
    }

    /// L-scope check: the directory must exist (`LocationNotFoundError` otherwise).
    pub fn check_location(&self, location: &LocationRef) -> Result<(), ApiError> {
        if std::path::Path::new(&location.directory).is_dir() {
            Ok(())
        } else {
            Err(ApiError::location_not_found(&location.directory))
        }
    }
}

static PAIRING_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/auth/connect/[^/]+$").expect("regex"));
static PTY_CONNECT_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/api/pty/[^/]+/connect$").expect("regex"));
static PERSISTENT_CONNECT_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/api/experimental/persistent-pty/[^/]+/connect$").expect("regex"));

pub(crate) fn is_pairing_connect(path: &str) -> bool {
    PAIRING_PATH.is_match(path)
}

pub(crate) fn has_pty_ticket(path: &str, query: &[(String, String)]) -> bool {
    (PTY_CONNECT_PATH.is_match(path) || PERSISTENT_CONNECT_PATH.is_match(path))
        && query.iter().any(|(k, v)| k == "ticket" && !v.is_empty())
}

fn unavailable(status: Status) -> Response {
    if status == Status::Failed {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({
                "code": "service_failed",
                "message": "The background service could not start.",
                "action": "Run `opencode service restart` after checking the service logs.",
            }),
        );
    }
    let code = if status == Status::Stopping { "service_stopping" } else { "service_starting" };
    let mut res = json_response(StatusCode::SERVICE_UNAVAILABLE, &json!({ "code": code }));
    res.headers_mut().insert("retry-after", HeaderValue::from_static("1"));
    res
}

fn info_response(app: &App, status: Status) -> Response {
    let info = app.meta.info(None);
    let code = match status {
        Status::Ready => StatusCode::OK,
        Status::Failed => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut body = serde_json::to_value(&info).unwrap_or_default();
    if let Some(object) = body.as_object_mut() {
        object.insert("rally".into(), app.meta.rally_info());
    }
    let mut res = json_response(code, &body);
    if matches!(status, Status::Starting | Status::Stopping) {
        res.headers_mut().insert("retry-after", HeaderValue::from_static("1"));
    }
    res
}

/// Merge the `rally` identity block into a ready `GET /api/info` response.
/// The generated `ServerInfo` type is the upstream shape and cannot carry
/// it, so the gate (inside the compression layer, body still plain JSON)
/// adds it here. Any failure leaves the original response untouched.
async fn with_rally_info(app: &App, res: Response) -> Response {
    if !res.status().is_success() {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
        return Response::from_parts(parts, axum::body::Body::empty());
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let Some(object) = value.as_object_mut() else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    object.insert("rally".into(), app.meta.rally_info());
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(serde_json::to_vec(&value).unwrap_or_default()))
}

/// `dispatch` (upstream process.ts): `/api/info` before ready, process-level auth (also for
/// unknown routes and `/openapi.json`), readiness 503s.
pub(crate) async fn gate(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let query = parse_query(req.uri().query());
    let status = app.status();
    let ready = status == Status::Ready;
    if req.method() == Method::GET && path == "/api/info" && !ready {
        if !app.auth.authorized_request(&query, req.headers()) {
            return unauthorized_response(req.headers());
        }
        return info_response(&app, status);
    }
    if !is_pairing_connect(&path)
        && (!ready || !has_pty_ticket(&path, &query))
        && !app.auth.authorized_request(&query, req.headers())
    {
        return unauthorized_response(req.headers());
    }
    if ready {
        let is_info = req.method() == Method::GET && path == "/api/info";
        let res = next.run(req).await;
        return if is_info { with_rally_info(&app, res).await } else { res };
    }
    unavailable(status).into_response()
}
