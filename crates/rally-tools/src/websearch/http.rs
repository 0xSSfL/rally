//! Shared HTTP helpers: `tool/http-body.ts` (`collectBoundedResponseBody`) and
//! `plugin/websearch/mcp.ts` (single JSON-RPC `tools/call` POST, JSON or SSE response).

use super::{ProviderError, ProviderErrorKind};
use futures::StreamExt;
use serde_json::{Value, json};
use std::time::Duration;

/// MCP response cap (`WebSearchMcp.MAX_RESPONSE_BYTES`).
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(25);

pub(crate) fn transport_error(method: &str, url: &str, error: &reqwest::Error) -> ProviderError {
    let message = format!("Transport: {error} ({method} {url})");
    if error.is_timeout() {
        ProviderError::with_kind(ProviderErrorKind::Timeout, message)
    } else {
        ProviderError::transport(message)
    }
}

/// Fail on non-2xx (`HttpClient.filterStatusOk`).
pub(crate) fn check_status(response: &reqwest::Response, method: &str, url: &str) -> Result<(), ProviderError> {
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    Err(ProviderError::status(status, method, url, retry_after))
}

/// `collectBoundedResponseBody`: declared Content-Length over the cap fails early, streamed
/// overflow fails while reading.
pub(crate) async fn collect_bounded(
    response: reqwest::Response,
    maximum: usize,
    too_large: impl Fn() -> ProviderError,
    method: &str,
    url: &str,
) -> Result<Vec<u8>, ProviderError> {
    let declared = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|size| size > maximum as u64) {
        return Err(too_large());
    }
    let mut body = Vec::with_capacity(maximum.min(declared.map(|d| d as usize).filter(|d| *d > 0).unwrap_or(64 * 1024)));
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| transport_error(method, url, &e))?;
        if chunk.is_empty() {
            continue;
        }
        if body.len() + chunk.len() > maximum {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// `WebSearchMcp.parseResponse`: the body is a JSON-RPC response either directly or in an SSE
/// `data: ` line. A payload that does not start with `{` is skipped; one that does must decode
/// to `{result}` (validated by `decode`) or the call fails. `Ok(None)` when nothing matched.
pub fn parse_response<T, E>(body: &str, decode: impl Fn(&Value) -> Result<T, E>) -> Result<Option<T>, ProviderError>
where
    E: Into<ProviderError>,
{
    let parse = |payload: &str| -> Result<Option<T>, ProviderError> {
        let trimmed = payload.trim();
        if !trimmed.starts_with('{') {
            return Ok(None);
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|e| ProviderError::decode(format!("SyntaxError: {e}")))?;
        let Some(object) = value.as_object() else {
            return Err(ProviderError::decode("Expected object"));
        };
        let Some(result) = object.get("result") else {
            if let Some(error) = object.get("error") {
                return Err(jsonrpc_error(error));
            }
            return Err(ProviderError::decode("[\"result\"]\n  Missing key"));
        };
        decode(result).map(Some).map_err(Into::into)
    };
    let trimmed = body.trim();
    if !trimmed.is_empty()
        && let Some(direct) = parse(trimmed)?
    {
        return Ok(Some(direct));
    }
    for line in body.split('\n') {
        let Some(data) = line.strip_prefix("data: ") else { continue };
        if let Some(found) = parse(data)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// A top-level JSON-RPC `error` is a structured protocol failure, not a missing-result decode
/// miss. The numeric code is preserved; the server's free-form message is not echoed.
fn jsonrpc_error(error: &Value) -> ProviderError {
    match error.get("code").and_then(Value::as_i64) {
        Some(code) => ProviderError::protocol(format!("JSON-RPC error {code}: provider failure")),
        None => ProviderError::protocol("JSON-RPC error: provider failure"),
    }
}

/// `WebSearchMcp.call`.
pub(crate) async fn mcp_call<T, E>(
    client: &reqwest::Client,
    url: &str,
    tool: &str,
    arguments: Value,
    headers: &[(&str, String)],
    decode: impl Fn(&Value) -> Result<T, E>,
) -> Result<Option<T>, ProviderError>
where
    E: Into<ProviderError>,
{
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let mut request = client
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    for (k, v) in rally_util::trace::headers() {
        request = request.header(k, v);
    }
    let request = request.body(serde_json::to_vec(&body).unwrap_or_default());
    let run = async {
        let response = request.send().await.map_err(|e| transport_error("POST", url, &e))?;
        check_status(&response, "POST", url)?;
        let bytes = collect_bounded(
            response,
            MAX_RESPONSE_BYTES,
            || ProviderError::new(format!("{tool} response exceeded {MAX_RESPONSE_BYTES} bytes")),
            "POST",
            url,
        )
        .await?;
        parse_response(&String::from_utf8_lossy(&bytes), decode)
    };
    match tokio::time::timeout(TIMEOUT, run).await {
        Ok(result) => result,
        Err(_) => Err(ProviderError::with_kind(ProviderErrorKind::Timeout, format!("{tool} request timed out"))),
    }
}

/// Reject an MCP tool result flagged `isError: true` before any text decoding.
pub(crate) fn check_mcp_error(result: &Value) -> Result<(), ProviderError> {
    match result.get("isError") {
        None | Some(Value::Bool(false)) => Ok(()),
        Some(Value::Bool(true)) => Err(mcp_tool_error(result)),
        Some(_) => Err(ProviderError::decode("[\"isError\"]\n  Expected boolean")),
    }
}

/// Flatten an MCP text decoder: the outer option means “a result payload was found”,
/// the inner one “non-empty text was found”. Both absences are explicit errors.
pub(crate) fn require_text(text: Option<Option<String>>, provider: &str) -> Result<String, ProviderError> {
    match text {
        Some(Some(text)) => Ok(text),
        Some(None) => Err(ProviderError::decode(format!("{provider} search returned no text content"))),
        None => Err(ProviderError::protocol(format!("{provider} search returned no result content"))),
    }
}

/// Validate `{content: Array<{type:"text", text: string}>}` and return the first non-empty text.
/// An MCP `isError: true` result is a typed provider failure, never an empty search.
pub(crate) fn first_text_content(
    result: &Value,
    extra: impl Fn(&serde_json::Map<String, Value>) -> Result<(), String>,
) -> Result<Option<String>, ProviderError> {
    check_mcp_error(result)?;
    let content =
        result.get("content").and_then(Value::as_array).ok_or_else(|| ProviderError::decode("[\"content\"]\n  Expected array"))?;
    for item in content {
        let object = item.as_object().ok_or_else(|| ProviderError::decode("Expected object"))?;
        if object.get("type").and_then(Value::as_str) != Some("text") {
            return Err(ProviderError::decode("[\"type\"]\n  Expected \"text\""));
        }
        if !object.get("text").is_some_and(Value::is_string) {
            return Err(ProviderError::decode("[\"text\"]\n  Expected string"));
        }
        extra(object).map_err(|e| ProviderError::decode(e))?;
    }
    // Prefer the first non-empty text (upstream behavior), but keep a present-but-empty
    // text as `Some("")` so a provider can tell it from a stream with no result at all.
    let texts: Vec<&str> = content.iter().filter_map(|item| item.get("text").and_then(Value::as_str)).collect();
    Ok(texts.iter().find(|text| !text.is_empty()).or_else(|| texts.first()).map(|text| text.to_string()))
}

fn mcp_tool_error(result: &Value) -> ProviderError {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|content| content.iter().filter_map(|item| item.get("text").and_then(Value::as_str)).find(|text| !text.trim().is_empty()));
    let Some(text) = text else {
        return ProviderError::with_kind(ProviderErrorKind::Tool, "MCP tool error without text content");
    };
    let kind = classify_tool_message(text);
    // Classify from the raw bounded text, but never echo it: a provider diagnostic can carry
    // a credential in a shape no redaction regex recognizes.
    ProviderError::with_kind(kind, format!("MCP tool error: {}", failure_summary(kind)))
}

/// Category-only description of a provider failure. It never interpolates
/// provider-supplied text, so an unrecognized credential cannot leak through it.
pub(crate) fn failure_summary(kind: ProviderErrorKind) -> &'static str {
    match kind {
        ProviderErrorKind::Authentication => "authentication required or rejected",
        ProviderErrorKind::AnonymousUnavailable => "anonymous access unavailable",
        ProviderErrorKind::RateLimited => "rate limited",
        ProviderErrorKind::QuotaExceeded => "quota exceeded",
        ProviderErrorKind::Transport => "transport failure",
        ProviderErrorKind::Timeout => "request timed out",
        ProviderErrorKind::Decode => "invalid provider response",
        ProviderErrorKind::Protocol => "provider protocol failure",
        ProviderErrorKind::Tool => "unrecognized provider failure",
        ProviderErrorKind::Admission => "research admission denied",
        ProviderErrorKind::Unknown => "provider failure",
    }
}

/// Best-effort classification of an MCP tool error message. Only reliable cues are used;
/// an unrecognized message stays a generic tool failure rather than becoming "authentication".
pub(crate) fn classify_tool_message(message: &str) -> ProviderErrorKind {
    let lower = message.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    if has("anonymous") && (has("unavailable") || has("access")) {
        ProviderErrorKind::AnonymousUnavailable
    } else if has("rate limit") || has("too many requests") || has("429") {
        ProviderErrorKind::RateLimited
    } else if has("quota") || has("credit") || has("insufficient balance") || has("payment") || has("402") {
        ProviderErrorKind::QuotaExceeded
    } else if has("unauthorized") || has("authentication") || has("invalid api key") || has("api key") || has("401") || has("403") {
        ProviderErrorKind::Authentication
    } else {
        ProviderErrorKind::Tool
    }
}

/// `NullOr(String).pipe(optional)` field: absent/null → None, string → Some, else error.
pub(crate) fn optional_string(object: &serde_json::Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("[\"{key}\"]\n  Expected string | null")),
    }
}

pub(crate) fn required_string(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, String> {
    match object.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(format!("[\"{key}\"]\n  Expected string")),
        None => Err(format!("[\"{key}\"]\n  Missing key")),
    }
}
