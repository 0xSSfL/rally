//! Relay-backed HTTP channel: enter another machine's `rally serve` without SSH.
//!
//! The fleet rail names remote devices, but a frame carries no TCP address for
//! them (the relay forwards ciphertext, it never dials). To give the TUI an
//! ordinary `http://127.0.0.1:<port>` endpoint we run a tiny **local proxy**:
//!
//! ```text
//! TUI ──HTTP──▶ local proxy ──ChatOp::Http (sealed)──▶ relay
//!                                                       │
//!                              remote `rally serve` heartbeat ◀┘
//!                                  │  local HTTP to its own server
//!                                  └──▶ ChatFrame::Response (sealed) ──▶ proxy ──▶ TUI
//! ```
//!
//! The proxy lives in this process for as long as it runs (the task is spawned
//! on the Tokio runtime and cached by device id), so the TUI's API client needs
//! no changes: it just talks HTTP to loopback. Every request and response is
//! sealed with the same X25519/AES scheme [`crate::chat`] uses — the relay only
//! ever sees opaque frames. There is no SSH tunnel and no direct network path
//! to the remote machine.
//!
//! # Limitations
//!
//! Responses are buffered into a **single** frame. Long-lived streams
//! (`GET /api/event` SSE, and the PTY WebSocket handshake) therefore do not
//! stream: the local request is cut short after [`STREAM_LOCAL_TIMEOUT`] and
//! whatever bytes arrived are replayed as one response. The TUI can still read
//! sessions, chats, prompts and permissions through the bridge; live push
//! events are not delivered continuously.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use axum::body::{Body, to_bytes};
use axum::extract::{Request as AxumRequest, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::any;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::chat::{self, ChatOp};
use crate::config::ConnectConfig;

/// Upper bound for one HTTP request body and one response body in a frame.
/// Frames ride in a JSON field on the relay, so they must stay bounded.
pub const MAX_HTTP_BODY: usize = 4 * 1024 * 1024;
/// How long the responder waits on its own `rally serve` for a normal request.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(20);
/// A stream (SSE) never ends on its own. Collect a short batch and replay it as
/// one response; the TUI reconnects and asks for the next batch. Kept small so a
/// round trip (responder poll + this wait + requester poll) fits inside the TUI's
/// 2 s SSE connect timeout. This is batching, not a true live stream.
const STREAM_LOCAL_TIMEOUT: Duration = Duration::from_millis(900);
/// Requester-side ceiling for one call, a little above the local timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
const STREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

/// What the answering machine needs to reach **its own** `rally serve`.
/// Built from its service registration/config in the `rally` binary and passthrough to the
/// responder by [`crate::presence`]; never sent over the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpBridge {
    /// Base URL of the local server, e.g. `http://127.0.0.1:4096`.
    pub base_url: String,
    /// Basic-auth password (username `opencode`), read from the local service config.
    pub password: Option<String>,
}

/// The `data` of a `chat.response` to a `ChatOp::Http`. Body is base64 so binary
/// responses (media blobs) survive the JSON frame intact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpReply {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: String,
    #[serde(default)]
    pub done: bool,
}

/// Forward one translated request to the local `rally serve` and buffer its answer.
///
/// Hop-by-hop headers and `authorization` are dropped: the loopback proxy has no
/// password, and the answering machine authenticates with its own service password.
pub async fn forward_local(
    bridge: &HttpBridge,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
    stream: bool,
) -> std::result::Result<HttpReply, String> {
    let parsed = Method::from_bytes(method.as_bytes()).map_err(|e| format!("bad method {method}: {e}"))?;
    let mut url = format!("{}{}", bridge.base_url.trim_end_matches('/'), path);
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(if stream { STREAM_LOCAL_TIMEOUT } else { LOCAL_TIMEOUT })
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let mut req = client.request(parsed, &url);
    for (name, value) in headers {
        if is_hop_by_hop(name)
            || name.eq_ignore_ascii_case("authorization")
            || name.eq_ignore_ascii_case("host")
            || name.eq_ignore_ascii_case("content-length")
        {
            continue;
        }
        req = req.header(name, value);
    }
    if let Some(password) = &bridge.password {
        req = req.basic_auth("opencode", Some(password));
    }
    if !body.is_empty() {
        req = req.body(body.to_vec());
    }

    let mut resp = req.send().await.map_err(|e| format!("local request failed: {e}"))?;
    let status = resp.status().as_u16();
    let reply_headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter(|(name, _)| !is_hop_by_hop(name.as_str()))
        .map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
        .collect();

    // `chunk()` lets us keep the bytes received before a stream deadline cuts the
    // response short, instead of losing them to `bytes()`' all-or-nothing read.
    let timeout = if stream { STREAM_LOCAL_TIMEOUT } else { LOCAL_TIMEOUT };
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, resp.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                out.extend_from_slice(&chunk);
                if out.len() >= MAX_HTTP_BODY {
                    break;
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(e)) => return Err(format!("reading local response: {e}")),
            Err(_) => break, // stream cut short: replay what we have
        }
    }
    Ok(HttpReply { status, headers: reply_headers, body: B64.encode(&out), done: true })
}

/// Connection and transfer headers must not be replayed through a second hop.
fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization" | "te" | "trailer"
            | "transfer-encoding" | "upgrade" | "content-length"
    )
}

// ---------------------------------------------------------------------------------------------
// Requester: one local HTTP listener per target device.

struct ProxyState {
    config: ConnectConfig,
    target: String,
}

static PROXIES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn proxies() -> &'static Mutex<HashMap<String, String>> {
    PROXIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bind a loopback HTTP listener that tunnels every request to `target` through
/// the encrypted relay, and return its base URL. Repeated calls for the same
/// device reuse one listener, so the TUI keeps a stable endpoint.
///
/// Must be called from within a Tokio runtime (the `switch_env_hook` is).
pub fn start(config: ConnectConfig, target: &str) -> Result<String> {
    if let Some(url) = proxies().lock().unwrap().get(target) {
        return Ok(url.clone());
    }
    let handle = tokio::runtime::Handle::try_current().context("starting a relay proxy needs a Tokio runtime")?;
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").context("binding relay proxy")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;

    let app = Router::new().fallback(any(proxy_handler)).with_state(std::sync::Arc::new(ProxyState {
        config: config.clone(),
        target: target.to_string(),
    }));
    {
        // `from_std` attaches the socket to the current reactor.
        let _guard = handle.enter();
        let listener = tokio::net::TcpListener::from_std(std_listener)?;
        handle.spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::warn!(error = %e, "relay HTTP proxy stopped");
            }
        });
    }

    let url = format!("http://{addr}");
    let mut map = proxies().lock().unwrap();
    let url = map.entry(target.to_string()).or_insert(url).clone();
    Ok(url)
}

/// Translate one inbound HTTP request into a sealed `ChatOp::Http` and replay the reply.
async fn proxy_handler(State(state): State<std::sync::Arc<ProxyState>>, req: AxumRequest) -> AxumResponse {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let stream = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/event-stream"));
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter(|(name, _)| !is_hop_by_hop(name.as_str()))
        .map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
        .collect();
    let body = match to_bytes(req.into_body(), MAX_HTTP_BODY).await {
        Ok(bytes) => bytes.to_vec(),
        Err(e) => return bad_gateway(format!("reading proxy request: {e}")),
    };

    let op = ChatOp::Http {
        method,
        path,
        query,
        headers,
        body: B64.encode(&body),
        stream,
    };
    let timeout = if stream { STREAM_REQUEST_TIMEOUT } else { REQUEST_TIMEOUT };
    let data = match chat::request(&state.config, &state.target, op, timeout).await {
        Ok(data) => data,
        Err(e) => return bad_gateway(e.to_string()),
    };
    let reply: HttpReply = match serde_json::from_value::<HttpReply>(data) {
        Ok(reply) => reply,
        Err(e) => return bad_gateway(format!("bad reply from remote: {e}")),
    };
    let bytes = match B64.decode(reply.body.as_bytes()) {
        Ok(bytes) => bytes,
        Err(e) => return bad_gateway(format!("bad reply body from remote: {e}")),
    };
    let mut builder = axum::response::Response::builder().status(reply.status);
    for (name, value) in reply.headers {
        builder = builder.header(name, value);
    }
    builder.body(Body::from(bytes)).unwrap_or_else(|e| bad_gateway(format!("building reply: {e}")))
}

fn bad_gateway(message: String) -> AxumResponse {
    (StatusCode::BAD_GATEWAY, Json(json!({ "_tag": "RelayProxyError", "message": message }))).into_response()
}

/// Test-only: forget cached proxies so a fresh listener is bound.
#[cfg(test)]
pub fn reset_for_test() {
    if let Some(map) = PROXIES.get() {
        map.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Request;
    use serde_json::{Value, json};

    #[test]
    fn http_op_and_reply_round_trip() {
        let op = ChatOp::Http {
            method: "POST".into(),
            path: "/api/session/ses_1/prompt".into(),
            query: "location[directory]=/repo".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: B64.encode(b"{\"text\":\"hi\"}"),
            stream: false,
        };
        let frame = chat::ChatFrame::Request { id: "chat-http".into(), op };
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["op"]["op"], "chat.http");
        assert_eq!(value["op"]["method"], "POST");
        assert_eq!(serde_json::from_value::<chat::ChatFrame>(value).unwrap(), frame);

        let reply = HttpReply { status: 201, headers: vec![("content-type".into(), "application/json".into())], body: B64.encode(b"ok"), done: true };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(serde_json::from_value::<HttpReply>(value).unwrap(), reply);
    }

    #[tokio::test]
    async fn http_op_without_a_bridge_answers_with_an_error() {
        let db = rally_storage::Database::memory().unwrap();
        let machine = chat::Machine { id: "dev".into(), name: "dev".into() };
        let op = ChatOp::Http {
            method: "GET".into(),
            path: "/api/info".into(),
            query: String::new(),
            headers: vec![],
            body: String::new(),
            stream: false,
        };
        let err = chat::answer(&db, None, &machine, &op, None).await.unwrap_err();
        assert!(err.contains("no local HTTP bridge"), "{err}");
    }

    #[tokio::test]
    async fn forward_local_sends_basic_auth_and_replays_the_body() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(any(|req: Request| async move {
            let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let path = req.uri().path().to_string();
            let query = req.uri().query().unwrap_or("").to_string();
            let want = format!("Basic {}", B64.encode("opencode:s3cret"));
            Json(json!({ "auth": auth, "path": path, "query": query, "ok": auth == want })).into_response()
        }));
        let server = tokio::spawn(axum::serve(listener, app).into_future());

        let bridge = HttpBridge { base_url, password: Some("s3cret".into()) };
        let reply = forward_local(
            &bridge,
            "GET",
            "/api/info",
            "a=1&b=2",
            &[("authorization".into(), "Basic forged".into()), ("x-opencode-directory".into(), "/repo".into())],
            b"",
            false,
        )
        .await
        .unwrap();

        assert_eq!(reply.status, 200);
        assert!(reply.done);
        let body: Value = serde_json::from_slice(&B64.decode(reply.body).unwrap()).unwrap();
        assert_eq!(body["path"], "/api/info");
        assert_eq!(body["query"], "a=1&b=2");
        assert_eq!(body["ok"], true, "the local password must replace the proxy's authorization");
        server.abort();
    }

    /// Exercise the axum proxy handler against a stub relay + stub responder,
    /// using the *real* `ChatOp::Http` sealing and `chat::request` poll loop.
    #[cfg(feature = "relay")]
    #[tokio::test]
    async fn proxy_round_trips_a_request_through_the_relay() {
        use crate::chat::{ChatFrame, Machine};
        use crate::crypto::Keypair;
        use crate::protocol::Device;
        use crate::{client, multi};

        let relay_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_url = format!("http://{}", relay_listener.local_addr().unwrap());
        let relay = tokio::spawn(axum::serve(relay_listener, crate::relay::router(crate::relay::state())).into_future());

        let alice_key = Keypair::generate();
        let bob_key = Keypair::generate();
        let config = |name: &str, key: &Keypair, account: &str| {
            let device = Device { id: format!("{name}-device"), name: name.into(), public_key: key.public_b64(), harnesses: vec![], last_seen: 0 };
            let (relay, account, secret) = (relay_url.clone(), account.to_string(), key.secret_b64());
            async move {
                let token = client::register(&relay, &account, device.clone()).await.unwrap();
                ConnectConfig { relay, account, device, secret, token, extra: vec![] }
            }
        };
        let alice = config("alice", &alice_key, "gh:1").await;
        let bob = config("bob", &bob_key, "gh:1").await;

        // Bob's own `rally serve`: a stub that echoes method/path/auth.
        let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_url = format!("http://{}", local_listener.local_addr().unwrap());
        let local_app = Router::new().fallback(any(|req: Request| async move {
            let method = req.method().to_string();
            let path = req.uri().path().to_string();
            let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            Json(json!({ "method": method, "path": path, "auth": auth })).into_response()
        }));
        let local = tokio::spawn(axum::serve(local_listener, local_app).into_future());
        let bridge = HttpBridge { base_url: local_url, password: Some("pw".into()) };

        // Bob's responder loop: decrypt, answer with the real `chat::respond`, seal back.
        let (bob_cfg, bob_key_local, bridge_local, relay_local) = (bob.clone(), bob_key.clone(), bridge.clone(), relay_url.clone());
        let responder = tokio::spawn(async move {
            let db = rally_storage::Database::memory().unwrap();
            let machine = Machine { id: bob_cfg.device.id.clone(), name: bob_cfg.device.name.clone() };
            for _ in 0..200 {
                let devices = multi::all_devices(&bob_cfg).await.unwrap_or_default();
                let frames = client::poll_frames(&relay_local, &bob_cfg.token, &bob_cfg.device.id).await.unwrap_or_default();
                for frame in frames {
                    let Some(sender) = devices.iter().find(|d| d.id == frame.from) else { continue };
                    let Ok(plain) = bob_key_local.decrypt(&sender.public_key, &frame.ciphertext) else { continue };
                    let Ok(chat) = serde_json::from_slice::<ChatFrame>(&plain) else { continue };
                    let Some(reply) = chat::respond(&db, None, &machine, &chat, &bob_cfg.device.id, &frame.from, &bob_key_local, &devices, Some(&bridge_local)).await else {
                        continue;
                    };
                    let _ = client::send_frame(&relay_local, &reply).await;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });

        // The proxy under test.
        reset_for_test();
        let proxy_url = start(alice.clone(), "bob-device").unwrap();

        let http = reqwest::Client::new();
        let response = http
            .post(format!("{proxy_url}/api/session/ses_1/prompt"))
            .json(&json!({"text":"hi"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["method"], "POST");
        assert_eq!(body["path"], "/api/session/ses_1/prompt");
        assert_eq!(body["auth"], format!("Basic {}", B64.encode("opencode:pw")));

        responder.abort();
        local.abort();
        relay.abort();
    }
}
