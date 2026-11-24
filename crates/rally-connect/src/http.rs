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
//! # Streaming
//!
//! `GET /api/event` is an endless SSE body, so it cannot be buffered into one
//! frame: a batch that is cut at a deadline loses whatever fired after the cut,
//! and a body truncated mid-frame surfaces at the client as
//! `error decoding response body`.
//!
//! A streaming request is instead answered in **cursor-addressed chunks**. The
//! proxy names a `stream_id` and sends the `cursor` (the number of bytes it
//! already has); the answering machine keeps **one** upstream connection per
//! stream, buffers what it reads, and replies with the bytes after the cursor,
//! `done: false` while more follows. An event that fires while the requester is
//! between two chunks is still in the buffer when it asks again, so nothing is
//! lost and no second upstream connection is opened per poll.
//!
//! Both directions are additive on the wire: a peer that does not know the new
//! fields ignores them and keeps its old single-batch behaviour, and a reply
//! without them is read as one complete body (see [`HttpReply::done`]).
//!
//! # Limitations
//!
//! The PTY WebSocket handshake (`GET /api/terminal/...` with `upgrade`) still
//! does not work through the bridge: a WebSocket needs the connection to stay
//! open in both directions, which this request/response tunnel does not model.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request as AxumRequest, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::any;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use futures::stream;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::watch;

use crate::chat::{self, ChatOp};
use crate::config::ConnectConfig;

/// Upper bound for one HTTP request body and one response body in a frame.
/// Frames ride in a JSON field on the relay, so they must stay bounded.
pub const MAX_HTTP_BODY: usize = 4 * 1024 * 1024;
/// How long the responder waits on its own `rally serve` for a normal request.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the old batched path collects one SSE batch before replaying it.
/// Kept small so a round trip (responder poll + this wait + requester poll)
/// still fits inside the TUI's 2 s SSE connect timeout.
const STREAM_LOCAL_TIMEOUT: Duration = Duration::from_millis(900);
/// Requester-side ceiling for one non-streaming call, above the local timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// Requester-side ceiling for one streaming chunk. A chunk is answered from a
/// buffer, so this only has to cover the relay round trip plus the linger.
const STREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

/// Hard byte cap for one stream session's unread buffer.
///
/// The pump stops reading upstream while the buffer is past this, so a fast SSE
/// peer and a slow requester slow the feed down instead of growing it. Bytes
/// already handed to the requester stay until its next cursor acknowledges them
/// (so a reply lost in transit can simply be re-read), which adds at most one
/// [`MAX_HTTP_BODY`] slice — about 5 MiB per stream, and at most
/// [`MAX_STREAM_SESSIONS`] streams.
const STREAM_BUFFER_CAP: usize = 1024 * 1024;
/// How long one chunk request waits for news before answering empty, so no
/// frame sits in the relay queue while the stream is simply idle.
const STREAM_LINGER: Duration = Duration::from_millis(400);
/// How long the first chunk waits for the upstream status line. Below
/// [`STREAM_REQUEST_TIMEOUT`] so the requester gets a real error, not a timeout.
const STREAM_OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// A stream nobody asked about for this long is reaped, upstream connection and
/// all. The proxy releases its own streams immediately (see [`StreamGuard`], a
/// `close: true` on drop); this is only the backstop for a requester that
/// vanished without saying so.
const STREAM_IDLE_TTL: Duration = Duration::from_secs(30);
const STREAM_SWEEP: Duration = Duration::from_secs(5);
/// Bounds the memory the registry can pin: 16 streams × ~5 MiB.
const MAX_STREAM_SESSIONS: usize = 16;
/// How many empty ("nothing yet") replies one downstream body tolerates before
/// it gives up. At [`STREAM_LINGER`] each this is roughly six minutes, i.e. an
/// idle stream stays up past the TUI's 45 s idle watchdog but a misbehaving
/// peer cannot spin forever.
const MAX_EMPTY_REPLIES: u32 = 900;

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
    /// `true` when this reply is the whole answer, `false` when more follows.
    ///
    /// An absent field means `true`, which is what a pre-streaming peer sent:
    /// it always answered in one batch, so a reply without `done` is complete
    /// by definition and must not be polled again.
    #[serde(default = "complete")]
    pub done: bool,
    /// Echo of the requester's stream id, so a reply is never folded into the
    /// wrong stream. Absent from a pre-streaming peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
    /// Absolute byte offset just after `body`: what the requester asks for next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
}

fn complete() -> bool {
    true
}

/// `usize` to `u64` without an `as` cast. A length that cannot be represented
/// saturates instead of wrapping into a bogus cursor.
fn len_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Connection and transfer headers must not be replayed through a second hop.
fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization" | "te" | "trailer"
            | "transfer-encoding" | "upgrade" | "content-length"
    )
}

/// Build a request for this machine's own `rally serve`.
///
/// Hop-by-hop headers and the caller's `authorization` are dropped: the loopback
/// proxy has no password, and the answering machine authenticates with its own
/// service password.
fn local_request(
    client: &reqwest::Client,
    bridge: &HttpBridge,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> std::result::Result<reqwest::RequestBuilder, String> {
    let parsed = Method::from_bytes(method.as_bytes()).map_err(|e| format!("bad method {method}: {e}"))?;
    let mut url = format!("{}{}", bridge.base_url.trim_end_matches('/'), path);
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    let mut req = client.request(parsed, &url);
    for (name, value) in headers {
        if is_hop_by_hop(name) || name.eq_ignore_ascii_case("authorization") || name.eq_ignore_ascii_case("host") {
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
    Ok(req)
}

/// The status line is replayed once per stream, so a stream's later chunks must
/// keep the head identical: capture it here, minus what a second hop cannot
/// honestly repeat (the body is re-framed, and `reqwest` already decompressed
/// it, so the original length and encoding no longer describe these bytes).
fn response_headers(resp: &reqwest::Response) -> Vec<(String, String)> {
    resp.headers()
        .iter()
        .filter(|(name, _)| {
            let name = name.as_str();
            !is_hop_by_hop(name) && !name.eq_ignore_ascii_case("content-encoding")
        })
        .map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
        .collect()
}

/// Forward one translated request to the local `rally serve` and buffer its answer.
///
/// This is the pre-streaming path: one request, one complete body. It still
/// serves a requester that sends no `stream_id` (an older peer) and the
/// non-streaming requests of a current one.
pub async fn forward_local(
    bridge: &HttpBridge,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
    stream: bool,
) -> std::result::Result<HttpReply, String> {
    let timeout = if stream { STREAM_LOCAL_TIMEOUT } else { LOCAL_TIMEOUT };
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let req = local_request(&client, bridge, method, path, query, headers, body)?;

    let mut resp = req.send().await.map_err(|e| format!("local request failed: {e}"))?;
    let status = resp.status().as_u16();
    let reply_headers = response_headers(&resp);

    // `chunk()` lets us keep the bytes received before a stream deadline cuts the
    // response short, instead of losing them to `bytes()`' all-or-nothing read.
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
    Ok(HttpReply { status, headers: reply_headers, body: B64.encode(&out), done: true, stream_id: None, cursor: None })
}

// ---------------------------------------------------------------------------------------------
// Responder: one buffered upstream connection per stream, addressed by a cursor.

/// The status line and headers of the upstream answer, captured once.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StreamHead {
    status: u16,
    headers: Vec<(String, String)>,
}

/// Everything a stream session keeps between two requests.
///
/// `bytes` always starts at the absolute offset `base`. Bytes handed to the
/// requester stay in the buffer until the *next* request acknowledges them, so
/// a reply lost in transit can be asked for again instead of skipping events;
/// the buffer therefore holds at most [`STREAM_BUFFER_CAP`] unread bytes plus
/// one already-served slice.
#[derive(Default)]
struct StreamState {
    head: Option<std::result::Result<StreamHead, String>>,
    base: u64,
    bytes: Vec<u8>,
    ended: bool,
}

/// One long-lived upstream connection to this machine's own `rally serve`.
///
/// The pump task owns the `reqwest::Response` and appends every chunk it reads;
/// answers only read `state` and never touch the connection, so two requests can
/// never split a frame or race each other for bytes. No lock is ever held across
/// an `.await`: every guard lives inside a block that ends before the wait.
struct StreamSession {
    state: Mutex<StreamState>,
    /// Bumped after every mutation. A waiter subscribes *before* reading the
    /// state, so a change between the read and the wait is never missed.
    generation: watch::Sender<u64>,
    /// The requester's cursor, for backpressure. The pump stops reading while
    /// the buffer is full and resumes when the cursor moves.
    acked: watch::Sender<u64>,
    /// Set when the session is reaped or cancelled; the pump stops and drops the
    /// upstream connection.
    closed: watch::Sender<bool>,
    last_used: Mutex<Instant>,
}

impl StreamSession {
    fn new() -> Self {
        Self {
            state: Mutex::new(StreamState::default()),
            generation: watch::channel(0).0,
            acked: watch::channel(0).0,
            closed: watch::channel(false).0,
            last_used: Mutex::new(Instant::now()),
        }
    }

    fn bump(&self) {
        self.generation.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Stop the pump and drop the upstream connection.
    fn close(&self) {
        let _ = self.closed.send(true);
        self.bump();
    }
}

/// One stream = one requester device plus the id the requester picked. Two TUIs
/// on the same machine, or two tabs, therefore never share a buffer.
type StreamKey = (String, String);

static STREAMS: OnceLock<Mutex<HashMap<StreamKey, Arc<StreamSession>>>> = OnceLock::new();
static REAPER: OnceLock<()> = OnceLock::new();

fn streams() -> &'static Mutex<HashMap<StreamKey, Arc<StreamSession>>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A poisoned lock only means some other request panicked while holding it; the
/// map is still a valid hash map, so recovering is better than a second panic.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn remove_session(key: &StreamKey) {
    let removed = lock(streams()).remove(key);
    if let Some(session) = removed {
        session.close();
        tracing::debug!(stream_id = %key.1, "relay stream released");
    }
}

/// Drop sessions nobody asked about for `ttl` and stop their upstream
/// connections. Returns how many went away.
fn sweep_streams(ttl: Duration) -> usize {
    let expired: Vec<StreamKey> = {
        let map = lock(streams());
        map.iter()
            .filter(|(_, s)| lock(&s.last_used).elapsed() >= ttl)
            .map(|(k, _)| k.clone())
            .collect()
    };
    for key in &expired {
        remove_session(key);
    }
    expired.len()
}

/// Evict the least recently used session to make room. A vanished requester
/// must never be able to pin the registry and deny new streams.
fn evict_oldest() {
    let oldest = {
        let map = lock(streams());
        map.iter()
            .map(|(k, s)| (k.clone(), *lock(&s.last_used)))
            .min_by_key(|(_, at)| *at)
            .map(|(k, _)| k)
    };
    if let Some(key) = oldest {
        remove_session(&key);
    }
}

fn ensure_reaper() {
    REAPER.get_or_init(|| {
        // Without a runtime (a synchronous caller) there is nothing to reap.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        handle.spawn(async move {
            let mut ticker = tokio::time::interval(STREAM_SWEEP);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                sweep_streams(STREAM_IDLE_TTL);
            }
        });
    });
}

/// Read one event stream from the local server into a session buffer until it
/// ends, the session is closed, or the requester falls too far behind.
async fn pump(
    session: Arc<StreamSession>,
    bridge: HttpBridge,
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) {
    let mut closed = session.closed.subscribe();
    let opened = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let req = local_request(&client, &bridge, &method, &path, &query, &headers, &body)?;
        req.send().await.map_err(|e| format!("local request failed: {e}"))
    }
    .await;

    let mut resp = match opened {
        Ok(resp) => resp,
        Err(error) => {
            lock(&session.state).head = Some(Err(error));
            session.bump();
            return;
        }
    };
    {
        let mut state = lock(&session.state);
        state.head = Some(Ok(StreamHead { status: resp.status().as_u16(), headers: response_headers(&resp) }));
    }
    tracing::debug!(status = resp.status().as_u16(), path = %path, "relay stream opened");
    session.bump();

    let mut acked = session.acked.subscribe();
    loop {
        if session.is_closed() {
            break;
        }
        // Backpressure: while the requester is behind, do not read. The wait is
        // bounded so a lost wake-up cannot wedge the pump forever.
        let full = {
            let state = lock(&session.state);
            state.bytes.len() > STREAM_BUFFER_CAP
        };
        if full {
            tokio::select! {
                _ = acked.changed() => {}
                _ = closed.changed() => break,
                _ = tokio::time::sleep(STREAM_LINGER) => {}
            }
            continue;
        }
        // `chunk()` is polled first so a close never cancels a read mid-frame.
        // `chunk()` is cancel-safe: dropping it keeps the bytes already buffered.
        tokio::select! {
            biased;
            chunk = resp.chunk() => match chunk {
                Ok(Some(bytes)) => {
                    let mut state = lock(&session.state);
                    state.bytes.extend_from_slice(&bytes);
                    drop(state);
                    session.bump();
                }
                Ok(None) => {
                    lock(&session.state).ended = true;
                    session.bump();
                    break;
                }
                Err(error) => {
                    tracing::debug!(error = %error, "relay stream upstream failed");
                    lock(&session.state).ended = true;
                    session.bump();
                    break;
                }
            },
            _ = closed.changed() => break,
        }
    }
    // Whatever the reason, the stream is over: a later cursor must see `done`.
    lock(&session.state).ended = true;
    session.bump();
}

/// One pass over a session: either a reply to send, or a wait.
enum Plan {
    /// Headers are not in yet: keep waiting for the upstream to answer.
    Opening,
    /// Nothing new yet: answer empty rather than hold a frame, then wait.
    Idle(HttpReply),
    /// Bytes (or the end of the stream) are ready.
    Reply(HttpReply),
    /// The upstream never answered or failed: report it.
    Fail(String),
}

/// What [`take_chunk`] found in the buffer.
#[derive(Debug)]
enum Take {
    Reply(HttpReply),
    /// No bytes yet and the stream is still open.
    Nothing,
}

/// Pull the next slice out of a session buffer.
///
/// `cursor` is absolute and is the requester's only claim about what it has:
///
/// - `None` starts at the beginning;
/// - a cursor past the end is a bogus frame and is refused, never clamped into
///   invented bytes or wrapped around;
/// - a cursor before `base` would silently skip events (the buffer trimmed past
///   it), so it is refused too — the requester then restarts the stream and
///   re-reads from `server.connected` instead of losing frames invisibly.
///
/// An acknowledged prefix is dropped here, so the buffer tracks unread bytes
/// rather than everything since the stream began.
fn take_chunk(
    state: &mut StreamState,
    head: &StreamHead,
    cursor: Option<u64>,
    stream_id: &str,
) -> std::result::Result<Take, String> {
    let end = state.base.saturating_add(len_u64(state.bytes.len()));
    if let Some(want) = cursor {
        if want < state.base {
            return Err(format!("cursor {want} is before the buffered start {}; restart the stream", state.base));
        }
        if want > end {
            return Err(format!("cursor {want} is past the end of the stream ({end})"));
        }
        let drop_n = usize::try_from(want.saturating_sub(state.base)).unwrap_or(0).min(state.bytes.len());
        if drop_n > 0 {
            state.bytes.drain(..drop_n);
            state.base = want;
        }
    }
    let take = state.bytes.len().min(MAX_HTTP_BODY);
    if take == 0 && !state.ended {
        return Ok(Take::Nothing);
    }
    let body = B64.encode(&state.bytes[..take]);
    let next = state.base.saturating_add(len_u64(take));
    // `done` only when the stream has ended *and* this slice reaches its end.
    let done = state.ended && take == state.bytes.len();
    Ok(Take::Reply(HttpReply {
        status: head.status,
        headers: head.headers.clone(),
        body,
        done,
        stream_id: Some(stream_id.to_string()),
        cursor: Some(next),
    }))
}

/// An empty reply for a stream that is merely quiet: no bytes, more to come.
/// Only reached when the buffer holds nothing and the stream is still open, so
/// `done` is false by construction.
fn quiet_reply(state: &StreamState, head: &StreamHead, stream_id: &str) -> HttpReply {
    HttpReply {
        status: head.status,
        headers: head.headers.clone(),
        body: String::new(),
        done: false,
        stream_id: Some(stream_id.to_string()),
        cursor: Some(state.base.saturating_add(len_u64(state.bytes.len()))),
    }
}

/// Answer one chunk of a stream: the bytes after `cursor`, up to
/// [`MAX_HTTP_BODY`], with `done: false` while the stream is still open.
///
/// The first call (for a new `stream_id`) opens the upstream connection; every
/// later call is served from the buffer, which the pump keeps filling, so an
/// event that fires while the requester is between two calls is still there when
/// it asks again.
pub async fn answer_stream(
    bridge: &HttpBridge,
    requester: &str,
    stream_id: &str,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
    cursor: Option<u64>,
) -> std::result::Result<HttpReply, String> {
    ensure_reaper();
    let key: StreamKey = (requester.to_string(), stream_id.to_string());

    // Look the session up (or make room for it) and drop the map guard before
    // any await; the `Arc` is what keeps it alive.
    let (session, created) = {
        let existing = lock(streams()).get(&key).cloned();
        match existing {
            Some(session) => (session, false),
            None => {
                if lock(streams()).len() >= MAX_STREAM_SESSIONS {
                    evict_oldest();
                }
                let mut map = lock(streams());
                match map.get(&key) {
                    Some(session) => (session.clone(), false),
                    None => {
                        if map.len() >= MAX_STREAM_SESSIONS {
                            // Every slot was re-created between the two locks;
                            // refuse rather than evict another live stream.
                            return Err("too many open streams on this machine".into());
                        }
                        let session = Arc::new(StreamSession::new());
                        map.insert(key.clone(), session.clone());
                        (session, true)
                    }
                }
            }
        }
    };
    *lock(&session.last_used) = Instant::now();
    if created {
        tracing::debug!(stream_id, path, "relay stream created");
        tokio::spawn(pump(
            session.clone(),
            bridge.clone(),
            method.to_string(),
            path.to_string(),
            query.to_string(),
            headers.to_vec(),
            body.to_vec(),
        ));
    }

    // Subscribe before touching the state: a change that lands in between then
    // wakes this waiter immediately instead of after the linger.
    let mut rx = session.generation.subscribe();
    let opening_deadline = Instant::now() + STREAM_OPEN_TIMEOUT;
    let idle_deadline = Instant::now() + STREAM_LINGER;

    loop {
        if session.is_closed() {
            remove_session(&key);
            return Err("stream closed".into());
        }
        // One pass under the lock: read the buffer, or learn what to wait for.
        // No guard survives this block.
        let plan = {
            let mut state = lock(&session.state);
            match state.head.clone() {
                Some(Err(error)) => Ok(Plan::Fail(error)),
                None => Ok(Plan::Opening),
                Some(Ok(head)) => take_chunk(&mut state, &head, cursor, stream_id).map(|take| match take {
                    Take::Reply(reply) => Plan::Reply(reply),
                    Take::Nothing => Plan::Idle(quiet_reply(&state, &head, stream_id)),
                }),
            }
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                remove_session(&key);
                return Err(error);
            }
        };

        match plan {
            Plan::Fail(error) => {
                remove_session(&key);
                return Err(error);
            }
            Plan::Reply(reply) => {
                let acked = reply.cursor.unwrap_or(0);
                let done = reply.done;
                // Tell the pump how far the requester has got: it stops reading
                // while the buffer is a whole cap ahead.
                let _ = session.acked.send(acked);
                tracing::debug!(stream_id, cursor = acked, done, "relay stream chunk sent");
                if done {
                    remove_session(&key);
                }
                return Ok(reply);
            }
            Plan::Idle(quiet) => {
                let left = idle_deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    // Silence means "nothing yet": answer empty and let the
                    // requester ask again, so no frame sits in the relay queue.
                    return Ok(quiet);
                }
                let _ = tokio::time::timeout(left, rx.changed()).await;
            }
            Plan::Opening => {
                let left = opening_deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    remove_session(&key);
                    return Err("the local server did not answer the stream".into());
                }
                let _ = tokio::time::timeout(left, rx.changed()).await;
            }
        }
    }
}

/// Stop a stream and release its upstream connection. Called when the requester
/// goes away for good, so a vanished TUI cannot leak a socket on this machine.
pub fn close_stream(requester: &str, stream_id: &str) {
    remove_session(&(requester.to_string(), stream_id.to_string()));
}

// ---------------------------------------------------------------------------------------------
// Requester: one local HTTP listener per target device.

/// One slice of a stream, plus the upstream head on the first slice.
struct Chunk {
    status: u16,
    headers: Vec<(String, String)>,
    bytes: Bytes,
}

/// One stream the TUI is reading from a remote machine.
///
/// `cursor` is the number of bytes already handed downstream. A reconnect starts
/// a fresh stream (the TUI insists the first frame of any connection is
/// `server.connected`, exactly as the real server sends it), so this cursor only
/// ever advances inside one HTTP response.
struct Downstream {
    stream_id: String,
    /// The original request, replayed (with a new cursor) for every chunk.
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    cursor: AtomicU64,
    /// The stream ended upstream: nothing more to ask for.
    finished: AtomicBool,
}

impl Downstream {
    fn new(method: String, path: String, query: String, headers: Vec<(String, String)>) -> Self {
        // Random and unique per stream: two tabs, or two machines' streams for
        // the same path, must never share a responder-side buffer.
        let stream_id = format!("str-{:08x}{:08x}", std::process::id(), rand::random::<u32>());
        Self {
            stream_id,
            method,
            path,
            query,
            headers,
            cursor: AtomicU64::new(0),
            finished: AtomicBool::new(false),
        }
    }
}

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
    if let Some(url) = lock(proxies()).get(target) {
        return Ok(url.clone());
    }
    let handle = tokio::runtime::Handle::try_current().context("starting a relay proxy needs a Tokio runtime")?;
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").context("binding relay proxy")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;

    let app = Router::new().fallback(any(proxy_handler)).with_state(Arc::new(ProxyState {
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
    let mut map = lock(proxies());
    let url = map.entry(target.to_string()).or_insert(url).clone();
    Ok(url)
}

/// Translate one inbound HTTP request into a sealed `ChatOp::Http` and replay the reply.
async fn proxy_handler(State(state): State<Arc<ProxyState>>, req: AxumRequest) -> AxumResponse {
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

    if stream {
        return stream_response(state, method, path, query, headers).await;
    }

    let op = ChatOp::Http {
        method,
        path,
        query,
        headers,
        body: B64.encode(&body),
        stream: false,
        stream_id: None,
        cursor: None,
        close: false,
    };
    let data = match chat::request(&state.config, &state.target, op, REQUEST_TIMEOUT).await {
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

/// A real streaming response.
///
/// The head is fetched eagerly, so status, headers and a failure still behave
/// like an ordinary request, and then the body keeps asking the answering
/// machine for the bytes after its cursor.
///
/// `Body::from_stream` is what makes the consumer see **one** response: hyper
/// writes the status line and headers once and then each stream item as the next
/// chunk of a single `transfer-encoding: chunked` body. The items are our
/// slices, in order and contiguous, so the bytes the TUI parses are exactly the
/// upstream SSE body — no repeated headers, no gap, no early EOF. The body ends
/// only when the upstream really ended (the TUI then reconnects, as it would to
/// a real server) or the relay failed (it reconnects and resyncs).
async fn stream_response(
    state: Arc<ProxyState>,
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
) -> AxumResponse {
    let downstream = Arc::new(Downstream::new(method, path, query, headers));
    let first = match fetch_chunk(&state, &downstream).await {
        Ok(Some(chunk)) => chunk,
        Ok(None) => {
            return (StatusCode::OK, [("content-type", "text/event-stream")], Body::empty()).into_response();
        }
        Err(e) => return bad_gateway(e.to_string()),
    };
    let Chunk { status, headers: reply_headers, bytes } = first;
    // Holds the responder-side session open, and — most importantly — releases
    // it the moment this body is dropped, i.e. when the client goes away.
    let guard = StreamGuard { state: state.clone(), downstream: downstream.clone() };
    let body_stream = stream::unfold(
        (Some(bytes), guard),
        |(pending, guard)| async move {
            match pending {
                Some(bytes) => Some((Ok::<Bytes, std::io::Error>(bytes), (None, guard))),
                None => match fetch_chunk(&guard.state, &guard.downstream).await {
                    Ok(Some(chunk)) => Some((Ok(chunk.bytes), (None, guard))),
                    Ok(None) => None,
                    Err(e) => {
                        // The relay or the peer went away. End the body cleanly
                        // rather than erroring mid-frame: the TUI's SSE client
                        // reconnects and resyncs, which is also what it does when
                        // a real server restarts.
                        tracing::debug!(error = %e, "relay HTTP stream interrupted");
                        None
                    }
                },
            }
        },
    );

    let mut builder = axum::response::Response::builder().status(status);
    for (name, value) in reply_headers {
        builder = builder.header(name, value);
    }
    builder.body(Body::from_stream(body_stream)).unwrap_or_else(|e| bad_gateway(format!("building stream: {e}")))
}

/// Releases the answering machine's stream when the body stops being read.
///
/// This is the cancellation path, not a TTL: dropping the `Body::from_stream`
/// future drops this guard, which sends `close: true` straight away. The
/// responder then stops its pump and drops its upstream connection, so a TUI
/// that is closed or switched away does not keep a socket open on the other
/// machine. The responder's idle sweep is only the backstop for a close that is
/// lost on the wire.
struct StreamGuard {
    state: Arc<ProxyState>,
    downstream: Arc<Downstream>,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        let op = ChatOp::Http {
            method: self.downstream.method.clone(),
            path: self.downstream.path.clone(),
            query: self.downstream.query.clone(),
            headers: self.downstream.headers.clone(),
            body: String::new(),
            stream: true,
            stream_id: Some(self.downstream.stream_id.clone()),
            cursor: None,
            close: true,
        };
        let state = self.state.clone();
        let stream_id = self.downstream.stream_id.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        handle.spawn(async move {
            if let Err(e) = chat::request(&state.config, &state.target, op, STREAM_REQUEST_TIMEOUT).await {
                tracing::debug!(stream_id = %stream_id, error = %e, "could not release a relay stream");
            }
        });
    }
}

/// Ask the answering machine for the bytes after the cursor, until it has some
/// (or the stream ends).
///
/// Returns `Ok(None)` when the stream is over, `Ok(Some(chunk))` with the next
/// slice, and loops over empty "nothing yet" replies so the caller only ever
/// sees data or the end. The empties are bounded: an idle stream must outlive the
/// TUI's 45 s watchdog, but a peer that answers nothing must not spin forever.
async fn fetch_chunk(state: &ProxyState, downstream: &Downstream) -> Result<Option<Chunk>> {
    for _ in 0..MAX_EMPTY_REPLIES {
        if downstream.finished.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let cursor = downstream.cursor.load(Ordering::SeqCst);
        let op = ChatOp::Http {
            method: downstream.method.clone(),
            path: downstream.path.clone(),
            query: downstream.query.clone(),
            headers: downstream.headers.clone(),
            body: String::new(),
            stream: true,
            stream_id: Some(downstream.stream_id.clone()),
            cursor: Some(cursor),
            close: false,
        };
        let data = chat::request(&state.config, &state.target, op, STREAM_REQUEST_TIMEOUT).await?;
        let reply: HttpReply = serde_json::from_value(data)?;
        if let Some(chunk) = fold_reply(downstream, reply)? {
            return Ok(Some(chunk));
        }
    }
    bail!("the stream answered nothing {MAX_EMPTY_REPLIES} times")
}

/// Fold one reply into a stream's cursor and turn it into a chunk.
///
/// Pure (no IO) so every shape another build can send is testable directly: a
/// reply with no `stream_id`/`cursor`/`done` is a pre-streaming peer's single
/// batch, and it ends the body because `done` defaults to `true`.
fn fold_reply(downstream: &Downstream, reply: HttpReply) -> Result<Option<Chunk>> {
    if let Some(id) = &reply.stream_id {
        if *id != downstream.stream_id {
            bail!("reply for stream {id}, expected {}", downstream.stream_id);
        }
    }
    let cursor = downstream.cursor.load(Ordering::SeqCst);
    let bytes = B64.decode(reply.body.as_bytes()).context("bad reply body from remote")?;
    // The peer's cursor is authoritative; fall back to counting for a peer that
    // only echoes bytes.
    let next = reply.cursor.unwrap_or_else(|| cursor.saturating_add(len_u64(bytes.len())));
    if next < cursor {
        bail!("stream cursor went backwards ({cursor} -> {next})");
    }
    downstream.cursor.store(next, Ordering::SeqCst);
    if reply.done {
        downstream.finished.store(true, Ordering::SeqCst);
    }
    tracing::debug!(
        stream_id = %downstream.stream_id,
        cursor = next,
        bytes = bytes.len(),
        done = reply.done,
        "relay stream chunk"
    );
    if bytes.is_empty() && !reply.done {
        return Ok(None);
    }
    Ok(Some(Chunk { status: reply.status, headers: reply.headers, bytes: Bytes::from(bytes) }))
}

fn bad_gateway(message: String) -> AxumResponse {
    (StatusCode::BAD_GATEWAY, Json(json!({ "_tag": "RelayProxyError", "message": message }))).into_response()
}

/// Test-only: forget cached proxies and stream sessions, so the next test starts
/// from an empty registry.
///
/// Must only be called while holding the test lock (`tests::isolate`). Clearing
/// [`STREAMS`] is only safe once the tests that use it run one at a time: an
/// assertion like "the idle sweep has nothing left" is about the whole registry,
/// so any other test's session would falsify it.
#[cfg(test)]
pub fn reset_for_test() {
    if let Some(map) = PROXIES.get() {
        lock(map).clear();
    }
    // Drain first, then close outside the map guard: `close` wakes the pump and
    // must not do so while another lookup could be waiting on the registry.
    let drained: Vec<Arc<StreamSession>> =
        lock(streams()).drain().map(|(_, session)| session).collect();
    for session in drained {
        // A session a previous test left behind still owns a pump and a socket;
        // dropping the entry without closing it would leak both.
        session.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Request;
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicUsize;

    /// Serialises the tests that touch the process-global registries
    /// ([`STREAMS`] and [`PROXIES`]).
    ///
    /// `cargo test` runs tests on parallel threads and both registries are
    /// process-wide, so a test that asserts on *global* state (for example "the
    /// idle sweep has nothing left to reap") is only sound when no other test can
    /// add or remove an entry at the same time. Taking this lock for the whole
    /// body — not just around the one assertion — is what makes those assertions
    /// exact again instead of weakening them to "at most one".
    ///
    /// It is a `tokio::sync::Mutex`, not a `std::sync::Mutex`, because the
    /// bodies are `async` and the guard has to span `.await`s (a stream chunk,
    /// a relay round trip). A std guard is `!Send`, so holding one across a
    /// suspension point blocks the runtime thread and is exactly what
    /// `async-no-lock-await` forbids; the async mutex is designed to be held
    /// across a wait. Production code never needs this: there every
    /// `StreamSession` guard is dropped *before* its wait, and this registry is
    /// only ever touched in short synchronous critical sections.
    ///
    /// A panic in a body releases the lock rather than poisoning it, so the
    /// remaining tests still run instead of hanging.
    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Hold the streaming-test lock for the rest of the test.
    async fn isolate() -> tokio::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().await
    }

    #[test]
    fn http_op_and_reply_round_trip() {
        let op = ChatOp::Http {
            method: "POST".into(),
            path: "/api/session/ses_1/prompt".into(),
            query: "location[directory]=/repo".into(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: B64.encode(b"{\"text\":\"hi\"}"),
            stream: false,
            stream_id: None,
            cursor: None,
            close: false,
        };
        let frame = chat::ChatFrame::Request { id: "chat-http".into(), op };
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["op"]["op"], "chat.http");
        assert_eq!(value["op"]["method"], "POST");
        assert_eq!(serde_json::from_value::<chat::ChatFrame>(value).unwrap(), frame);

        let reply = HttpReply {
            status: 201,
            headers: vec![("content-type".into(), "application/json".into())],
            body: B64.encode(b"ok"),
            done: true,
            stream_id: None,
            cursor: None,
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(serde_json::from_value::<HttpReply>(value).unwrap(), reply);
    }

    /// A frame written by the *old* code (no stream fields at all) must still
    /// parse, and default to the old single-batch meaning. This is what keeps a
    /// mixed fleet working during a rollout.
    #[test]
    fn a_pre_streaming_frame_and_reply_still_parse() {
        let old = json!({
            "kind": "chat.request",
            "id": "chat-1",
            "op": {
                "op": "chat.http",
                "method": "GET",
                "path": "/api/event",
                "query": "",
                "headers": [],
                "body": "",
                "stream": true
            }
        });
        let chat::ChatFrame::Request { op, .. } = serde_json::from_value(old).unwrap() else {
            panic!("expected a request");
        };
        let ChatOp::Http { stream_id, cursor, close, stream, .. } = op else {
            panic!("expected chat.http");
        };
        assert!(stream, "the old frame's stream flag must survive");
        assert_eq!((stream_id, cursor), (None, None), "no stream id: the old single-batch path");
        assert!(!close);

        // The old reply shape: no done/stream_id/cursor at all.
        let old_reply: HttpReply = serde_json::from_value(json!({
            "status": 200,
            "headers": [["content-type", "text/event-stream"]],
            "body": B64.encode(b"data: {\"a\":1}\n\n")
        }))
        .unwrap();
        assert!(old_reply.done, "an absent `done` must mean complete, as it always did");
        assert_eq!(old_reply.stream_id, None);
        assert_eq!(old_reply.cursor, None);
    }

    /// A streaming reply serializes `done: false` plus the stream id and cursor,
    /// which is what the requester uses to ask for the next slice.
    #[test]
    fn a_streaming_reply_carries_its_cursor() {
        let reply = HttpReply {
            status: 200,
            headers: vec![],
            body: B64.encode(b"data: {}\n\n"),
            done: false,
            stream_id: Some("str-1".into()),
            cursor: Some(9),
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["done"], false);
        assert_eq!(value["stream_id"], "str-1");
        assert_eq!(value["cursor"], 9);
        assert_eq!(serde_json::from_value::<HttpReply>(value).unwrap(), reply);
    }

    /// A batched answer from an older peer is one complete body: the proxy ends
    /// the HTTP body after it (the TUI reconnects) instead of polling forever.
    #[test]
    fn an_old_batched_reply_is_one_complete_body() {
        let downstream = Downstream::new("GET".into(), "/api/event".into(), String::new(), vec![]);
        let batch = b"data: {\"type\":\"server.connected\"}\n\ndata: {\"type\":\"session.updated\"}\n\n";
        let reply: HttpReply = serde_json::from_value(json!({
            "status": 200,
            "headers": [["content-type", "text/event-stream"]],
            "body": B64.encode(batch)
        }))
        .unwrap();
        let chunk = fold_reply(&downstream, reply).unwrap().expect("the batch is a chunk");
        assert_eq!(chunk.bytes.as_ref(), batch);
        assert_eq!(chunk.status, 200);
        assert!(downstream.finished.load(Ordering::SeqCst), "an old reply ends the body");
        assert_eq!(downstream.cursor.load(Ordering::SeqCst), len_u64(batch.len()));
        // A finished stream is not polled again.
        assert!(downstream.finished.load(Ordering::SeqCst));
    }

    /// A bogus cursor from a peer must be refused, never clamped into invented
    /// bytes and never wrapped around.
    #[test]
    fn a_cursor_past_the_end_is_an_error() {
        let mut state = StreamState { head: None, base: 0, bytes: b"data: {}\n\n".to_vec(), ended: false };
        let head = StreamHead { status: 200, headers: vec![] };
        let error = take_chunk(&mut state, &head, Some(4096), "str-1").expect_err("past the end");
        assert!(error.contains("past the end"), "{error}");
        // The refused request left the buffer untouched.
        assert_eq!(state.base, 0);
        assert_eq!(state.bytes.len(), 10);
    }

    /// A cursor behind the trimmed buffer would silently skip events, so it is
    /// refused as well: the requester restarts instead of losing frames.
    #[test]
    fn a_cursor_before_the_buffer_is_an_error() {
        let mut state = StreamState { head: None, base: 8, bytes: b"data: {}\n\n".to_vec(), ended: false };
        let head = StreamHead { status: 200, headers: vec![] };
        let error = take_chunk(&mut state, &head, Some(4), "str-1").expect_err("before the start");
        assert!(error.contains("before the buffered start"), "{error}");
    }

    /// An acknowledged cursor trims exactly the served prefix, so memory tracks
    /// unread bytes; nothing new yet is "quiet", not a zero-length reply.
    #[test]
    fn an_acknowledged_prefix_is_dropped() {
        let head = StreamHead { status: 200, headers: vec![] };
        let mut state = StreamState { head: None, base: 0, bytes: b"aaaabbbb".to_vec(), ended: false };
        let Take::Reply(first) = take_chunk(&mut state, &head, None, "str-1").unwrap() else {
            panic!("expected bytes");
        };
        assert_eq!(B64.decode(&first.body).unwrap(), b"aaaabbbb");
        assert_eq!(first.cursor, Some(8));
        // Served bytes stay until the next request acknowledges them, so a reply
        // lost in transit can simply be asked for again.
        assert_eq!(state.base, 0);
        assert_eq!(state.bytes.len(), 8);
        // Asking again before acking must return the same bytes, not skip them.
        let Take::Reply(again) = take_chunk(&mut state, &head, None, "str-1").unwrap() else {
            panic!("expected the same bytes");
        };
        assert_eq!(B64.decode(&again.body).unwrap(), b"aaaabbbb");
        // The ack trims the prefix; with nothing new the stream is merely quiet.
        assert!(matches!(take_chunk(&mut state, &head, first.cursor, "str-1").unwrap(), Take::Nothing));
        assert_eq!(state.base, 8);
        assert_eq!(state.bytes.len(), 0);
    }

    /// The end of a stream is reported once, then `done` stays true.
    #[test]
    fn a_finished_stream_reports_done() {
        let head = StreamHead { status: 200, headers: vec![] };
        let mut state = StreamState { head: None, base: 0, bytes: b"tail".to_vec(), ended: true };
        let Take::Reply(reply) = take_chunk(&mut state, &head, None, "str-1").unwrap() else {
            panic!("expected bytes");
        };
        assert!(reply.done);
        assert_eq!(reply.cursor, Some(4));
        let Take::Reply(again) = take_chunk(&mut state, &head, reply.cursor, "str-1").unwrap() else {
            panic!("expected a terminal reply");
        };
        assert!(again.done);
        assert!(B64.decode(&again.body).unwrap().is_empty());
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
            stream_id: None,
            cursor: None,
            close: false,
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
        assert!(reply.done, "a non-streaming answer is complete by definition");
        assert_eq!(reply.stream_id, None, "the batched path names no stream");
        let body: Value = serde_json::from_slice(&B64.decode(reply.body).unwrap()).unwrap();
        assert_eq!(body["path"], "/api/info");
        assert_eq!(body["query"], "a=1&b=2");
        assert_eq!(body["ok"], true, "the local password must replace the proxy's authorization");
        server.abort();
    }

    /// A stub upstream SSE server. Each item the test sends down the returned
    /// channel becomes one chunk of the response body; dropping the sender ends
    /// the stream. `opened` counts the connections the responder opened and
    /// `held` counts the ones still open, so a test can prove the upstream read
    /// was released rather than merely abandoned.
    async fn sse_upstream() -> (HttpBridge, tokio::sync::mpsc::Sender<String>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        struct Held(Arc<AtomicUsize>);
        impl Drop for Held {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
        let opened = Arc::new(AtomicUsize::new(0));
        let held = Arc::new(AtomicUsize::new(0));
        // Wrapped once, outside the handler: an axum handler is `Clone + Send +
        // Sync` and a receiver is none of those behind a plain guard.
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let (opened_by_handler, live) = (opened.clone(), held.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/api/event",
            any(move || {
                let rx = rx.clone();
                let (opened, live) = (opened_by_handler.clone(), live.clone());
                async move {
                    opened.fetch_add(1, Ordering::SeqCst);
                    live.fetch_add(1, Ordering::SeqCst);
                    let held = Held(live);
                    let body = Body::from_stream(stream::unfold((rx, held), |(rx, held)| async move {
                        // The guard is dropped before the state is handed back:
                        // holding a lock across the yield would block the sender.
                        let next = { rx.lock().await.recv().await };
                        Some((Ok::<Bytes, std::io::Error>(Bytes::from(next?)), (rx, held)))
                    }));
                    ([("content-type", "text/event-stream")], body).into_response()
                }
            }),
        );
        // Leaked deliberately: the test's runtime drops the listener.
        std::mem::forget(tokio::spawn(axum::serve(listener, app).into_future()));
        (HttpBridge { base_url, password: None }, tx, opened, held)
    }

    /// The decisive property: an event emitted while the requester is between two
    /// chunk requests is still delivered, and every chunk is a slice of one
    /// continuous `text/event-stream` body.
    #[tokio::test]
    async fn an_event_between_chunks_is_not_lost() {
        let _guard = isolate().await;
        reset_for_test();
        let (bridge, tx, opened, _held) = sse_upstream().await;
        let head_frame = "data: {\"type\":\"server.connected\"}\n\n";
        tx.send(head_frame.to_string()).await.unwrap();

        let first = answer_stream(&bridge, "alice", "str-1", "GET", "/api/event", "", &[], b"", None)
            .await
            .unwrap();
        assert_eq!(first.status, 200);
        assert!(!first.done, "an open stream is not done");
        assert_eq!(first.cursor, Some(len_u64(head_frame.len())));
        let mut body = B64.decode(&first.body).unwrap();
        assert_eq!(body, head_frame.as_bytes());

        // No request is in flight here: exactly the window in which the old
        // batched design lost events.
        let mid_frame = "data: {\"type\":\"session.updated\",\"data\":{\"sessionID\":\"ses_1\"}}\n\n";
        tx.send(mid_frame.to_string()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let second = answer_stream(&bridge, "alice", "str-1", "GET", "/api/event", "", &[], b"", first.cursor)
            .await
            .unwrap();
        assert!(!second.done);
        let second_bytes = B64.decode(&second.body).unwrap();
        assert_eq!(second_bytes, mid_frame.as_bytes(), "the event fired between chunks must arrive");
        body.extend_from_slice(&second_bytes);
        assert_eq!(opened.load(Ordering::SeqCst), 1, "one upstream connection serves every chunk");

        // The concatenation is one well-formed SSE body: complete frames, no
        // stray headers, nothing dropped or duplicated.
        let text = String::from_utf8(body).unwrap();
        let frames: Vec<&str> = text.split("\n\n").filter(|f| !f.is_empty()).collect();
        assert_eq!(frames.len(), 2, "{text:?}");
        assert!(frames[0].contains("server.connected"));
        assert!(frames[1].contains("session.updated"));

        // Closing the upstream ends the stream, and the end is reported once.
        drop(tx);
        let end = answer_stream(&bridge, "alice", "str-1", "GET", "/api/event", "", &[], b"", second.cursor)
            .await
            .unwrap();
        assert!(end.done, "a closed upstream must report done");
        assert!(B64.decode(&end.body).unwrap().is_empty());
        reset_for_test();
    }

    /// One upstream frame larger than a single reply may carry is delivered in
    /// [`MAX_HTTP_BODY`] slices that still reassemble to the original body.
    #[tokio::test]
    async fn a_large_body_is_sliced_at_the_frame_cap() {
        let _guard = isolate().await;
        reset_for_test();
        let (bridge, tx, _opened, _held) = sse_upstream().await;
        let padding = "x".repeat(MAX_HTTP_BODY + 1024);
        let big = format!("data: {{\"type\":\"server.connected\",\"pad\":\"{padding}\"}}\n\n");
        tx.send(big.clone()).await.unwrap();
        // Ending the upstream makes the last slice report `done`, so the loop
        // below terminates on the stream's own end rather than a counter.
        drop(tx);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let mut cursor = None;
        let mut joined = Vec::new();
        loop {
            let reply = answer_stream(&bridge, "bob", "str-2", "GET", "/api/event", "", &[], b"", cursor)
                .await
                .unwrap();
            let bytes = B64.decode(&reply.body).unwrap();
            assert!(bytes.len() <= MAX_HTTP_BODY, "one reply may not exceed the frame cap");
            joined.extend_from_slice(&bytes);
            cursor = reply.cursor;
            if reply.done {
                break;
            }
        }
        assert!(joined.len() > MAX_HTTP_BODY, "the body needed more than one reply");
        assert_eq!(joined, big.as_bytes(), "the slices must reassemble the frame exactly");
        close_stream("bob", "str-2");
    }

    /// A requester that goes away releases the responder's session at once, not
    /// after the idle TTL: the registry entry is gone and its pump stops, so the
    /// next request for that id starts a fresh upstream connection.
    #[tokio::test]
    async fn a_closed_stream_releases_the_responder_session() {
        let _guard = isolate().await;
        reset_for_test();
        let key = ("carol".to_string(), "str-3".to_string());
        let (bridge, _tx, opened, _held) = sse_upstream().await;
        answer_stream(&bridge, &key.0, &key.1, "GET", "/api/event", "", &[], b"", None).await.unwrap();
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert!(lock(streams()).contains_key(&key), "the session is registered");

        // Dropping the response body is what the proxy does on disconnect; here
        // the same entry point is called directly.
        close_stream(&key.0, &key.1);
        assert!(!lock(streams()).contains_key(&key), "the session is released immediately");
        assert_eq!(sweep_streams(Duration::ZERO), 0, "nothing is left for the idle sweep");

        // A later request starts over instead of resurrecting the closed buffer.
        answer_stream(&bridge, &key.0, &key.1, "GET", "/api/event", "", &[], b"", None).await.unwrap();
        assert_eq!(opened.load(Ordering::SeqCst), 2, "a released stream is not reused");
        close_stream(&key.0, &key.1);
        assert!(!lock(streams()).contains_key(&key));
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
        let _guard = isolate().await;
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

    /// A relay with two registered devices and Bob's key, for the end-to-end
    /// tests below. Bob answers requests; Alice's proxy is what the TUI talks to.
    #[cfg(feature = "relay")]
    struct Fixture {
        relay_url: String,
        alice: ConnectConfig,
        bob: ConnectConfig,
        bob_key: crate::crypto::Keypair,
        bridge: HttpBridge,
        _server: tokio::task::JoinHandle<std::result::Result<(), std::io::Error>>,
    }

    #[cfg(feature = "relay")]
    async fn fixture(sse_body: impl Fn() -> axum::body::Body + Send + Sync + Clone + 'static) -> Fixture {
        use crate::client::register;
        use crate::crypto::Keypair;
        use crate::protocol::Device;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(axum::serve(listener, crate::relay::router(crate::relay::state())).into_future());

        let alice_key = Keypair::generate();
        let bob_key = Keypair::generate();
        let device = |name: &str, key: &Keypair| Device {
            id: format!("{name}-device"),
            name: name.into(),
            public_key: key.public_b64(),
            harnesses: vec![],
            last_seen: 0,
        };
        let pair = |name: &str, key: &Keypair, relay: &str| {
            let device = device(name, key);
            let (relay, secret) = (relay.to_string(), key.secret_b64());
            async move {
                let token = register(&relay, "gh:1", device.clone()).await.unwrap();
                ConnectConfig { relay, account: "gh:1".into(), device, secret, token, extra: vec![] }
            }
        };
        let (alice, bob) = (
            pair("alice", &alice_key, &relay_url).await,
            pair("bob", &bob_key, &relay_url).await,
        );

        // Bob's own `rally serve`: the SSE endpoint the bridge will tunnel.
        let local = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge = HttpBridge { base_url: format!("http://{}", local.local_addr().unwrap()), password: None };
        let app = Router::new().route(
            "/api/event",
            any(move || {
                let sse_body = sse_body.clone();
                async move { ([("content-type", "text/event-stream")], sse_body()).into_response() }
            }),
        );
        std::mem::forget(tokio::spawn(axum::serve(local, app).into_future()));

        Fixture { relay_url, alice, bob, bob_key, bridge, _server: server }
    }

    /// The end-to-end property the live bug was about: a consumer of the proxy
    /// sees **one** `text/event-stream` response whose body stays open, and an
    /// event published while it is idle still arrives on that same body.
    #[cfg(feature = "relay")]
    #[tokio::test]
    async fn a_consumer_sees_one_continuous_stream_body() {
        use crate::chat::{ChatFrame, Machine};
        use crate::{client, multi};

        let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let f = fixture(move || {
            let rx = rx.clone();
            Body::from_stream(stream::unfold(rx, |rx| async move {
                let next = { rx.lock().await.recv().await };
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(next?)), rx))
            }))
        })
        .await;
        tx.send("data: {\"type\":\"server.connected\"}\n\n".into()).await.unwrap();

        // Bob's responder: the real `chat::respond`, over the real wire format.
        let (bob, key, bridge, relay) = (f.bob.clone(), f.bob_key.clone(), f.bridge.clone(), f.relay_url.clone());
        let responder = tokio::spawn(async move {
            let db = rally_storage::Database::memory().unwrap();
            let machine = Machine { id: bob.device.id.clone(), name: bob.device.name.clone() };
            for _ in 0..400 {
                let devices = multi::all_devices(&bob).await.unwrap_or_default();
                let frames = client::poll_frames(&relay, &bob.token, &bob.device.id).await.unwrap_or_default();
                for frame in frames {
                    let Some(sender) = devices.iter().find(|d| d.id == frame.from) else { continue };
                    let Ok(plain) = key.decrypt(&sender.public_key, &frame.ciphertext) else { continue };
                    let Ok(chat) = serde_json::from_slice::<ChatFrame>(&plain) else { continue };
                    let Some(reply) = chat::respond(&db, None, &machine, &chat, &bob.device.id, &frame.from, &key, &devices, Some(&bridge)).await else {
                        continue;
                    };
                    let _ = client::send_frame(&relay, &reply).await;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });

        let _guard = isolate().await;
        reset_for_test();
        let proxy_url = start(f.alice.clone(), "bob-device").unwrap();
        let mut response = reqwest::Client::new()
            .get(format!("{proxy_url}/api/event"))
            .header("accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response.headers().get("content-type").and_then(|v| v.to_str().ok()),
            Some("text/event-stream"),
            "the consumer must see the stream's own content type"
        );

        // Frame one arrives on the live body.
        let mut parser = SseFrames::default();
        let first = tokio::time::timeout(Duration::from_secs(5), read_until(&mut response, &mut parser, 1))
            .await
            .expect("the first frame must arrive")
            .unwrap();
        assert_eq!(first, vec!["{\"type\":\"server.connected\"}".to_string()]);

        // Now the consumer sits idle — no request in flight at all. This is the
        // window in which the old batched design lost the event.
        let second_frame = "data: {\"type\":\"session.updated\",\"data\":{\"sessionID\":\"ses_1\"}}\n\n";
        tx.send(second_frame.into()).await.unwrap();
        let more = tokio::time::timeout(Duration::from_secs(5), read_until(&mut response, &mut parser, 2))
            .await
            .expect("the event published while idle must arrive on the same body")
            .unwrap();
        assert_eq!(more, vec!["{\"type\":\"session.updated\",\"data\":{\"sessionID\":\"ses_1\"}}".to_string()]);

        // One body, read start to finish: nothing was re-framed under us.
        assert_eq!(parser.seen, 2);
        responder.abort();
    }

    /// The old-peer path, exercised for real: a responder that ignores the new
    /// fields answers with one batched body (`done` absent → complete). The
    /// consumer gets a valid but finite SSE response and reconnects — degraded,
    /// not broken, and never a decode error.
    #[cfg(feature = "relay")]
    #[tokio::test]
    async fn an_old_peer_single_batch_still_arrives_as_one_body() {
        use crate::chat::{ChatFrame, Machine};
        use crate::{client, multi};

        let batch = "data: {\"type\":\"server.connected\"}\n\ndata: {\"type\":\"session.updated\"}\n\n";
        let (tx, rx) = tokio::sync::mpsc::channel::<String>(4);
        tx.send(batch.into()).await.unwrap();
        drop(tx); // the old build's cut-short batch: the upstream then ends
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let f = fixture(move || {
            let rx = rx.clone();
            Body::from_stream(stream::unfold(rx, |rx| async move {
                let next = { rx.lock().await.recv().await };
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(next?)), rx))
            }))
        })
        .await;

        // An old build's answer: it reads the stream for a deadline and replays
        // the batch, with no stream id, no cursor and no `done` field.
        let (bob, key, bridge, relay) = (f.bob.clone(), f.bob_key.clone(), f.bridge.clone(), f.relay_url.clone());
        let responder = tokio::spawn(async move {
            let devices = multi::all_devices(&bob).await.unwrap_or_default();
            let machine = Machine { id: bob.device.id.clone(), name: bob.device.name.clone() };
            for _ in 0..400 {
                let frames = client::poll_frames(&relay, &bob.token, &bob.device.id).await.unwrap_or_default();
                for frame in frames {
                    let Some(sender) = devices.iter().find(|d| d.id == frame.from) else { continue };
                    let Ok(plain) = key.decrypt(&sender.public_key, &frame.ciphertext) else { continue };
                    let Ok(chat) = serde_json::from_slice::<ChatFrame>(&plain) else { continue };
                    let ChatFrame::Request { id, op } = chat else { continue };
                    // Deliberately the pre-streaming arm: one batch, ignoring
                    // whatever stream fields the request carried.
                    let ChatOp::Http { method, path, query, headers, body, stream, .. } = op else { continue };
                    let bytes = B64.decode(&body).unwrap_or_default();
                    let Ok(reply) = forward_local(&bridge, &method, &path, &query, &headers, &bytes, stream).await else {
                        continue;
                    };
                    let mut value = serde_json::to_value(reply).unwrap();
                    let map = value.as_object_mut().unwrap();
                    map.remove("stream_id");
                    map.remove("cursor");
                    map.remove("done");
                    let frame = ChatFrame::Response { id, ok: true, data: value, error: None };
                    let plain = serde_json::to_vec(&frame).unwrap();
                    let Ok(ciphertext) = key.encrypt(&sender.public_key, &plain) else { continue };
                    let reply = crate::protocol::Frame {
                        from: machine.id.clone(),
                        to: sender.id.clone(),
                        ciphertext,
                        id: String::new(),
                        time: 0,
                    };
                    let _ = client::send_frame(&relay, &reply).await;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });

        let _guard = isolate().await;
        reset_for_test();
        let proxy_url = start(f.alice.clone(), "bob-device").unwrap();
        let body = tokio::time::timeout(
            Duration::from_secs(10),
            reqwest::Client::new()
                .get(format!("{proxy_url}/api/event"))
                .header("accept", "text/event-stream")
                .send(),
        )
        .await
        .expect("an old peer's batch must answer within its own deadline")
        .unwrap()
        .text()
        .await
        .unwrap();

        assert_eq!(body, batch, "the old batch is replayed verbatim as one body");
        // The body ended (an old peer cannot hold a stream open), so the TUI
        // reconnects — degraded but functional, never a decode error.
        let mut parser = SseFrames::default();
        assert_eq!(parser.feed(&body), vec![
            "{\"type\":\"server.connected\"}".to_string(),
            "{\"type\":\"session.updated\"}".to_string()
        ]);
        responder.abort();
    }

    /// Minimal SSE frame splitter, the same rule the TUI's parser uses.
    #[derive(Default)]
    struct SseFrames {
        buf: String,
        seen: usize,
    }

    impl SseFrames {
        fn feed(&mut self, chunk: &str) -> Vec<String> {
            self.buf.push_str(&chunk.replace("\r\n", "\n"));
            let mut out = Vec::new();
            while let Some(at) = self.buf.find("\n\n") {
                let frame: String = self.buf.drain(..at + 2).collect();
                let data: Vec<&str> = frame
                    .lines()
                    .filter_map(|l| l.strip_prefix("data:"))
                    .map(|rest| rest.strip_prefix(' ').unwrap_or(rest))
                    .collect();
                if !data.is_empty() {
                    self.seen += 1;
                    out.push(data.join("\n"));
                }
            }
            out
        }
    }

    /// Read from a streaming response until `want` frames have been parsed.
    async fn read_until(
        response: &mut reqwest::Response,
        parser: &mut SseFrames,
        want: usize,
    ) -> Result<Vec<String>> {
        let mut out = Vec::new();
        while parser.seen < want {
            let chunk = response.chunk().await?.context("the body ended early")?;
            out.extend(parser.feed(&String::from_utf8_lossy(&chunk)));
        }
        Ok(out)
    }
}
