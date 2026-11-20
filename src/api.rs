//! OpenAI-compatible API backend: chat completions with SSE streaming.

use std::io::{BufRead, BufReader, Read, Write};

use anyhow::Result;

use crate::models::*;

/// The API key for an API provider (from the environment), if set.
pub fn api_key(provider: &Provider) -> Option<String> {
    let api = provider.api.as_ref()?;
    std::env::var(&api.api_key_env).ok().filter(|v| !v.is_empty())
}

/// Send messages through an OpenAI-compatible endpoint, streaming chunks to `emit`.
pub fn stream_chat(
    provider: &Provider,
    messages: Vec<ApiMsg>,
    mut emit: impl FnMut(ApiChunk) + Send + 'static,
) -> Result<(), String> {
    let api = provider
        .api
        .as_ref()
        .ok_or_else(|| format!("provider {} is not an API provider", provider.id))?;
    let key = match api_key(provider) {
        Some(k) => k,
        None => {
            let m = format!("environment variable {} is not set", api.api_key_env);
            emit(ApiChunk::Failed(m.clone()));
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
            emit(ApiChunk::Failed(m.clone()));
            return Err(m);
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let text = resp.into_body().read_to_string().unwrap_or_default();
        let m = format!("HTTP {}: {}", status, text);
        emit(ApiChunk::Failed(m.clone()));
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
                    emit(ApiChunk::Token(tok));
                } else if let Some(err) = parse_sse_error(data) {
                    emit(ApiChunk::Failed(err.clone()));
                    return Err(err);
                }
            }
            Err(e) => {
                let m = e.to_string();
                emit(ApiChunk::Failed(m.clone()));
                return Err(m);
            }
        }
    }
    if !any_event {
        // Non-SSE fallback: some servers ignore `stream` and return a plain
        // chat-completion JSON object.
        if let Some(tok) = parse_chat_message(&fallback) {
            emit(ApiChunk::Token(tok));
        }
    }
    emit(ApiChunk::Done);
    Ok(())
}

/// The relay used on remote machines: `rally api-relay --base-url <url>
/// --model <model> --key-env <VAR>`.
///
/// Reads one message per line from stdin, runs the chat on this machine
/// (the HTTP call happens here), and prints streamed tokens to stdout.
pub fn run_api_relay(base_url: String, model: String, key_env: String) -> Result<()> {
    let provider = Provider {
        id: "api-relay".to_string(),
        name: "API Relay".to_string(),
        kind: ProviderKind::Api,
        command: None,
        env: Vec::new(),
        api: Some(ApiConfig {
            base_url,
            model,
            api_key_env: key_env,
            extra_headers: Vec::new(),
        }),
    };
    let name = provider.api.as_ref().map(|a| a.api_key_env.clone()).unwrap_or_default();
    if api_key(&provider).is_none() {
        println!("error: environment variable {name} is not set on this machine");
        return Ok(());
    }
    let mut stdin = std::io::stdin();
    loop {
        // Read one message: bytes until '\n' or '\r' or EOF.
        let mut line = String::new();
        let mut ch = [0u8; 1];
        let mut got_any = false;
        loop {
            match stdin.read(&mut ch) {
                Ok(0) => break,
                Ok(_) => {
                    got_any = true;
                    let c = ch[0] as char;
                    if c == '\n' || c == '\r' {
                        break;
                    }
                    line.push(c);
                }
                Err(_) => break,
            }
        }
        if !got_any {
            break; // EOF
        }
        let msg = line.trim();
        if msg.is_empty() {
            continue;
        }
        let messages = vec![ApiMsg::User(msg.to_string())];
        let _ = stream_chat(&provider, messages, |chunk| match chunk {
            ApiChunk::Token(t) => {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(t.as_bytes());
                let _ = out.flush();
            }
            ApiChunk::Done => {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out);
                let _ = out.flush();
            }
            ApiChunk::Failed(m) => {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "\nerror: {m}");
                let _ = out.flush();
            }
        });
    }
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
