//! Event stream connection (`client/src/solid/connection.ts`): SSE `GET /api/event` with
//! connect timeout 2000 ms, reconnect delay 1000 ms, idle watchdog 45 s.

use super::{Client, HostKey};
use crate::app::EndpointHook;
use super::types::Event;
use futures::StreamExt;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(2000);
pub const RECONNECT_DELAY: Duration = Duration::from_millis(1000);
pub const IDLE_TIMEOUT: Duration = Duration::from_millis(45_000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    Connecting,
    Connected,
    Reconnecting,
}

#[derive(Clone, Debug)]
pub enum SseMsg {
    /// Connection state for the app's status line / reconnect overlay.
    ///
    /// `switch` marks a deliberate environment move: the stream is being reattached to the
    /// endpoint the user chose, not because the old server failed. The app keeps its existing
    /// `Connected` state for such a message, so a switch never flashes "Restarting service…"
    /// or "Connection lost…" over the chat.
    Status { status: ConnStatus, attempt: u32, error: Option<String>, switch: bool },
    /// One event, and the machine whose server sent it. The app routes it to that host's store —
    /// never to whichever store happens to be focused — so a stream for a machine you are not
    /// looking at updates that machine's view and leaves the one on screen alone.
    Event { host: crate::api::HostKey, event: Box<Event> },
}

/// Incremental SSE frame parser: `data: <json>\n\n`, comments start with `:`.
#[derive(Default)]
pub struct SseParser {
    buf: String,
}

impl SseParser {
    /// Feed bytes and return the `data` payloads of completed frames.
    pub fn feed(&mut self, chunk: &str) -> Vec<String> {
        self.buf.push_str(&chunk.replace("\r\n", "\n"));
        let mut out = Vec::new();
        while let Some(idx) = self.buf.find("\n\n") {
            let frame: String = self.buf.drain(..idx + 2).collect();
            let mut data: Vec<&str> = Vec::new();
            for line in frame.lines() {
                if line.starts_with(':') {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("data:") {
                    data.push(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
            if !data.is_empty() {
                out.push(data.join("\n"));
            }
        }
        out
    }
}

enum Outcome {
    Aborted,
    /// The client was moved to another server (`Client::set_endpoint`) while this stream was open.
    EndpointChanged,
    Ended { error: String, connected_at: Option<Instant> },
}

/// Open one stream and pump it until it ends. Reading stops as soon as the client's endpoint
/// generation moves: the response keeps reading the socket it was opened on, so without that the
/// stream would stay attached to the environment the user just left until the idle watchdog fired.
async fn connect(client: &Client, host: &HostKey, tx: &UnboundedSender<SseMsg>, idle_timeout: Duration) -> Outcome {
    // Subscribed before the request: a switch that lands while the handshake is in flight bumps the
    // value, so the read loop's very first `changed()` fires instead of this stream attaching to the
    // environment the user just left and waiting out the idle watchdog.
    // `subscribe` treats the current value as seen, so only later bumps wake `changed()`.
    let mut generation = client.generation_rx();
    let start = tokio::time::timeout(CONNECT_TIMEOUT, async {
        let resp = client.event_stream().await?;
        let mut stream = resp.bytes_stream();
        let mut parser = SseParser::default();
        // Wait for the first event.
        loop {
            match stream.next().await {
                None => anyhow::bail!("Event stream disconnected"),
                Some(Err(e)) => return Err(e.into()),
                Some(Ok(bytes)) => {
                    let frames = parser.feed(&String::from_utf8_lossy(&bytes));
                    if let Some(first) = frames.first() {
                        let ev: Event = serde_json::from_str(first)?;
                        if ev.kind != "server.connected" {
                            anyhow::bail!("Event stream did not start with server.connected");
                        }
                        let rest: Vec<Event> =
                            frames[1..].iter().filter_map(|f| serde_json::from_str(f).ok()).collect();
                        return Ok((stream, parser, ev, rest));
                    }
                }
            }
        }
    })
    .await;
    let (mut stream, mut parser, first, rest) = match start {
        Err(_) => return Outcome::Ended { error: "Timed out connecting to server".into(), connected_at: None },
        Ok(Err(e)) => return Outcome::Ended { error: super::error_message(&e), connected_at: None },
        Ok(Ok(v)) => v,
    };
    let connected_at = Instant::now();
    let mut watches_endpoint = true;
    if tx.send(SseMsg::Event { host: host.clone(), event: Box::new(first) }).is_err() {
        return Outcome::Aborted;
    }
    let _ = tx.send(SseMsg::Status { status: ConnStatus::Connected, attempt: 0, error: None, switch: false });
    for ev in rest {
        let _ = tx.send(SseMsg::Event { host: host.clone(), event: Box::new(ev) });
    }
    loop {
        let next = tokio::select! {
            // A switch to another environment. The socket above belongs to the server we left, so
            // waiting for its next byte would leave the TUI with no live events (and the old
            // environment's events) for up to `idle_timeout`.
            changed = generation.changed(), if watches_endpoint => match changed {
                Ok(()) => return Outcome::EndpointChanged,
                // The client we borrow holds the sender, so this is unreachable; disabling the arm
                // rather than looping keeps a dropped sender from spinning here.
                Err(_) => {
                    watches_endpoint = false;
                    continue;
                }
            },
            () = tokio::time::sleep(idle_timeout) => {
                return Outcome::Ended { error: "Event stream stalled".into(), connected_at: Some(connected_at) };
            }
            next = stream.next() => next,
        };
        match next {
            None => {
                return Outcome::Ended { error: "Event stream disconnected".into(), connected_at: Some(connected_at) };
            }
            Some(Err(e)) => return Outcome::Ended { error: e.to_string(), connected_at: Some(connected_at) },
            Some(Ok(bytes)) => {
                for frame in parser.feed(&String::from_utf8_lossy(&bytes)) {
                    match serde_json::from_str::<Event>(&frame) {
                        Ok(ev) => {
                            if tx.send(SseMsg::Event { host: host.clone(), event: Box::new(ev) }).is_err() {
                                return Outcome::Aborted;
                            }
                        }
                        Err(e) => tracing::debug!("invalid event frame: {e}"),
                    }
                }
            }
        }
    }
}

/// How [`run`] retries after the stream ends.
#[derive(Clone)]
pub struct Retry {
    /// Re-resolve the server after every disconnect (`options.reconnect`): a managed service
    /// that stopped is started again, possibly on a new port/password. The client (and every
    /// clone of it) moves to the endpoint it returns.
    pub reconnect: Option<EndpointHook>,
    /// Wait before the next attempt.
    pub delay: Duration,
    /// Skip the wait when the first retry re-resolved the server (`if (attempt === 1) continue`).
    pub immediate: bool,
}

impl Retry {
    /// `createClientConnection` (full TUI): 1000 ms, first re-resolved retry immediate.
    pub fn tui(reconnect: Option<EndpointHook>) -> Retry {
        Retry { reconnect, delay: RECONNECT_DELAY, immediate: true }
    }

    /// The mini transport's receive loop (`stream-v2.transport.ts`): re-resolve, then 250 ms.
    pub fn mini(reconnect: Option<EndpointHook>) -> Retry {
        Retry { reconnect, delay: MINI_RECONNECT_DELAY, immediate: false }
    }
}

pub const MINI_RECONNECT_DELAY: Duration = Duration::from_millis(250);

/// Run the reconnecting event stream until the receiver is dropped.
pub async fn run(client: Client, host: HostKey, tx: UnboundedSender<SseMsg>, retry: Retry) {
    run_with_idle(client, host, tx, retry, IDLE_TIMEOUT).await
}

/// [`run`] with an explicit idle watchdog, so tests can use a short one instead of waiting
/// [`IDLE_TIMEOUT`]. Production always goes through [`run`].
pub(crate) async fn run_with_idle(client: Client, host: HostKey, tx: UnboundedSender<SseMsg>, retry: Retry, idle_timeout: Duration) {
    let mut attempt: u32 = 0;
    // The endpoint generation the reconnect hook resolved for. The hook is the *local* managed
    // service: it re-resolves this machine and moves the whole client to what it returns. Once a
    // switch (`Client::set_endpoint`) has taken the client to another environment, that resolution
    // is stale and running it would drag every request, and the terminal websocket, back home — so
    // record the generation here and only call the hook while it still matches.
    let mut hook_generation = client.generation();
    // Set after a deliberate switch so the status sent at the top of the loop says "the stream is
    // reattaching because the user moved", not "the connection broke". The app keeps its Connected
    // state for that message, so opening a remote chat never flashes the reconnect modal.
    let mut switched = false;
    loop {
        let status = if attempt == 0 { ConnStatus::Connecting } else { ConnStatus::Reconnecting };
        if tx.send(SseMsg::Status { status, attempt, error: None, switch: switched }).is_err() {
            return;
        }
        switched = false;
        match connect(&client, &host, &tx, idle_timeout).await {
            Outcome::Aborted => return,
            // The user switched environments: reconnect to the client's new base at once. No
            // backoff, no attempt bump and no error, so the status line never claims a broken
            // connection for a deliberate move. `attempt = 0` makes the loop top report
            // `Connecting`, and the switch alone must not re-enable the local service hook.
            Outcome::EndpointChanged => {
                tracing::info!(url = %client.base(), "event stream follows the new environment");
                attempt = 0;
                switched = true;
                continue;
            }
            Outcome::Ended { error, connected_at } => {
                if connected_at.is_some_and(|t| t.elapsed() >= RECONNECT_DELAY) {
                    attempt = 0;
                }
                attempt += 1;
                tracing::info!(attempt, error = %error, "event stream disconnected");
                if tx
                    .send(SseMsg::Status { status: ConnStatus::Reconnecting, attempt, error: Some(error), switch: false })
                    .is_err()
                {
                    return;
                }
                if let Some(reconnect) = &retry.reconnect {
                    if client.generation() == hook_generation {
                        let resolving = client.generation();
                        let next = reconnect().await;
                        if tx.is_closed() {
                            return;
                        }
                        if client.generation() != resolving {
                            // The user switched environments while the hook was resolving this
                            // machine: its answer describes the environment we left, and applying
                            // it would drag the client back. Keep the switch.
                            tracing::info!(url = %client.base(), "event stream follows the new environment");
                        } else {
                            match next {
                                Ok(endpoint) => {
                                    if endpoint.url.trim_end_matches('/') != client.base() {
                                        tracing::info!(url = %endpoint.url, "server endpoint changed");
                                    }
                                    client.set_endpoint(&endpoint);
                                    // This resolution is the new baseline the hook belongs to.
                                    hook_generation = client.generation();
                                    if retry.immediate && attempt == 1 {
                                        continue;
                                    }
                                }
                                Err(e) => tracing::info!(attempt, error = %super::error_message(&e), "server resolution failed"),
                            }
                        }
                    } else {
                        // A switch moved the client since the loop started: keep following it.
                        tracing::info!(url = %client.base(), "event stream follows the new environment");
                    }
                }
                tokio::time::sleep(retry.delay).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_frames() {
        let mut p = SseParser::default();
        assert!(p.feed("data: {\"a\":1}").is_empty());
        let out = p.feed("\n\n: heartbeat\n\ndata: {\"b\":2}\n\n");
        assert_eq!(out, vec!["{\"a\":1}".to_string(), "{\"b\":2}".to_string()]);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn connects_to_mock_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("GET /api/event"));
            assert!(req.to_lowercase().contains("authorization: basic b3blbmnvzgu6c2vjcmv0"));
            let body = "data: {\"id\":\"evt_1\",\"type\":\"server.connected\",\"data\":{}}\n\n: heartbeat\n\ndata: {\"id\":\"evt_2\",\"created\":1,\"type\":\"session.renamed\",\"data\":{\"sessionID\":\"ses_1\",\"title\":\"T\"}}\n\n";
            let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{body}");
            sock.write_all(resp.as_bytes()).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        });
        let client = crate::api::Client::new(&format!("http://{addr}"), Some("secret"), "/tmp");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client, HostKey::local(), tx, Retry::tui(None)));
        let mut kinds = Vec::new();
        while let Ok(Some(m)) = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv()).await {
            match m {
                SseMsg::Status { status, .. } => kinds.push(format!("{status:?}")),
                SseMsg::Event { event, .. } => kinds.push(event.kind.clone()),
            }
            if kinds.iter().any(|k| k == "session.renamed") {
                break;
            }
        }
        task.abort();
        assert_eq!(kinds, vec!["Connecting", "server.connected", "Connected", "session.renamed"]);
    }

    /// A mock event server: every accepted stream sends `server.connected`; with `close` the
    /// stream then ends (a dropped service), otherwise it stays open. Reports each request's
    /// arrival time and lower-cased `authorization` header.
    async fn mock(close: bool) -> (String, tokio::sync::mpsc::UnboundedReceiver<(Instant, String)>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                    let auth = req.lines().find_map(|l| l.strip_prefix("authorization: ")).unwrap_or("").trim().to_string();
                    let _ = tx.send((Instant::now(), auth));
                    let body = "data: {\"id\":\"evt_1\",\"type\":\"server.connected\",\"data\":{}}\n\n";
                    let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{body}");
                    let _ = sock.write_all(resp.as_bytes()).await;
                    if !close {
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                });
            }
        });
        (url, rx)
    }

    /// A URL nothing listens on (connection refused).
    async fn dead() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}", l.local_addr().unwrap())
    }

    fn auth(password: &str) -> String {
        use base64::Engine;
        format!("basic {}", base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"))).to_lowercase()
    }

    /// A reconnect hook handing out `endpoints` in order (the last one repeats), recording calls.
    fn hook(endpoints: Vec<super::super::Endpoint>) -> (EndpointHook, std::sync::Arc<std::sync::Mutex<Vec<Instant>>>) {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        let hook: EndpointHook = std::sync::Arc::new(move || {
            let mut c = seen.lock().unwrap();
            c.push(Instant::now());
            let e = endpoints[(c.len() - 1).min(endpoints.len() - 1)].clone();
            Box::pin(async move { Ok(e) })
        });
        (hook, calls)
    }

    /// `runStream`: after a disconnect the managed-service reconnect runs, the client moves to
    /// the endpoint it returns (new port and password), and the first retry does not wait.
    #[tokio::test]
    async fn reconnect_hook_moves_to_new_endpoint_immediately() {
        let (old, mut old_rx) = mock(true).await;
        let (new, mut new_rx) = mock(false).await;
        let (hook, calls) = hook(vec![super::super::Endpoint { url: new.clone(), password: Some("fresh".into()) }]);
        let client = crate::api::Client::new(&old, Some("stale"), "/tmp");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(Some(hook))));
        let (_, old_auth) = old_rx.recv().await.unwrap();
        assert_eq!(old_auth, auth("stale"));
        let (at, new_auth) = tokio::time::timeout(Duration::from_secs(3), new_rx.recv()).await.unwrap().unwrap();
        assert_eq!(new_auth, auth("fresh"));
        let called = calls.lock().unwrap().clone();
        assert_eq!(called.len(), 1);
        assert!(at.duration_since(called[0]) < Duration::from_millis(500), "first retry should not wait");
        let mut statuses = Vec::new();
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            if let SseMsg::Status { status, attempt, error, switch } = m {
                assert!(!switch, "a real disconnect is not a switch: {status:?}");
                statuses.push((status, attempt, error.is_some()));
            }
        }
        task.abort();
        assert_eq!(
            statuses,
            vec![
                (ConnStatus::Connecting, 0, false),
                (ConnStatus::Connected, 0, false),
                (ConnStatus::Reconnecting, 1, true),
                (ConnStatus::Reconnecting, 1, false),
                (ConnStatus::Connected, 0, false),
            ]
        );
        // Every clone of the client (terminal websocket, requests) follows.
        assert_eq!(client.base(), new);
        assert!(client.terminal_url("pty_1", "t", 0, "a").starts_with(&new.replacen("http://", "ws://", 1)));
    }

    /// Later retries back off by the reconnect delay even when the hook resolves.
    #[tokio::test]
    async fn later_retries_wait_for_the_delay() {
        let (old, _old_rx) = mock(true).await;
        let (new, mut new_rx) = mock(false).await;
        let gone = dead().await;
        let (hook, calls) = hook(vec![
            super::super::Endpoint { url: gone, password: None },
            super::super::Endpoint { url: new.clone(), password: None },
        ]);
        let client = crate::api::Client::new(&old, None, "/tmp");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(Some(hook))));
        let (at, _) = tokio::time::timeout(Duration::from_secs(5), new_rx.recv()).await.unwrap().unwrap();
        task.abort();
        let called = calls.lock().unwrap().clone();
        assert_eq!(called.len(), 2);
        let waited = at.duration_since(called[1]);
        assert!(waited >= RECONNECT_DELAY - Duration::from_millis(50), "second retry waited {waited:?}");
        // Windows takes about 2 s to refuse a connection to a closed local port.
        let immediate = Duration::from_millis(if cfg!(windows) { 3000 } else { 500 });
        assert!(called[1].duration_since(called[0]) < immediate, "first retry was immediate");
    }

    /// A failing hook keeps the old endpoint and retries after the delay.
    #[tokio::test]
    async fn failed_resolution_keeps_endpoint() {
        let (old, mut old_rx) = mock(true).await;
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        let hook: EndpointHook = std::sync::Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Err(anyhow::anyhow!("Timed out waiting for the background service to start")) })
        });
        let client = crate::api::Client::new(&old, None, "/tmp");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(Some(hook))));
        let (first, _) = old_rx.recv().await.unwrap();
        let (second, _) = tokio::time::timeout(Duration::from_secs(3), old_rx.recv()).await.unwrap().unwrap();
        task.abort();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(second.duration_since(first) >= RECONNECT_DELAY - Duration::from_millis(50));
        assert_eq!(client.base(), old);
    }

    /// Mini's receive loop re-resolves and then always waits 250 ms.
    #[tokio::test]
    async fn mini_retry_waits_short_delay() {
        let (old, _old_rx) = mock(true).await;
        let (new, mut new_rx) = mock(false).await;
        let (hook, calls) = hook(vec![super::super::Endpoint { url: new.clone(), password: None }]);
        let client = crate::api::Client::new(&old, None, "/tmp");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::mini(Some(hook))));
        let (at, _) = tokio::time::timeout(Duration::from_secs(3), new_rx.recv()).await.unwrap().unwrap();
        task.abort();
        let called = calls.lock().unwrap().clone();
        let waited = at.duration_since(called[0]);
        assert!(waited >= MINI_RECONNECT_DELAY - Duration::from_millis(20) && waited < RECONNECT_DELAY, "waited {waited:?}");
        assert_eq!(client.base(), new);
    }

    /// The watchdog arm still exists after adding the generation arm: a stream that goes silent is
    /// still reported as stalled and retried (with a short idle timeout here instead of 45 s).
    #[tokio::test]
    async fn a_silent_stream_is_still_reported_as_stalled() {
        // Arrange: a server that opens the stream and then sends nothing more.
        let (url, mut reqs) = mock(false).await;
        let client = crate::api::Client::new(&url, None, "/tmp");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let idle = Duration::from_millis(200);
        let task = tokio::spawn(run_with_idle(client, HostKey::local(), tx, Retry::tui(None), idle));
        reqs.recv().await.unwrap();

        // Act: wait for the watchdog to fire.
        let mut stalled = None;
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            if let SseMsg::Status { status: ConnStatus::Reconnecting, error: Some(error), .. } = m {
                stalled = Some(error);
                break;
            }
        }
        task.abort();

        // Assert.
        let error = stalled.expect("a silent stream must be reported as stalled");
        assert!(error.contains("stalled"), "error was {error:?}");
    }

    /// A switch replaces the endpoint under an already-open stream (`apply_switch` →
    /// `set_endpoint`). The response keeps reading the socket it was opened on, so without the
    /// generation arm the stream would stay on the environment the user left until the idle
    /// watchdog fired: no live transcript, and the old environment's events applied to the new
    /// environment's store. The stream must re-attach at once instead.
    #[tokio::test]
    async fn a_connection_switch_reconnects_without_waiting_for_the_idle_watchdog() {
        // Arrange: two live servers, a stream open against the first.
        let (first, mut first_rx) = mock(false).await;
        let (second, mut second_rx) = mock(false).await;
        let client = crate::api::Client::new(&first, None, "/tmp");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(None)));
        first_rx.recv().await.unwrap();

        // Act: the user switches environments, exactly as `apply_switch` does.
        let switched_at = Instant::now();
        client.set_endpoint(&super::super::Endpoint { url: second.clone(), password: Some("fresh".into()) });

        // Assert: the new server is contacted far sooner than `IDLE_TIMEOUT` could notice.
        let (reopened_at, auth_header) = tokio::time::timeout(Duration::from_secs(2), second_rx.recv())
            .await
            .expect("the stream must follow a switch without waiting for the idle watchdog")
            .unwrap();
        task.abort();
        assert_eq!(auth_header, auth("fresh"));
        let took = reopened_at.duration_since(switched_at);
        assert!(took < Duration::from_secs(2), "re-attached only after {took:?}");
        assert_eq!(client.base(), second);

        // Assert: a deliberate switch is not a failure. The status the loop sends while it
        // reattaches is marked `switch`, so the app can keep `Connected` and never flash the
        // reconnect modal over the chat it is opening. A real `Connecting` must not leak.
        let mut statuses = Vec::new();
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            if let SseMsg::Status { status, attempt, error, switch } = m {
                statuses.push((status, attempt, error, switch));
            }
        }
        let switch_at = statuses
            .iter()
            .position(|(_, _, _, switch)| *switch)
            .expect("the switch must be announced as such");
        assert!(
            !statuses.iter().any(|(status, _, error, _)| *status == ConnStatus::Reconnecting || error.is_some()),
            "a deliberate switch must not report a failure: {statuses:?}"
        );
        assert!(
            !statuses.iter().skip(switch_at + 1).any(|(status, _, _, switch)| !switch && *status == ConnStatus::Connecting),
            "the reattach after the switch must stay marked: {statuses:?}"
        );
    }

    /// The generation arm must not swallow real failures: a stream that genuinely ends still goes
    /// through the retry/backoff path, with the `Reconnecting` status and its error.
    #[tokio::test]
    async fn a_normal_disconnect_still_takes_the_retry_backoff_path() {
        // Arrange: a server that drops the stream right after `server.connected`, no hook.
        let (url, mut reqs) = mock(true).await;
        let client = crate::api::Client::new(&url, None, "/tmp");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client, HostKey::local(), tx, Retry::tui(None)));

        // Act: let the stream end and the loop retry.
        let (first, _) = reqs.recv().await.unwrap();
        let (second, _) = tokio::time::timeout(Duration::from_secs(3), reqs.recv())
            .await
            .expect("a real disconnect must be retried")
            .unwrap();
        task.abort();

        // Assert: the retry waited the reconnect delay, and the failure was reported as such.
        assert!(second.duration_since(first) >= RECONNECT_DELAY - Duration::from_millis(50));
        let mut statuses = Vec::new();
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            if let SseMsg::Status { status, attempt, error, switch } = m {
                assert!(!switch, "a real disconnect is not a switch: {status:?}");
                statuses.push((status, attempt, error));
            }
        }
        assert!(
            statuses.iter().any(|(status, _, error)| *status == ConnStatus::Reconnecting && error.is_some()),
            "statuses after a disconnect: {statuses:?}"
        );
    }

    /// The reconnect hook is the *local* managed service: it re-resolves this machine and moves the
    /// whole client to what it returns. Once a switch has taken the client to another environment,
    /// running it would drag every request and the terminal websocket back home, so it must be
    /// skipped and the stream must keep following the environment the user chose.
    #[tokio::test]
    async fn the_local_reconnect_hook_is_skipped_once_a_switch_moved_the_stream() {
        // Arrange: a live remote server, and a hook that would resolve this machine locally.
        let (remote, mut remote_rx) = mock(false).await;
        let (local, mut local_rx) = mock(false).await;
        let (moved_to, mut moved_to_rx) = mock(true).await;
        let (hook, calls) = hook(vec![super::super::Endpoint { url: local.clone(), password: None }]);
        let client = crate::api::Client::new(&remote, None, "/tmp");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(Some(hook))));
        remote_rx.recv().await.unwrap();

        // Act: switch to another environment, then let that stream die as a dropped service would.
        let switched_at = Instant::now();
        client.set_endpoint(&super::super::Endpoint { url: moved_to.clone(), password: None });
        moved_to_rx.recv().await.unwrap();
        let (retried_at, _) = tokio::time::timeout(Duration::from_secs(3), moved_to_rx.recv())
            .await
            .expect("the stream must retry the environment it was switched to")
            .unwrap();
        task.abort();

        // Assert: never re-resolved locally, and the retry went to the switched-to server after the
        // ordinary reconnect delay (a switch is followed at once; the next real failure backs off).
        assert_eq!(calls.lock().unwrap().len(), 0, "the local hook ran after a switch");
        assert!(local_rx.try_recv().is_err(), "the client was dragged back to the local service");
        assert_eq!(client.base(), moved_to);
        assert!(retried_at.duration_since(switched_at) < Duration::from_secs(3));
    }

    /// The generation gate must not disable the hook for an ordinary disconnect: with no switch,
    /// the local managed service is still re-resolved (this is how a stopped service on this
    /// machine comes back, possibly on a new port and password).
    #[tokio::test]
    async fn the_local_reconnect_hook_still_runs_when_no_switch_moved_the_stream() {
        // Arrange: a dead local service and a hook that resolves a restarted one.
        let (gone, mut gone_rx) = mock(true).await;
        let (local, mut local_rx) = mock(false).await;
        let (hook, calls) = hook(vec![super::super::Endpoint { url: local.clone(), password: Some("restarted".into()) }]);
        let client = crate::api::Client::new(&gone, None, "/tmp");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(client.clone(), HostKey::local(), tx, Retry::tui(Some(hook))));
        gone_rx.recv().await.unwrap();

        // Act: the stream ends by itself, no switch involved.
        let (_, auth_header) = tokio::time::timeout(Duration::from_secs(3), local_rx.recv())
            .await
            .expect("the local hook must still re-resolve the service")
            .unwrap();
        task.abort();

        // Assert: the hook ran once and the client followed it.
        assert_eq!(auth_header, auth("restarted"));
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(client.base(), local);
    }
}
