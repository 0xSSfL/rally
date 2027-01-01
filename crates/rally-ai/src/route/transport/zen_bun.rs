//! Bun networking for native hosted Zen models: the free tier by default, the rest when forced.
//! Compilation and SSE parsing remain Rust.
//!
//! This is unofficial compatibility support, not a quota or client-eligibility bypass.

use super::{Headers, HttpExecution, HttpHook, PreparedRequest, Timeouts, WireRequest, WireResponse, compress_body};
use crate::error::{AIError, HttpContext, TransportOperation, http_failure, http_status_message};
use base64::Engine;
use bytes::Bytes;
use futures::StreamExt;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdout, Command};
use tokio::time::Instant;

const HELPER: &str = include_str!("zen_bun.js");
const MAX_BODY: usize = 64 * 1024 * 1024;
const MAX_FRAME: usize = 1024 * 1024 + 1;
const MAX_BUFFERED: usize = 16 * 1024 * 1024;
/// How long preparing the runtime may take. Deliberately independent of the request's own
/// deadlines: a cold install must not consume the request's header or total budget.
const RUNTIME_SETUP_TIMEOUT: Duration = Duration::from_secs(600);
/// Anonymous free-tier exchange caps. The general defaults (300s header, 900s chunk) let a
/// gateway that holds a refused free request stall a turn silently for minutes before any
/// error surfaces; a legitimate free refusal answers in well under a second and streaming
/// headers arrive with the first token, so 15s/120s is generous headroom, not a tight bound.
const ANON_HEADER_CAP: Duration = Duration::from_secs(15);
const ANON_CHUNK_CAP: Duration = Duration::from_secs(120);

/// Clamp exchange timeouts for an anonymous (no-account) Zen request. An explicitly shorter
/// configured timeout is kept; a disabled or longer one is capped so a stall always errors.
fn clamp_anonymous(timeouts: Timeouts) -> Timeouts {
    Timeouts {
        header: Some(timeouts.header.map_or(ANON_HEADER_CAP, |h| h.min(ANON_HEADER_CAP))),
        chunk: Some(timeouts.chunk.map_or(ANON_CHUNK_CAP, |c| c.min(ANON_CHUNK_CAP))),
        total: timeouts.total,
    }
}

/// Whether a request goes over Bun: the free tier by default, and the whole Zen surface when forced.
///
/// The official gateways' free models are only served to a client whose transport they accept, and
/// rally's Rust client is refused. Anonymous free-tier requests are therefore routed over Bun with
/// no configuration. A request that carries a real credential stays on Rust exactly as before; Bun is
/// never needed there and its cost (a separate runtime) buys nothing.
///
/// `flag` is `RALLY_ZEN_BUN_TRANSPORT`, and still wins in both directions: `0`/`false` forces Rust
/// everywhere (the opt-out), `1`/`true` forces Bun for every eligible host, authenticated or not.
///
/// `headers` are the headers the request will actually send, with lowercased keys. This is unofficial
/// compatibility support, not a quota or client-eligibility bypass.
pub fn selected(provider: Option<&str>, url: &str, flag: Option<&str>, headers: &Headers) -> bool {
    if !matches!(provider, Some("opencode" | "opencode-go")) {
        return false;
    }
    let Ok(url) = url::Url::parse(url) else { return false };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.host_str().is_some_and(|host| host == "opencode.ai" || host.ends_with(".opencode.ai"))
    {
        return false;
    }
    match flag.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("true") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("false") => false,
        _ => anonymous(headers),
    }
}

/// The free tier's placeholder credential: the request carries no account.
fn anonymous(headers: &Headers) -> bool {
    headers
        .get("authorization")
        .map(|v| v.trim().eq_ignore_ascii_case("bearer public"))
        .unwrap_or(true)
}

fn failure(url: &str, operation: TransportOperation, message: &str) -> AIError {
    AIError::transport(operation, message, Some("ZenBunTransport"), Some(url))
}

fn timeout(url: &str) -> AIError {
    AIError::transport(TransportOperation::Request, "Bun HTTP transport timed out", Some("Timeout"), Some(url))
}

#[derive(Serialize)]
struct Input {
    url: String,
    method: String,
    headers: IndexMap<String, String>,
    body: Option<String>,
    proxy: Option<String>,
}

fn input(prepared: &PreparedRequest, hooked: Option<&WireRequest>) -> Result<Input, AIError> {
    let url = hooked.map(|w| w.url.as_str()).unwrap_or(&prepared.url);
    // Fail closed rather than silently discard a client certificate or passphrase.
    if prepared.tls.is_some() {
        return Err(failure(
            url,
            TransportOperation::Request,
            "Bun Zen transport does not support settings.tls client certificates; disable RALLY_ZEN_BUN_TRANSPORT for this request",
        ));
    }
    let method = hooked.map(|w| w.method.clone()).unwrap_or_else(|| prepared.method.clone());
    let body = match hooked {
        Some(w) => w.body.as_deref(),
        None => Some(prepared.body.as_str()),
    };
    let body = body.filter(|_| !matches!(method.as_str(), "GET" | "HEAD"));
    if body.is_some_and(|b| b.len() > MAX_BODY) {
        return Err(failure(url, TransportOperation::Request, "Bun HTTP request exceeds the 64 MiB limit"));
    }
    let mut headers: IndexMap<String, String> = hooked
        .map(|w| &w.headers)
        .unwrap_or(&prepared.headers)
        .iter()
        .filter(|(k, _)| !matches!(k.to_ascii_lowercase().as_str(), "content-length" | "b3" | "traceparent"))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    let body = body.map(|body| match compress_body(body, prepared.encoding) {
        Some((encoding, bytes)) => {
            headers.insert("content-encoding".into(), encoding.into());
            bytes
        }
        None => body.as_bytes().to_vec(),
    });
    headers.extend(rally_util::trace::headers().into_iter().map(|(k, v)| (k.into(), v)));
    let proxy = proxy(url, &rally_util::proxy::process_env)?;
    Ok(Input { url: url.into(), method, headers, body: body.map(|b| base64::engine::general_purpose::STANDARD.encode(b)), proxy })
}

fn proxy(url: &str, env: rally_util::proxy::Env<'_>) -> Result<Option<String>, AIError> {
    let parsed = url::Url::parse(url).map_err(|_| failure(url, TransportOperation::Request, "Invalid Bun HTTP URL"))?;
    let proxy = rally_util::proxy::fetch_proxy(env, &parsed);
    if proxy.as_ref().is_some_and(|p| !matches!(p.scheme(), "http" | "https")) {
        return Err(failure(
            url,
            TransportOperation::Request,
            "Bun Zen transport supports only HTTP/HTTPS proxies; disable RALLY_ZEN_BUN_TRANSPORT for other proxy schemes",
        ));
    }
    Ok(proxy.map(|p| p.into()))
}

/// Own the subprocess across header acquisition and streaming. Dropping any awaiting future or stream
/// kills it and schedules an explicit wait, including cancellation before the first response byte.
struct Process(Option<Child>);

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.start_kill();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let _ = child.wait().await;
                });
            }
            // kill_on_drop also covers shutdown without a running Tokio runtime.
        }
    }
}

struct Reader {
    process: Process,
    stdout: ChildStdout,
    url: String,
}

impl Reader {
    async fn frame(&mut self) -> Result<(u8, Vec<u8>), AIError> {
        let bad = || {
            failure(
                &self.url,
                TransportOperation::Read,
                "Bun HTTP helper ended early or sent malformed output; check RALLY_BUN_PATH points to Bun 1.4.4",
            )
        };
        let size = self.stdout.read_u32().await.map_err(|_| bad())? as usize;
        if !(1..=MAX_FRAME).contains(&size) {
            return Err(bad());
        }
        let mut bytes = vec![0; size];
        self.stdout.read_exact(&mut bytes).await.map_err(|_| bad())?;
        let tag = bytes.remove(0);
        Ok((tag, bytes))
    }

    async fn finish(&mut self) -> Result<(), AIError> {
        let child =
            self.process.0.as_mut().ok_or_else(|| failure(&self.url, TransportOperation::Read, "Bun HTTP helper is not running"))?;
        // Keep the owning guard armed while waiting, including cancellation during this wait.
        let status = child.wait().await.map_err(|_| failure(&self.url, TransportOperation::Read, "Cannot reap Bun HTTP helper"))?;
        self.process.0.take();
        if !status.success() {
            return Err(failure(&self.url, TransportOperation::Read, "Bun HTTP helper exited unsuccessfully; check RALLY_BUN_PATH"));
        }
        if self.stdout.read_u8().await.is_ok() {
            return Err(failure(&self.url, TransportOperation::Read, "Bun HTTP helper sent trailing output"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    status: u16,
    headers: IndexMap<String, String>,
}

async fn open(path: &Path, script: &str, input: Input) -> Result<HttpExecution, AIError> {
    open_command(command(path, script), input).await
}

fn command(path: &Path, script: &str) -> Command {
    let mut command = Command::new(path);
    command.args(["--use-system-ca", "-e", script]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    // Proxy selection is made with rally's shared rules and sent explicitly; do not let the child
    // independently choose another proxy. Certificate trust variables are intentionally inherited.
    for key in [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "all_proxy",
        "ALL_PROXY",
        "no_proxy",
        "NO_PROXY",
        "BUN_OPTIONS",
        "NODE_OPTIONS",
    ] {
        command.env_remove(key);
    }
    command
}

async fn open_command(mut command: Command, input: Input) -> Result<HttpExecution, AIError> {
    let url = input.url.clone();
    let data = serde_json::to_vec(&input).map_err(|_| failure(&url, TransportOperation::Request, "Cannot encode Bun HTTP request"))?;
    let child = command.spawn().map_err(|_| {
        failure(
            &url,
            TransportOperation::Request,
            "Cannot start Bun HTTP helper; set RALLY_BUN_PATH to a working Bun 1.4.4 executable or disable RALLY_ZEN_BUN_TRANSPORT",
        )
    })?;
    let mut process = Process(Some(child));
    let child = process.0.as_mut().ok_or_else(|| failure(&url, TransportOperation::Request, "Cannot start Bun HTTP helper"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| failure(&url, TransportOperation::Request, "Cannot open Bun HTTP stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| failure(&url, TransportOperation::Request, "Cannot open Bun HTTP stdout"))?;
    stdin
        .write_all(&data)
        .await
        .map_err(|_| failure(&url, TransportOperation::Request, "Bun HTTP helper rejected its input; check RALLY_BUN_PATH"))?;
    stdin.shutdown().await.map_err(|_| failure(&url, TransportOperation::Request, "Cannot close Bun HTTP input"))?;
    drop(stdin);
    let mut reader = Reader { process, stdout, url: url.clone() };
    let (tag, bytes) = reader.frame().await?;
    if tag != b'H' {
        return Err(failure(
            &url,
            TransportOperation::Request,
            "Bun HTTP helper failed before response headers; check runtime, connection, proxy and certificate trust",
        ));
    }
    let response: Response =
        serde_json::from_slice(&bytes).map_err(|_| failure(&url, TransportOperation::Read, "Malformed Bun HTTP response headers"))?;
    if !(100..=599).contains(&response.status) {
        return Err(failure(&url, TransportOperation::Read, "Invalid Bun HTTP response status"));
    }
    let http = HttpContext {
        url: url.clone(),
        status: response.status,
        headers: response.headers.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect(),
    };
    let context = http.clone();
    let body = async_stream::try_stream! {
        loop {
            let (tag, bytes) = reader.frame().await.map_err(|e| e.with_http(Some(context.clone())))?;
            match tag {
                b'D' if bytes.len() <= 65536 => yield Bytes::from(bytes),
                b'E' if bytes.is_empty() => {
                    reader.finish().await.map_err(|e| e.with_http(Some(context.clone())))?;
                    break;
                }
                _ => Err(failure(&url, TransportOperation::Read, "Bun HTTP helper failed or sent an invalid stream frame").with_http(Some(context.clone())))?,
            }
        }
    };
    Ok(HttpExecution { http, body: body.boxed() })
}

/// Start the selected helper. Its runtime resolver is never reached by the default Rust path.
pub(super) async fn execute(
    prepared: &PreparedRequest,
    hooked: Option<&WireRequest>,
    timeouts: Timeouts,
    hook: Option<&dyn HttpHook>,
) -> Result<HttpExecution, AIError> {
    let url = hooked.map(|w| w.url.as_str()).unwrap_or(&prepared.url);
    let runtime = async {
        let global = rally_util::Global::resolve();
        rally_util::bun::BunResolver::new(global.bin).resolve().await.map_err(|_| {
            failure(
                url,
                TransportOperation::Request,
                "Cannot resolve rally's pinned Bun runtime; set RALLY_BUN_PATH or check the rally cache/download configuration",
            )
        })
    };
    run(prepared, hooked, timeouts, hook, runtime, RUNTIME_SETUP_TIMEOUT, HELPER).await
}

async fn run(
    prepared: &PreparedRequest,
    hooked: Option<&WireRequest>,
    timeouts: Timeouts,
    hook: Option<&dyn HttpHook>,
    runtime: impl std::future::Future<Output = Result<PathBuf, AIError>>,
    setup_timeout: Duration,
    script: &str,
) -> Result<HttpExecution, AIError> {
    let input = input(prepared, hooked)?;
    let url = input.url.clone();
    // The clamp keys on the credential actually sent, so a forced-Bun authenticated request
    // keeps the caller's timeouts and only the anonymous free tier is capped.
    let timeouts = if anonymous(&input.headers) { clamp_anonymous(timeouts) } else { timeouts };
    // Provisioning the runtime is not part of the HTTP exchange. A cold install downloads and
    // extracts a large executable, so resolving it inside the header or total deadline would spend
    // the request's budget on setup instead of on the exchange.
    let path = tokio::time::timeout(setup_timeout, runtime)
        .await
        .map_err(|_| {
            failure(
                &url,
                TransportOperation::Request,
                "Timed out preparing Bun runtime; set RALLY_BUN_PATH to a ready Bun executable",
            )
        })??;
    // The exchange starts here: the deadlines below bound the HTTP exchange alone.
    let started = Instant::now();
    let header = match (timeouts.header, timeouts.total) {
        (Some(h), Some(t)) => Some(h.min(t)),
        (h, t) => h.or(t),
    };
    let execution = match header {
        Some(limit) => tokio::time::timeout(limit, open(&path, script, input)).await.map_err(|_| timeout(&url))??,
        None => open(&path, script, input).await?,
    };
    let finish = finish_execution(execution, hooked, timeouts, started, hook);
    match timeouts.total {
        Some(limit) => tokio::time::timeout_at(started + limit, finish).await.map_err(|_| timeout(&url))?,
        None => finish.await,
    }
}

async fn finish_execution(
    execution: HttpExecution,
    hooked: Option<&WireRequest>,
    timeouts: Timeouts,
    started: Instant,
    hook: Option<&dyn HttpHook>,
) -> Result<HttpExecution, AIError> {
    let http = execution.http.clone();
    // Enforce chunk/total bounds here as well as in Client, since non-2xx and response hooks
    // consume the body before Client gets its stream.
    let mut execution = HttpExecution {
        http: http.clone(),
        body: crate::client::body_stream(execution, timeouts, started, tokio_util::sync::CancellationToken::new()),
    };
    let observes = hook.is_some_and(|h| h.wants_response()) && hooked.is_some();
    if !observes && http.status < 400 && !(300..400).contains(&http.status) {
        return Ok(execution);
    }
    let mut bytes = Vec::new();
    while let Some(part) = execution.body.next().await {
        let part = part?;
        if bytes.len().saturating_add(part.len()) > MAX_BUFFERED {
            return Err(
                failure(&http.url, TransportOperation::Read, "Bun HTTP buffered response exceeds the 16 MiB limit").with_http(Some(http))
            );
        }
        bytes.extend_from_slice(&part);
    }
    let mut wire = WireResponse {
        status: http.status,
        status_text: String::new(),
        headers: http.headers.clone(),
        body: if [204, 205, 304].contains(&http.status) { None } else { Some(String::from_utf8_lossy(&bytes).into_owned()) },
    };
    if let (Some(hook), Some(sent)) = (hook.filter(|_| observes), hooked) {
        wire = hook
            .response(sent, wire)
            .await
            .map_err(|_| failure(&http.url, TransportOperation::Request, "Bun HTTP response hook failed"))?;
    }
    let headers = wire.headers.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    let http = HttpContext { status: wire.status, headers, ..http };
    if wire.status >= 400 {
        return Err(http_failure(
            http_status_message(wire.status, wire.body.as_deref()),
            Some(&http.url),
            Some(wire.status),
            &http.headers,
            wire.body,
        ));
    }
    if (300..400).contains(&wire.status) && http.headers.contains_key("location") {
        return Err(failure(
            &http.url,
            TransportOperation::Request,
            "Bun Zen transport does not follow redirects; use a direct official endpoint or disable RALLY_ZEN_BUN_TRANSPORT",
        )
        .with_http(Some(http)));
    }
    Ok(HttpExecution { http, body: futures::stream::iter(wire.body.map(|b| Ok(Bytes::from(b)))).boxed() })
}

#[cfg(test)]
mod tests;
