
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
        match map.get(&key) {
            Some(session) => (session.clone(), false),
            None => {
                if map.len() >= MAX_STREAM_SESSIONS {
                    drop(map);
                    evict_oldest();
                    map = lock(streams());
                    // Still full: everything was re-created between the two locks.
                    if map.len() >= MAX_STREAM_SESSIONS {
                        return Err("too many open streams on this machine".into());
                    }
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
