use super::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn anonymous_timeouts_are_capped_so_a_stall_errors() {
    // General defaults (300s/900s) and disabled timeouts cap to 15s/120s anonymous;
    // an explicitly shorter configured timeout is kept.
    let capped = clamp_anonymous(Timeouts {
        header: Some(Duration::from_secs(300)),
        chunk: Some(Duration::from_secs(900)),
        total: None,
    });
    assert_eq!(capped.header, Some(Duration::from_secs(15)));
    assert_eq!(capped.chunk, Some(Duration::from_secs(120)));
    let disabled = clamp_anonymous(Timeouts { header: None, chunk: None, total: None });
    assert_eq!(disabled.header, Some(Duration::from_secs(15)));
    assert_eq!(disabled.chunk, Some(Duration::from_secs(120)));
    let shorter = clamp_anonymous(Timeouts {
        header: Some(Duration::from_secs(5)),
        chunk: Some(Duration::from_secs(9)),
        total: Some(Duration::from_secs(60)),
    });
    assert_eq!(shorter.header, Some(Duration::from_secs(5)));
    assert_eq!(shorter.chunk, Some(Duration::from_secs(9)));
    assert_eq!(shorter.total, Some(Duration::from_secs(60)));
}

async fn runtime() -> PathBuf {
    // Never skip these transport tests. An explicit test runtime avoids a download; otherwise
    // acquire the existing pinned release into an isolated, rally-owned test cache.
    static RUNTIME: tokio::sync::OnceCell<(tempfile::TempDir, PathBuf)> = tokio::sync::OnceCell::const_new();
    RUNTIME
        .get_or_init(|| async {
            let root = tempfile::Builder::new().prefix("rally-bun-test-").tempdir().unwrap();
            let path = match std::env::var_os("RALLY_TEST_BUN_PATH") {
                Some(path) => path.into(),
                None => rally_util::bun::BunResolver::new(root.path().join("bin"))
                    .resolve()
                    .await
                    .expect("Bun transport tests need pinned Bun 1.4.4; set RALLY_TEST_BUN_PATH to an available runtime"),
            };
            (root, path)
        })
        .await
        .1
        .clone()
}

fn prepared(url: &str) -> PreparedRequest {
    PreparedRequest {
        method: "POST".into(),
        url: url.into(),
        headers: [
            ("authorization".into(), "Bearer public".into()),
            ("user-agent".into(), "rally-transport-test".into()),
            ("content-type".into(), "application/json".into()),
        ]
        .into(),
        body: r#"{"model":"subq-savant-1.4-free","input":"OK","stream":true}"#.into(),
        json_body: serde_json::json!({}),
        encoding: None,
        tls: None,
    }
}

fn limits() -> Timeouts {
    Timeouts { header: Some(Duration::from_secs(5)), chunk: Some(Duration::from_secs(5)), total: Some(Duration::from_secs(10)) }
}

async fn send(prepared: &PreparedRequest, timeouts: Timeouts) -> Result<HttpExecution, AIError> {
    run(prepared, None, timeouts, None, async { Ok(runtime().await) }, RUNTIME_SETUP_TIMEOUT, HELPER).await
}

#[derive(Debug)]
struct Captured {
    headers: String,
    body: Vec<u8>,
}

// Real HTTP over a socket, not a fake subprocess stdout, exercises Bun's incremental fetch.
async fn server(
    status: u16,
    headers: &str,
    chunks: Vec<(Duration, Vec<u8>)>,
    header_delay: Duration,
) -> (String, tokio::sync::oneshot::Receiver<Captured>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/responses", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let headers = headers.to_string();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let header_end = loop {
            let mut byte = [0];
            if socket.read_exact(&mut byte).await.is_err() {
                return;
            }
            request.push(byte[0]);
            if request.ends_with(b"\r\n\r\n") {
                break request.len();
            }
        };
        let text = String::from_utf8_lossy(&request).into_owned();
        let length: usize = text
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
            .unwrap_or(0);
        request.resize(header_end + length, 0);
        if socket.read_exact(&mut request[header_end..]).await.is_err() {
            return;
        }
        let _ = tx.send(Captured { headers: text, body: request[header_end..].to_vec() });
        tokio::time::sleep(header_delay).await;
        if socket
            .write_all(format!("HTTP/1.1 {status} Test\r\ntransfer-encoding: chunked\r\nconnection: close\r\n{headers}\r\n").as_bytes())
            .await
            .is_err()
        {
            return;
        }
        for (delay, chunk) in chunks {
            tokio::time::sleep(delay).await;
            if socket.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await.is_err() {
                return;
            }
            if socket.write_all(&chunk).await.is_err() {
                return;
            }
            if socket.write_all(b"\r\n").await.is_err() {
                return;
            }
        }
        let _ = socket.write_all(b"0\r\n\r\n").await;
    });
    (url, rx, task)
}

fn anon() -> Headers {
    let mut h = Headers::new();
    h.insert("authorization".into(), "Bearer public".into());
    h
}

fn keyed() -> Headers {
    let mut h = Headers::new();
    h.insert("authorization".into(), "Bearer sk-live-abc123".into());
    h
}

#[test]
fn selection_is_opt_in_and_checks_provider_and_real_https_host_boundaries() {
    // The free tier is anonymous: no flag needed, no configuration.
    let none = Headers::new();
    let bare = anon();
    let mut lower = Headers::new();
    lower.insert("authorization".into(), "bearer public".into());
    for provider in ["opencode", "opencode-go"] {
        for url in ["https://opencode.ai/v1", "https://inference.opencode.ai/v1", "https://OPENCODE.AI/v1"] {
            for headers in [&none, &bare, &lower] {
                assert!(selected(Some(provider), url, None, headers), "{provider} {url}");
                // The opt-out wins over the default.
                assert!(!selected(Some(provider), url, Some("0"), headers));
                assert!(!selected(Some(provider), url, Some("FALSE"), headers));
                // The forced-on value keeps working.
                assert!(selected(Some(provider), url, Some("1"), headers));
                assert!(selected(Some(provider), url, Some("TRUE"), headers));
            }
        }
    }
    // A real credential stays on Rust unless explicitly forced.
    for provider in ["opencode", "opencode-go"] {
        let url = "https://opencode.ai/v1";
        assert!(!selected(Some(provider), url, None, &keyed()));
        assert!(!selected(Some(provider), url, Some("0"), &keyed()));
        assert!(!selected(Some(provider), url, Some("yes"), &keyed()));
        // Forced on, as before the free tier became the default.
        assert!(selected(Some(provider), url, Some("1"), &keyed()));
    }
    // Any other credential shape is not the free tier.
    for value in ["Bearer ", "Bearer publickey", "Basic public", "Bearer  public extra"] {
        let mut h = Headers::new();
        h.insert("authorization".into(), value.into());
        assert!(!selected(Some("opencode"), "https://opencode.ai/v1", None, &h), "{value}");
    }
    for url in [
        "http://opencode.ai/v1",
        "https://opencode.ai.evil.test/v1",
        "https://fakeopencode.ai/v1",
        "https://evil.test/opencode.ai",
        "https://opencode.ai@evil.test/v1",
        "https://user@opencode.ai/v1",
        "https://127.0.0.1/v1",
        "garbage",
    ] {
        assert!(!selected(Some("opencode"), url, None, &bare), "{url}");
        assert!(!selected(Some("opencode"), url, Some("1"), &bare), "{url}");
    }
    for provider in [None, Some("openai"), Some("custom"), Some("opencode-go-evil")] {
        assert!(!selected(provider, "https://opencode.ai/v1", None, &bare));
        assert!(!selected(provider, "https://opencode.ai/v1", Some("1"), &bare));
    }
}

#[test]
fn proxy_uses_shared_lowercase_precedence_and_no_proxy_rules() {
    let env = |key: &str| match key {
        "https_proxy" => Some("http://low:8080".into()),
        "HTTPS_PROXY" => Some("http://upper:8080".into()),
        "NO_PROXY" => Some("opencode.ai".into()),
        _ => None,
    };
    assert_eq!(proxy("https://opencode.ai/v1", &env).unwrap(), None);
    assert_eq!(proxy("https://other.test/v1", &env).unwrap().as_deref(), Some("http://low:8080/"));
    let unsupported = |key: &str| if key == "https_proxy" { Some("socks5://proxy:1080".into()) } else { None };
    assert!(proxy("https://opencode.ai/v1", &unsupported).unwrap_err().message.contains("only HTTP/HTTPS proxies"));
}

#[tokio::test]
async fn incremental_stream_preserves_body_auth_identity_headers_and_compression() {
    let (url, request, task) = server(
        200,
        "content-type: text/event-stream\r\n",
        vec![(Duration::ZERO, b"data: first\n\n".to_vec()), (Duration::from_millis(700), b"data: second\n\n".to_vec())],
        Duration::ZERO,
    )
    .await;
    let mut prepared = prepared(&url);
    prepared.encoding = Some(crate::types::RequestEncoding::Gzip);
    let mut response = send(&prepared, limits()).await.unwrap();
    assert_eq!(response.http.status, 200);
    let first = tokio::time::timeout(Duration::from_millis(400), response.body.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(first, "data: first\n\n");
    let second = response.body.next().await.unwrap().unwrap();
    assert_eq!(second, "data: second\n\n");
    assert!(response.body.next().await.is_none());
    let captured = request.await.unwrap();
    let headers = captured.headers.to_ascii_lowercase();
    assert!(headers.contains("authorization: bearer public"));
    assert!(headers.contains("user-agent: rally-transport-test"));
    assert!(headers.contains("content-encoding: gzip"));
    let mut decoded = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(captured.body.as_slice()), &mut decoded).unwrap();
    assert_eq!(decoded, prepared.body);
    task.await.unwrap();
}

#[tokio::test]
async fn non_success_preserves_status_body_headers_and_retry_after_without_retrying() {
    let raw = r#"{"type":"error","error":{"type":"FreeUsageLimitError","message":"denied"}}"#;
    let (url, _, task) = server(
        429,
        "content-type: application/json\r\nretry-after: 60\r\nx-test: original\r\n",
        vec![(Duration::ZERO, raw.as_bytes().to_vec())],
        Duration::ZERO,
    )
    .await;
    let error = match send(&prepared(&url), limits()).await {
        Err(e) => e,
        Ok(_) => panic!("expected 429"),
    };
    assert_eq!(error.body.as_deref(), Some(raw));
    let http = error.http.as_ref().unwrap();
    assert_eq!(http.status, 429);
    assert_eq!(http.headers.get("x-test").map(String::as_str), Some("original"));
    assert!(matches!(error.kind, crate::error::ErrorKind::QuotaExceeded { retry_after_ms: Some(ms) } if ms == 60000.0));
    task.await.unwrap();
}

fn error(result: Result<HttpExecution, AIError>) -> AIError {
    match result {
        Err(e) => e,
        Ok(_) => panic!("expected transport error"),
    }
}

#[tokio::test]
async fn missing_runtime_and_malformed_helper_output_are_actionable_and_redacted() {
    let p = prepared("http://127.0.0.1:1/private?secret=never-print");
    let e = error(run(&p, None, limits(), None, async { Ok(PathBuf::from("/nonexistent/rally-bun")) }, RUNTIME_SETUP_TIMEOUT, HELPER).await);
    assert!(e.message.contains("RALLY_BUN_PATH"));
    assert!(!e.message.contains("never-print"));
    for script in [
        "process.exit(7)",
        "console.log('secret-runtime-diagnostic')",
        "process.stdout.write(Buffer.from([0,0,0,0]))",
        "process.stdout.write(Buffer.from([127,255,255,255]))",
        "process.stdout.write(Buffer.from([0,0,0,4,72,123]))",
    ] {
        let e = error(run(&p, None, limits(), None, async { Ok(runtime().await) }, RUNTIME_SETUP_TIMEOUT, script).await);
        assert!(!e.message.contains("secret-runtime-diagnostic"));
        assert!(!e.message.contains("never-print"));
    }
}

const FAKE_HEADERS: &str = r#"
const h=Buffer.from(JSON.stringify({status:200,headers:{"x-test-pid":String(process.pid)}}));
const n=Buffer.alloc(4);n.writeUInt32BE(h.length+1);
process.stdout.write(Buffer.concat([n,Buffer.from("H"),h]));
"#;

#[tokio::test]
async fn early_eof_and_nonzero_exit_after_headers_are_errors() {
    for suffix in [
        "process.exit(0)",
        "process.stdout.write(Buffer.from([0,0,0,1,69]));process.exit(9)",
        "process.stdout.write(Buffer.from([0,0,0,1,88]));",
    ] {
        let script = format!("{FAKE_HEADERS}\n{suffix}");
        let p = prepared("http://127.0.0.1:1");
        let mut execution = run(&p, None, limits(), None, async { Ok(runtime().await) }, RUNTIME_SETUP_TIMEOUT, &script).await.unwrap();
        assert!(execution.body.next().await.unwrap().is_err());
    }
}

#[tokio::test]
async fn runtime_provisioning_is_outside_the_requests_own_deadlines() {
    // A slow runtime (a cold install) must not consume the request's header or total budget: the
    // deadlines apply to the HTTP exchange only.
    let script = format!("{FAKE_HEADERS}\nprocess.exit(0);\n");
    let p = prepared("http://127.0.0.1:1");
    let slow = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(runtime().await)
    };
    let mut execution =
        run(&p, None, Timeouts { header: Some(Duration::from_millis(150)), total: Some(Duration::from_millis(200)), ..limits() }, None, slow, RUNTIME_SETUP_TIMEOUT, &script)
            .await
            .unwrap();
    // The helper's headers arrive after the slow provisioning, so the request still succeeds.
    assert_eq!(execution.http.status, 200);
    assert!(execution.body.next().await.unwrap().is_err());
}

#[tokio::test]
async fn a_runtime_that_never_resolves_fails_with_an_actionable_error() {
    let p = prepared("http://127.0.0.1:1");
    let forever = async {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        Ok(runtime().await)
    };
    let e = error(run(&p, None, limits(), None, forever, Duration::from_millis(250), HELPER).await);
    assert!(e.message.contains("RALLY_BUN_PATH"), "{}", e.message);
    assert!(!e.message.contains("never-print"));
}

#[tokio::test]
async fn header_chunk_and_total_deadlines_apply_to_the_helper() {
    let path = runtime().await;
    let p = prepared("http://127.0.0.1:1");
    let never = "setInterval(()=>{},1000);await new Promise(()=>{});";
    let short = Duration::from_millis(300);
    let e = error(run(&p, None, Timeouts { header: Some(short), ..limits() }, None, async { Ok(path.clone()) }, RUNTIME_SETUP_TIMEOUT, never).await);
    assert!(matches!(e.kind, crate::error::ErrorKind::Transport { ref code, .. } if code.as_deref() == Some("Timeout")));
    for timeouts in [Timeouts { chunk: Some(short), ..limits() }, Timeouts { total: Some(short), chunk: None, ..limits() }] {
        let script = format!("{FAKE_HEADERS}\nsetInterval(()=>{{}},1000);await new Promise(()=>{{}});");
        let mut execution = run(&p, None, timeouts, None, async { Ok(path.clone()) }, RUNTIME_SETUP_TIMEOUT, &script).await.unwrap();
        let e = execution.body.next().await.unwrap().unwrap_err();
        assert!(matches!(e.kind, crate::error::ErrorKind::Transport { ref code, .. } if code.as_deref() == Some("Timeout")));
    }
}

#[derive(Default)]
struct Hook(std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl HttpHook for Hook {
    async fn request(&self, mut request: WireRequest) -> Result<WireRequest, String> {
        request.headers.insert("x-hook".into(), "request".into());
        request.body = Some(r#"{"hooked":true}"#.into());
        Ok(request)
    }
    async fn response(&self, request: &WireRequest, mut response: WireResponse) -> Result<WireResponse, String> {
        assert!(request.body.as_deref().unwrap().contains("hooked"));
        assert_eq!(response.status, 200);
        assert_eq!(response.body.as_deref(), Some("original"));
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        response.status = 429;
        response.headers.insert("retry-after".into(), "12".into());
        response.body = Some(r#"{"error":{"type":"FreeUsageLimitError"}}"#.into());
        Ok(response)
    }
}

#[tokio::test]
async fn request_and_response_hooks_keep_their_order_and_can_change_status() {
    let (url, captured, task) = server(200, "", vec![(Duration::ZERO, b"original".to_vec())], Duration::ZERO).await;
    let p = prepared(&url);
    let hook = Hook::default();
    let wire = hook.request(WireRequest::from_prepared(&p)).await.unwrap();
    let e = error(run(&p, Some(&wire), limits(), Some(&hook), async { Ok(runtime().await) }, RUNTIME_SETUP_TIMEOUT, HELPER).await);
    assert_eq!(e.http.unwrap().status, 429);
    assert!(matches!(e.kind, crate::error::ErrorKind::QuotaExceeded { retry_after_ms: Some(ms) } if ms == 12000.0));
    assert_eq!(hook.0.load(std::sync::atomic::Ordering::Relaxed), 1);
    let captured = captured.await.unwrap();
    assert!(captured.headers.to_ascii_lowercase().contains("x-hook: request"));
    assert_eq!(captured.body, br#"{"hooked":true}"#);
    task.await.unwrap();
}

struct Middleware;

#[async_trait::async_trait]
impl super::super::HttpMiddleware for Middleware {
    async fn on_request(&self, _: &crate::types::LLMRequest, prepared: &mut PreparedRequest) -> Result<(), AIError> {
        prepared.headers.insert("x-middleware".into(), "compiled".into());
        Ok(())
    }
}

#[tokio::test]
async fn middleware_and_existing_sse_parser_work_with_helper_bytes() {
    let data = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let (url, captured, task) =
        server(200, "content-type: text/event-stream\r\n", vec![(Duration::ZERO, data.to_vec())], Duration::ZERO).await;
    let settings = serde_json::json!({"baseURL":url.trim_end_matches("/responses"),"apiKey":"public"});
    let model =
        crate::providers::language_model("@opencode/ai/providers/openai-compatible", "subq-savant-1.4-free", settings.as_object().unwrap())
            .unwrap()
            .with_provider("opencode");
    let request = crate::types::LLMRequest::new(model).message(crate::types::Message::user_text("OK"));
    let client = crate::Client::new().with_middleware(std::sync::Arc::new(Middleware));
    let mut compiled = client.compile(&request).await.unwrap();
    // The helper accepts general local URLs internally; only production selection is host-restricted.
    compiled.prepared.url = url;
    let mut execution = send(&compiled.prepared, limits()).await.unwrap();
    let mut driver = crate::client::StreamDriver::new(&compiled.request);
    let mut events = Vec::new();
    while let Some(bytes) = execution.body.next().await {
        let (next, failed) = driver.push_events(&bytes.unwrap());
        assert!(failed.is_none(), "{failed:?}");
        events.extend(next);
    }
    let (last, failed) = driver.finish_events();
    assert!(failed.is_none(), "{failed:?}");
    events.extend(last);
    assert!(events.iter().any(|e| matches!(e, crate::types::LLMEvent::TextDelta { text, .. } if text == "OK")));
    assert_eq!(events.iter().filter(|e| matches!(e, crate::types::LLMEvent::Finish { .. })).count(), 1);
    assert!(captured.await.unwrap().headers.to_ascii_lowercase().contains("x-middleware: compiled"));
    task.await.unwrap();
}

#[tokio::test]
async fn explicit_proxy_is_used_by_bun_and_no_request_identity_is_rewritten() {
    let (url, captured, task) = server(200, "", vec![(Duration::ZERO, b"proxied".to_vec())], Duration::ZERO).await;
    let p = prepared("http://does-not-resolve.invalid/v1/responses");
    let mut wire = input(&p, None).unwrap();
    wire.proxy = Some(url.trim_end_matches("/v1/responses").into());
    let mut execution = tokio::time::timeout(Duration::from_secs(5), open(&runtime().await, HELPER, wire)).await.unwrap().unwrap();
    assert_eq!(execution.body.next().await.unwrap().unwrap(), "proxied");
    assert!(execution.body.next().await.is_none());
    let captured = captured.await.unwrap();
    assert!(captured.headers.starts_with("POST http://does-not-resolve.invalid/v1/responses "));
    assert!(captured.headers.to_ascii_lowercase().contains("user-agent: rally-transport-test"));
    assert_eq!(captured.body, p.body.as_bytes());
    task.await.unwrap();
}

#[tokio::test]
async fn bun_verifies_tls_and_honors_extra_ca_without_global_env_mutation() {
    use std::sync::Arc;
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let pem = cert.cert.pem();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key.into())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://localhost:{}/v1/responses", listener.local_addr().unwrap().port());
    let task = tokio::spawn(async move {
        // First handshake is deliberately untrusted; second trusts the per-child extra CA.
        for _ in 0..2 {
            let (socket, _) = listener.accept().await.unwrap();
            let Ok(mut socket) = acceptor.accept(socket).await else { continue };
            let mut header = Vec::new();
            loop {
                let mut byte = [0];
                if socket.read_exact(&mut byte).await.is_err() {
                    return;
                }
                header.push(byte[0]);
                if header.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&header);
            let n: usize = text
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
                .unwrap_or(0);
            let mut body = vec![0; n];
            socket.read_exact(&mut body).await.unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nOK").await.unwrap();
            let _ = socket.shutdown().await;
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let ca = temp.path().join("extra.pem");
    tokio::fs::write(&ca, pem).await.unwrap();
    let runtime = runtime().await;
    let p = prepared(&url);
    let mut untrusted = command(&runtime, HELPER);
    untrusted.env_remove("NODE_TLS_REJECT_UNAUTHORIZED").env_remove("NODE_EXTRA_CA_CERTS");
    assert!(tokio::time::timeout(Duration::from_secs(5), open_command(untrusted, input(&p, None).unwrap())).await.unwrap().is_err());
    let mut trusted = command(&runtime, HELPER);
    trusted.env_remove("NODE_TLS_REJECT_UNAUTHORIZED").env("NODE_EXTRA_CA_CERTS", ca);
    let mut execution =
        tokio::time::timeout(Duration::from_secs(5), open_command(trusted, input(&p, None).unwrap())).await.unwrap().unwrap();
    assert_eq!(execution.body.next().await.unwrap().unwrap(), "OK");
    assert!(execution.body.next().await.is_none());
    task.await.unwrap();
}

#[tokio::test]
async fn client_tls_is_explicitly_rejected_before_runtime_resolution() {
    let mut p = prepared("https://opencode.ai/v1/responses");
    p.tls = Some(crate::types::ClientTls { cert: "secret-cert".into(), key: "secret-key".into(), passphrase: None });
    let e = error(run(&p, None, limits(), None, async { panic!("must not resolve Bun for unsupported TLS") }, RUNTIME_SETUP_TIMEOUT, HELPER).await);
    assert!(e.message.contains("settings.tls"));
    assert!(!e.message.contains("secret"));
}

#[tokio::test]
async fn redirects_fail_explicitly_instead_of_leaking_credentials_to_another_host() {
    let (url, _, task) = server(307, "location: http://127.0.0.1:1/elsewhere\r\n", vec![], Duration::ZERO).await;
    let e = error(send(&prepared(&url), limits()).await);
    assert!(e.message.contains("does not follow redirects"));
    task.await.unwrap();
}

#[tokio::test]
async fn response_hook_and_error_body_are_bounded_by_total_and_chunk_timeouts() {
    let path = runtime().await;
    let p = prepared("http://127.0.0.1:1");
    let script = r#"
const h=Buffer.from(JSON.stringify({status:429,headers:{"retry-after":"1"}}));
const n=Buffer.alloc(4);n.writeUInt32BE(h.length+1);
process.stdout.write(Buffer.concat([n,Buffer.from("H"),h]));
setInterval(()=>{},1000);
"#;
    let e = error(run(&p, None, Timeouts { chunk: Some(Duration::from_millis(250)), ..limits() }, None, async { Ok(path) }, RUNTIME_SETUP_TIMEOUT, script).await);
    assert!(matches!(e.kind, crate::error::ErrorKind::Transport { ref code, .. } if code.as_deref() == Some("Timeout")));
}

#[cfg(target_os = "linux")]
async fn reaped(pid: &str) {
    let path = format!("/proc/{pid}");
    for _ in 0..100 {
        if !Path::new(&path).exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("Bun helper {pid} survived cancellation/drop");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_stream_reaps_process_and_cancellation_before_headers_does_too() {
    let path = runtime().await;
    let script = format!("{FAKE_HEADERS}\nsetInterval(()=>{{}},1000);");
    let p = prepared("http://127.0.0.1:1");
    let execution = run(&p, None, limits(), None, async { Ok(path.clone()) }, RUNTIME_SETUP_TIMEOUT, &script).await.unwrap();
    let pid = execution.http.headers["x-test-pid"].clone();
    drop(execution);
    reaped(&pid).await;

    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("pid");
    let script = format!(
        "require('node:fs').writeFileSync({},String(process.pid));setInterval(()=>{{}},1000);",
        serde_json::to_string(&file).unwrap()
    );
    let pid_file = file.clone();
    let task = tokio::spawn(async move { run(&p, None, limits(), None, async { Ok(path) }, RUNTIME_SETUP_TIMEOUT, &script).await });
    for _ in 0..100 {
        if file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let pid = tokio::fs::read_to_string(pid_file).await.unwrap();
    task.abort();
    let _ = task.await;
    reaped(&pid).await;
}
