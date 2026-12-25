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
//! A plain request is answered in one buffered frame. A stream (`Accept:
//! text/event-stream`) is answered in **chunks**: the requester names a
//! `stream_id` and sends the `cursor` (the bytes it already has), and the
//! answering machine keeps one upstream connection open and replies with the
//! bytes after that cursor, `done: false` while more follows. A reconnect
//! resumes from its cursor, so a client that blinks never skips an event.
//!
//! Nothing stream-shaped is forced on an older peer: a frame without
//! `stream_id` is answered exactly as before, one batch at a time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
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
/// Requester-side ceiling for one call, a little above the local timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// One chunk request; the responder lingers at most [`STREAM_LINGER`], so this
/// only has to cover a relay round trip above that.
const STREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
/// How long an idle stream waits for new bytes before answering "nothing yet",
/// so no frame sits in the relay queue. Kept under the TUI's 2 s SSE connect
/// timeout so a live stream keeps up.
const STREAM_LINGER: Duration = Duration::from_millis(900);
/// Streams one machine keeps open at once. A vanished requester must never be
/// able to pin the registry and deny new streams.
const MAX_STREAM_SESSIONS: usize = 256;
/// A stream nobody asked about for this long is reaped, and its upstream
/// connection dropped.
const STREAM_IDLE_TTL: Duration = Duration::from_secs(120);
/// How often the reaper looks for idle streams.
const STREAM_SWEEP: Duration = Duration::from_secs(30);
/// How long a proxy-side stream survives with no response body attached, so an
/// SSE reconnect resubscribes instead of starting a second upstream stream.
const STREAM_RESUME_GRACE: Duration = Duration::from_secs(10);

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
///
/// `stream_id`/`cursor` are additive: a peer that predates streaming sends
/// neither, and reads an answer that omits them (they are `None` for a plain
/// request, and `skip_serializing_if` keeps them out of the frame).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpReply {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
}

/// The request builder both paths share: the answering machine's own
/// `rally serve` is reached with its own service password, and hop-by-hop
/// headers are dropped (they describe the first hop only).
fn build_request(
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
        if is_hop_by_hop(name) || name.eq_ignore_ascii_case("authorization") || name.eq_ignore_ascii_case("host") || name.eq_ignore_ascii_case("content-length") {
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

/// The upstream answer's status and headers, minus the hop-by-hop ones.
fn response_headers(resp: &reqwest::Response) -> Vec<(String, String)> {
    resp.headers()
        .iter()
        .filter(|(name, _)| !is_hop_by_hop(name.as_str()))
        .map(|(name, value)| (name.as_str().to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
        .collect()
}

/// Forward one translated request to the local `rally serve` and buffer its answer.
///
/// Hop-by-hop headers and `authorization` are dropped: the loopback proxy has no
/// password, and the answering machine authenticates with its own service password.
/// A stream is cut short after [`STREAM_LINGER`] and whatever arrived is replayed
/// as one response; a requester that names a `stream_id` gets [`answer_stream`]
/// instead, which keeps the connection.
pub async fn forward_local(
    bridge: &HttpBridge,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
    stream: bool,
) -> std::result::Result<HttpReply, String> {
    let timeout = if stream { STREAM_LINGER } else { LOCAL_TIMEOUT };
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let req = build_request(&client, bridge, method, path, query, headers, body)?;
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

/// Connection and transfer headers must not be replayed through a second hop.
fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization" | "te" | "trailer"
            | "transfer-encoding" | "upgrade" | "content-length"
    )
}

/// Release one stream (`ChatOp::Http`'s `close`): the requester's client went
/// away, so stop the pump and drop the upstream connection now instead of
/// waiting for the idle reaper.
pub fn close_stream(requester: &str, stream_id: &str) {
    remove_session(&(requester.to_string(), stream_id.to_string()));
}

// ---------------------------------------------------------------------------------------------
// Responder: one buffered upstream connection per stream, addressed by a cursor.

/// Stream sessions may not buffer more than this while the requester is behind.
/// The pump stops reading upstream at the cap (backpressure) instead of dropping
/// bytes, so a slow requester slows the feed down but never loses an event.
const STREAM_BUFFER_CAP: usize = 1024 * 1024;

/// The status line and headers of the upstream answer, captured once.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StreamHead {
    status: u16,
    headers: Vec<(String, String)>,
}

/// Everything a stream session keeps between two requests.
///
/// `bytes` always starts at the absolute offset `base`; a request that acks a
/// cursor past `base` trims the consumed prefix, so the buffer only ever holds
/// what the requester has not taken yet.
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
/// never split a frame or race each other for bytes.
struct StreamSession {
    state: Mutex<StreamState>,
    /// Bumped after every mutation. A waiter subscribes *before* reading the
    /// state, so a change between the read and the wait is never missed.
    generation: watch::Sender<u64>,
    /// The requester's cursor, for backpressure. The pump waits here while the
    /// buffer is full instead of dropping bytes.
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
    ///
    /// `send_replace`, not `send`: a `watch::Sender::send` fails (and leaves the value untouched)
    /// when the only subscriber is gone, and the pump drops its subscription when it ends. Without
    /// the replace, closing a stream whose pump already exited would silently do nothing and every
    /// later request would wait out the opening timeout instead of reporting the close.
    fn close(&self) {
        self.closed.send_replace(true);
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
        let req = build_request(&client, &bridge, &method, &path, &query, &headers, &body)?;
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
    session.bump();

    let mut acked = session.acked.subscribe();
    loop {
        if session.is_closed() {
            break;
        }
        // Backpressure: while the requester is a whole cap behind, do not read.
        let full = {
            let state = lock(&session.state);
            state.bytes.len() > STREAM_BUFFER_CAP
        };
        if full {
            tokio::select! {
                ret = acked.changed() => { if ret.is_err() { break } }
                _ = closed.changed() => break,
            }
            continue;
        }
        // `chunk()` is polled first so a close never cancels a read mid-frame.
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
                Err(_) => {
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

/// Pull the next slice out of a session buffer, or `None` when there is nothing
/// new yet (the caller waits, then asks again).
///
/// `cursor` is absolute; a value before `base` (already trimmed) is served from
/// `base`, a value past the end waits for the bytes to arrive rather than
/// inventing them. Everything the requester has consumed is dropped from the
/// buffer, so memory tracks "unread bytes", not "bytes since the stream began".
fn take_chunk(state: &mut StreamState, head: &StreamHead, cursor: Option<u64>, stream_id: &str) -> Option<HttpReply> {
    let end = state.base + state.bytes.len() as u64;
    let want = cursor.unwrap_or(0).clamp(state.base, end);
    let drop_n = (want - state.base) as usize;
    if drop_n > 0 {
        state.bytes.drain(..drop_n);
        state.base = want;
    }
    let take = state.bytes.len().min(MAX_HTTP_BODY);
    if take == 0 && !state.ended {
        return None;
    }
    let slice = state.bytes[..take].to_vec();
    let next = want + take as u64;
    // `done` only when the stream has ended *and* this slice reaches its end.
    let done = state.ended && take == state.bytes.len();
    Some(HttpReply {
        status: head.status,
        headers: head.headers.clone(),
        body: B64.encode(&slice),
        done,
        stream_id: Some(stream_id.to_string()),
        cursor: Some(next),
    })
}

/// One pass over a session: either a reply to send, or a wait.
enum Step {
    /// Headers are not in yet: keep waiting for the upstream to answer.
    Opening,
    /// Headers arrived, no new bytes: linger a little for the next chunk.
    Idle,
    /// The session is gone (error or reap); report it.
    Gone(String),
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

    let (session, created) = {
        let mut map = lock(streams());
        if !map.contains_key(&key) && map.len() >= MAX_STREAM_SESSIONS {
            drop(map);
            evict_oldest();
            map = lock(streams());
        }
        match map.get(&key) {
            Some(session) => (session.clone(), false),
            None => {
                if map.len() >= MAX_STREAM_SESSIONS {
                    // Every slot was re-created between the two locks; refuse
                    // rather than evict another live stream.
                    return Err("too many open streams on this machine".into());
                }
                let session = Arc::new(StreamSession::new());
                map.insert(key.clone(), session.clone());
                (session, true)
            }
        }
    };
    *lock(&session.last_used) = Instant::now();
    if created {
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
    let opening_deadline = Instant::now() + LOCAL_TIMEOUT;

    loop {
        if session.is_closed() {
            remove_session(&key);
            return Err("stream closed".into());
        }
        // One pass: read the buffer, or learn what to wait for.
        let step = {
            let mut state = lock(&session.state);
            match state.head.clone() {
                Some(Err(error)) => Step::Gone(error),
                None => Step::Opening,
                Some(Ok(head)) => match take_chunk(&mut state, &head, cursor, stream_id) {
                    Some(reply) => {
                        let acked = reply.cursor.unwrap_or(0);
                        let done = reply.done;
                        drop(state);
                        // Tell the pump how far the requester has got: it stops
                        // reading while the buffer is a whole cap ahead.
                        let _ = session.acked.send(acked);
                        if done {
                            remove_session(&key);
                        }
                        return Ok(reply);
                    }
                    None => Step::Idle,
                },
            }
        };
        match step {
            Step::Gone(error) => {
                remove_session(&key);
                return Err(error);
            }
            Step::Idle => {
                // Silence means "nothing yet": answer empty and let the
                // requester ask again, so no frame sits in the relay queue.
                if tokio::time::timeout(STREAM_LINGER, rx.changed()).await.is_err() {
                    let mut state = lock(&session.state);
                    let Some(Ok(head)) = state.head.clone() else { continue };
                    if let Some(reply) = take_chunk(&mut state, &head, cursor, stream_id) {
                        let done = reply.done;
                        drop(state);
                        if done {
                            remove_session(&key);
                        }
                        return Ok(reply);
                    }
                }
            }
            Step::Opening => {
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
/// One slice of a stream, plus the upstream head on the first slice.
struct Chunk {
    status: u16,
    headers: Vec<(String, String)>,
    bytes: Bytes,
}

/// A stream the TUI is reading from a remote machine.
///
/// `cursor` is the number of bytes already handed downstream — not the same as
/// "bytes received", so a reconnect resumes exactly where the client stopped.
struct Downstream {
    stream_id: String,
    /// The original request, replayed (with a new cursor) for every chunk.
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    cursor: AtomicU64,
    /// How many response bodies are reading this stream right now.
    attached: AtomicUsize,
    /// Bumped on every attach, so a pending "close after grace" can tell a
    /// reconnect from a client that really left.
    epoch: AtomicU64,
    /// The stream ended upstream: nothing more to resume.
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
            attached: AtomicUsize::new(0),
            epoch: AtomicU64::new(0),
            finished: AtomicBool::new(false),
        }
    }
}

struct ProxyState {
    config: ConnectConfig,
    target: String,
    /// One shared stream per `path?query`, so an SSE reconnect resumes instead
    /// of starting over (which would be the old gap-loss bug in a new shape).
    streams: Mutex<HashMap<String, Arc<Downstream>>>,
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
        streams: Mutex::new(HashMap::new()),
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

/// A real streaming response: the head is fetched eagerly (so status, headers
/// and a failure still behave like a request), then the body keeps asking the
/// answering machine for the bytes after its cursor until the stream ends.
async fn stream_response(
    state: Arc<ProxyState>,
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
) -> AxumResponse {
    let key = format!("{path}?{query}");
    let downstream = {
        let mut map = lock(&state.streams);
        // Reuse a live stream only when nothing is reading it: that is the SSE
        // reconnect case, and resuming from the same cursor is what makes a
        // reconnect lossless. A second *concurrent* reader gets its own stream.
        let reuse = map.get(&key).filter(|d| {
            d.attached.load(Ordering::SeqCst) == 0 && !d.finished.load(Ordering::SeqCst)
        });
        let d = match reuse {
            Some(d) => d.clone(),
            None => {
                let d = Arc::new(Downstream::new(method.clone(), path.clone(), query.clone(), headers.clone()));
                map.insert(key.clone(), d.clone());
                d
            }
        };
        d.attached.fetch_add(1, Ordering::SeqCst);
        d.epoch.fetch_add(1, Ordering::SeqCst);
        d
    };

    let first = match fetch_chunk(&state, &downstream).await {
        Ok(Some(chunk)) => chunk,
        Ok(None) => {
            drop_attachment(&state, &downstream, &key);
            return (StatusCode::OK, [("content-type", "text/event-stream")], Body::empty()).into_response();
        }
        Err(e) => {
            drop_attachment(&state, &downstream, &key);
            return bad_gateway(e.to_string());
        }
    };
    let (status, reply_headers) = (first.status, first.headers.clone());
    let guard = Attachment { state: state.clone(), downstream: downstream.clone(), key };
    let body_stream = stream::unfold(
        (Some(first.bytes), guard),
        |(pending, guard)| async move {
            match pending {
                Some(bytes) => Some((Ok::<Bytes, std::io::Error>(bytes), (None, guard))),
                None => match fetch_chunk(&guard.state, &guard.downstream).await {
                    Ok(Some(chunk)) => Some((Ok(chunk.bytes), (None, guard))),
                    Ok(None) => None,
                    Err(e) => {
                        // The relay or the peer went away. End the body: the
                        // TUI's SSE client reconnects, and the same downstream
                        // resumes from its cursor.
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

/// Asks the answering machine for the bytes after the cursor.
///
/// Returns `Ok(None)` when the stream ended, `Ok(Some(chunk))` with the next
/// slice, and loops internally over empty "nothing yet" replies so the caller
/// only ever sees data or the end.
async fn fetch_chunk(state: &ProxyState, downstream: &Downstream) -> Result<Option<Chunk>> {
    loop {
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
        let bytes = B64.decode(reply.body.as_bytes())?;
        // The peer's cursor is authoritative; fall back to counting for a peer
        // that only echoes bytes.
        let next = reply.cursor.unwrap_or(cursor + bytes.len() as u64);
        downstream.cursor.store(next, Ordering::SeqCst);
        if reply.done {
            downstream.finished.store(true, Ordering::SeqCst);
        }
        if !bytes.is_empty() || reply.done {
            return Ok(Some(Chunk { status: reply.status, headers: reply.headers, bytes: Bytes::from(bytes) }));
        }
        // "Nothing yet": the responder lingered and had no news. Ask again.
    }
}

/// Keeps a downstream attached for the life of one response body. On drop it
/// detaches; if nobody reconnects within [`STREAM_RESUME_GRACE`], the
/// responder-side session is released.
struct Attachment {
    state: Arc<ProxyState>,
    downstream: Arc<Downstream>,
    key: String,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        drop_attachment(&self.state, &self.downstream, &self.key);
    }
}

/// Detach one body and, if that was the last one, release the stream after the
/// resume grace. A reconnect inside the grace window bumps `epoch`, and the
/// pending release then does nothing — so a client that blinks never skips a
/// byte.
fn drop_attachment(state: &Arc<ProxyState>, downstream: &Arc<Downstream>, key: &str) {
    let left = downstream.attached.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
    if left > 0 {
        return;
    }
    if downstream.finished.load(Ordering::SeqCst) {
        // Ended upstream: nothing to resume, so drop the proxy-side entry now.
        let mut map = lock(&state.streams);
        if map.get(key).is_some_and(|d| Arc::ptr_eq(d, downstream)) {
            map.remove(key);
        }
        return;
    }
    let epoch = downstream.epoch.load(Ordering::SeqCst);
    let (state, downstream, key) = (state.clone(), downstream.clone(), key.to_string());
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle,
        Err(_) => return,
    };
    handle.spawn(async move {
        tokio::time::sleep(STREAM_RESUME_GRACE).await;
        if downstream.epoch.load(Ordering::SeqCst) != epoch || downstream.attached.load(Ordering::SeqCst) > 0 {
            return; // resumed
        }
        {
            let mut map = lock(&state.streams);
            if map.get(&key).is_some_and(|d| Arc::ptr_eq(d, &downstream)) {
                map.remove(&key);
            }
        }
        // Best effort: the responder also evicts on its own TTL, so a lost
        // `close` cannot leak a socket forever.
        let op = ChatOp::Http {
            method: downstream.method.clone(),
            path: downstream.path.clone(),
            query: downstream.query.clone(),
            headers: downstream.headers.clone(),
            body: String::new(),
            stream: true,
            stream_id: Some(downstream.stream_id.clone()),
            cursor: None,
            close: true,
        };
        if let Err(e) = chat::request(&state.config, &state.target, op, STREAM_REQUEST_TIMEOUT).await {
            tracing::debug!(error = %e, "could not release a relay stream");
        }
    });
}

fn bad_gateway(message: String) -> AxumResponse {
    (StatusCode::BAD_GATEWAY, Json(json!({ "_tag": "RelayProxyError", "message": message }))).into_response()
}

/// Test-only: forget cached proxies so a fresh listener is bound.
#[cfg(test)]
pub fn reset_for_test() {
    if let Some(map) = PROXIES.get() {
        lock(map).clear();
    }
    if let Some(map) = STREAMS.get() {
        lock(map).clear();
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use serde_json::json;

    /// The head a live SSE answer carries, so the slicing tests do not have to
    /// open a connection to assert on headers.
    fn head() -> StreamHead {
        StreamHead { status: 200, headers: vec![("content-type".into(), "text/event-stream".into())] }
    }

    fn decoded(reply: &HttpReply) -> Vec<u8> {
        B64.decode(reply.body.as_bytes()).expect("the body is base64")
    }

    /// A real local endpoint shaped like `rally serve`'s event stream: an SSE
    /// body delivered as the given chunks, in order, then the stream ends. The
    /// chunk boundaries are deliberately *not* frame boundaries.
    async fn sse_endpoint(body: &'static [&'static str]) -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new().route(
            "/events",
            get(move || async move {
                // Built per connection from the `'static` slice the fixture owns.
                let chunks: Vec<std::result::Result<Bytes, std::io::Error>> =
                    body.iter().map(|c| Ok(Bytes::from(*c))).collect();
                ([( "content-type", "text/event-stream")], Body::from_stream(stream::iter(chunks)))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), server)
    }

    #[test]
    fn take_chunk_hands_back_what_the_cursor_has_not_seen() {
        let mut state = StreamState { head: None, base: 0, bytes: b"data: one\n\n".to_vec(), ended: false };
        let first = take_chunk(&mut state, &head(), None, "s1").expect("bytes are pending");
        assert_eq!(decoded(&first), b"data: one\n\n");
        assert_eq!(first.cursor, Some(11));
        assert!(!first.done, "the stream has not ended");
        assert_eq!(first.stream_id.as_deref(), Some("s1"));
        assert_eq!(first.status, 200);
        // Nothing new: the caller waits instead of inventing an empty frame.
        assert!(take_chunk(&mut state, &head(), first.cursor, "s1").is_none());
        // A frame that arrives later is served after the cursor, never before it.
        state.bytes.extend_from_slice(b"data: two\n\n");
        let second = take_chunk(&mut state, &head(), first.cursor, "s1").expect("the new frame");
        assert_eq!(decoded(&second), b"data: two\n\n");
        assert_eq!(second.cursor, Some(22), "the cursor is absolute, not a slice length");
        assert!(!second.done);
    }

    #[test]
    fn an_ended_stream_answers_done_with_no_more_bytes() {
        let mut state = StreamState { head: None, base: 0, bytes: Vec::new(), ended: true };
        let reply = take_chunk(&mut state, &head(), None, "s1").expect("an ended stream still answers");
        assert!(reply.done, "the requester learns the stream is over");
        assert!(decoded(&reply).is_empty());
        assert_eq!(reply.cursor, Some(0));
    }

    #[test]
    fn a_stale_cursor_is_served_from_the_buffer_start_instead_of_replaying() {
        // The requester already consumed the first 4 bytes and the buffer trimmed them.
        let mut state = StreamState { head: None, base: 4, bytes: b"5678".to_vec(), ended: false };
        let reply = take_chunk(&mut state, &head(), Some(0), "s1").expect("served from base");
        assert_eq!(decoded(&reply), b"5678", "trimmed bytes are never re-sent");
        assert_eq!(reply.cursor, Some(8), "the cursor stays absolute");
        // Asking again with the new cursor yields nothing, so a reconnect cannot duplicate.
        assert!(take_chunk(&mut state, &head(), reply.cursor, "s1").is_none());
    }

    #[test]
    fn one_slice_never_exceeds_the_frame_budget() {
        let mut state = StreamState { head: None, base: 0, bytes: vec![b'x'; MAX_HTTP_BODY + 32], ended: true };
        let reply = take_chunk(&mut state, &head(), None, "s1").expect("a big buffer still answers");
        assert_eq!(decoded(&reply).len(), MAX_HTTP_BODY, "one frame stays bounded");
        assert!(!reply.done, "the rest is still unread, so the stream is not done");
        let last = take_chunk(&mut state, &head(), reply.cursor, "s1").expect("the tail");
        assert_eq!(decoded(&last).len(), 32);
        assert!(last.done, "the tail reaches the end of an ended stream");
    }

    #[test]
    fn an_idle_stream_is_swept_and_its_upstream_connection_closed() {
        let key: StreamKey = ("sweep-requester".into(), "sweep-stream".into());
        let session = Arc::new(StreamSession::new());
        lock(streams()).insert(key.clone(), session.clone());
        // A session touched just now is not idle.
        assert_eq!(sweep_streams(STREAM_IDLE_TTL), 0, "a fresh stream is kept");
        assert!(lock(streams()).contains_key(&key));
        // Backdate it past the TTL: the sweep drops the entry and stops the pump.
        *lock(&session.last_used) = Instant::now() - STREAM_IDLE_TTL;
        assert_eq!(sweep_streams(STREAM_IDLE_TTL), 1);
        assert!(!lock(streams()).contains_key(&key), "the idle session is gone");
        assert!(session.is_closed(), "and its upstream connection was closed");
    }

    #[test]
    fn closing_an_unknown_stream_is_harmless() {
        // A `close` for an id the responder never saw must not panic or index.
        close_stream("no-such-requester", "no-such-stream");
        close_stream("", "");
    }

    #[tokio::test]
    async fn a_closed_stream_reports_it_instead_of_hanging() {
        let key: StreamKey = ("closed-requester".into(), "closed-stream".into());
        let session = Arc::new(StreamSession::new());
        lock(streams()).insert(key.clone(), session.clone());
        session.close();
        let bridge = HttpBridge { base_url: "http://127.0.0.1:1".into(), password: None };
        let error = answer_stream(&bridge, &key.0, &key.1, "GET", "/events", "", &[], b"", Some(0))
            .await
            .expect_err("a closed stream is an error, not a silent empty body");
        assert_eq!(error, "stream closed");
        assert!(!lock(streams()).contains_key(&key), "the dead session is reaped");
    }

    /// The whole point of the bridge: a real SSE feed crosses the process boundary
    /// in slices and is reassembled byte for byte, in order, with no event lost or
    /// repeated. The server's chunk boundaries fall inside frames on purpose.
    #[tokio::test]
    async fn a_streamed_body_arrives_whole_and_in_order_across_chunk_boundaries() {
        let (base, server) = sse_endpoint(&["data: one\n\n", "data: two\n", "\ndata: three\n\n"]).await;
        let bridge = HttpBridge { base_url: base, password: None };
        let (requester, stream_id) = ("e2e-requester", "e2e-stream");

        let mut body = Vec::new();
        let mut cursor = None;
        let mut last = 0u64;
        let mut calls = 0;
        for _ in 0..64 {
            let reply = answer_stream(&bridge, requester, stream_id, "GET", "/events", "", &[], b"", cursor).await.expect("a chunk");
            calls += 1;
            assert_eq!(reply.status, 200);
            let slice = decoded(&reply);
            // The cursor advances by exactly the bytes handed over: no gap, no overlap.
            if let Some(next) = reply.cursor {
                assert_eq!(next, last + slice.len() as u64, "cursor {next} vs {} + {}", last, slice.len());
                last = next;
            }
            body.extend_from_slice(&slice);
            cursor = reply.cursor;
            if reply.done {
                break;
            }
        }
        assert_eq!(body, b"data: one\n\ndata: two\n\ndata: three\n\n", "every event once, in order");
        assert!(calls >= 1);
        server.abort();
    }

    /// A reply with no stream keeps the pre-streaming wire shape exactly, and one
    /// from an older peer (neither field) still decodes.
    #[test]
    fn a_plain_reply_stays_wire_compatible_with_peers_that_cannot_stream() {
        let reply = HttpReply { status: 200, headers: vec![], body: "aGk=".into(), done: false, stream_id: None, cursor: None };
        let value = serde_json::to_value(&reply).unwrap();
        assert!(value.get("stream_id").is_none(), "no stream fields on a plain reply: {value}");
        assert!(value.get("cursor").is_none());
        assert_eq!(value["body"], "aGk=");

        let old: HttpReply = serde_json::from_value(json!({"status": 200, "headers": [], "body": "aGk="})).unwrap();
        assert!(old.stream_id.is_none());
        assert!(old.cursor.is_none());
        assert!(!old.done, "a peer that never sends `done` is not finished");
    }
}
