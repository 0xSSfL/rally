//! OpenAI-compatible API backend: chat completions with SSE streaming.

use std::io::{BufRead, BufReader};
use std::sync::mpsc::Sender;

use crate::models::*;

/// The API key for an API provider (from the environment), if set.
pub fn api_key(provider: &Provider) -> Option<String> {
    let api = provider.api.as_ref()?;
    std::env::var(&api.api_key_env).ok().filter(|v| !v.is_empty())
}

/// Send messages through an OpenAI-compatible endpoint, streaming tokens via `tx`.
pub fn stream_chat(provider: &Provider, messages: &[ApiMsg], tx: &Sender<ApiChunk>) -> Result<(), String> {
    let api = provider
        .api
        .as_ref()
        .ok_or_else(|| format!("provider {} is not an API provider", provider.id))?;
    let key = match api_key(provider) {
        Some(k) => k,
        None => {
            let m = format!("environment variable {} is not set", api.api_key_env);
            let _ = tx.send(ApiChunk::Failed(m.clone()));
            return Err(m);
        }
    };

    let url = format!("{}/chat/completions", api.base_url.trim_end_matches('/'));
    let body = serde_json::json!({
        "model": api.model,
        "stream": true,
        "messages": messages.iter().map(|m| match m {
            ApiMsg::User(t) => serde_json::json!({"role": "user", "content": t}),
            ApiMsg::Assistant(t) => serde_json::json!({"role": "assistant", "content": t}),
        }).collect::<Vec<_>>(),
    });

    let body_str = serde_json::to_string(&body).map_err(|e| e.to_string())?;
    let mut req = ureq::post(&url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json");
    for (k, v) in &api.extra_headers {
        req = req.header(k, v);
    }

    let resp = match req.send(body_str) {
        Ok(r) => r,
        Err(e) => {
            let m = e.to_string();
            let _ = tx.send(ApiChunk::Failed(m.clone()));
            return Err(m);
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let text = resp.into_body().read_to_string().unwrap_or_default();
        let m = format!("HTTP {}: {}", status, text);
        let _ = tx.send(ApiChunk::Failed(m.clone()));
        return Err(m);
    }

    let mut reader = BufReader::new(resp.into_body().into_reader());
    let mut line = String::new();
    let mut any_event = false;
    let mut fallback = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(|c| c == '\r' || c == '\n');
                let Some(data) = trimmed.strip_prefix("data:") else {
                    fallback.push_str(trimmed);
                    fallback.push('\n');
                    continue;
                };
                let data = data.trim();
                if data.is_empty() {
                    continue;
                }
                any_event = true;
                if data == "[DONE]" {
                    break;
                }
                if let Some(tok) = parse_sse_token(data) {
                    if tx.send(ApiChunk::Token(tok)).is_err() {
                        return Ok(());
                    }
                } else if let Some(err) = parse_sse_error(data) {
                    let _ = tx.send(ApiChunk::Failed(err.clone()));
                    return Err(err);
                }
            }
            Err(e) => {
                let m = e.to_string();
                let _ = tx.send(ApiChunk::Failed(m.clone()));
                return Err(m);
            }
        }
    }
    if !any_event {
        // Non-SSE fallback: some servers ignore `stream` and return a plain
        // chat-completion JSON object.
        if let Some(tok) = parse_chat_message(&fallback) {
            let _ = tx.send(ApiChunk::Token(tok));
        }
    }
    let _ = tx.send(ApiChunk::Done);
    Ok(())
}

/// Extract a streamed content delta from an SSE `data:` payload.
pub fn parse_sse_token(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let choices = v.get("choices")?.as_array()?;
    let first = choices.first()?;
    if let Some(t) = first.get("delta").and_then(|d| d.get("content")).and_then(|c| c.as_str()) {
        return Some(t.to_string());
    }
    first
        .get("message")
        .and_then(|d| d.get("content"))
        .and_then(|c| c.as_str())
        .map(str::to_string)
}

/// Extract `error.message` from an SSE `data:` payload.
pub fn parse_sse_error(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let err = v.get("error")?;
    Some(
        err.get("message")
            .and_then(|m| m.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| err.to_string()),
    )
}

/// Extract the message content from a plain (non-streaming) completion JSON.
pub fn parse_chat_message(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_delta_tokens() {
        let data = r#"{"choices":[{"delta":{"role":"assistant","content":"Hello"}}]}"#;
        assert_eq!(parse_sse_token(data).as_deref(), Some("Hello"));
        let data = r#"{"choices":[{"delta":{"content":" world"}}]}"#;
        assert_eq!(parse_sse_token(data).as_deref(), Some(" world"));
        assert_eq!(parse_sse_token("[DONE]"), None);
        assert_eq!(parse_sse_token("not json"), None);
    }

    #[test]
    fn parses_sse_errors() {
        let data = r#"{"error":{"message":"invalid api key","type":"auth"}}"#;
        assert_eq!(parse_sse_error(data).as_deref(), Some("invalid api key"));
        assert_eq!(parse_sse_error("{}"), None);
    }

    #[test]
    fn parses_plain_chat_message() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"Hi there"}}]}"#;
        assert_eq!(parse_chat_message(body).as_deref(), Some("Hi there"));
        assert_eq!(parse_chat_message("{}"), None);
    }
}
