//! A scripted local provider that speaks the OpenAI-compatible chat API.
//!
//! It exists so the framework can prove accounting and lifecycle behaviour
//! deterministically, with no network and no model. A script is an ordered list
//! of replies; every request is recorded (redacted, truncated) so a verifier can
//! check what rally actually sent.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::redact::redact;

/// Recorded request bodies are truncated to this many bytes.
const MAX_BODY: usize = 64 * 1024;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MockUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Text {
        text: String,
    },
    ToolCall {
        tool: String,
        arguments: Value,
    },
    HttpError {
        status: u16,
        #[serde(default)]
        message: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScriptedReply {
    #[serde(flatten)]
    pub reply: Reply,
    #[serde(default)]
    pub usage: Option<MockUsage>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MockScript {
    #[serde(default)]
    pub responses: Vec<ScriptedReply>,
}

impl MockScript {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading mock script {}", path.display()))?;
        let script: MockScript = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing mock script {}", path.display()))?;
        Ok(script)
    }
}

/// One request the mock saw. `body` is redacted and truncated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedRequest {
    pub index: usize,
    pub path: String,
    pub model: String,
    pub message_count: usize,
    /// `true` when the request consumed a scripted reply (i.e. it was a real
    /// agent request, not title or compaction generation).
    pub scripted: bool,
    /// `title` or `compaction` for auxiliary requests, `null` otherwise.
    pub aux: Option<String>,
    pub http_status: u16,
    pub body: String,
}

struct MockState {
    script: Vec<ScriptedReply>,
    cursor: usize,
    requests: Vec<RecordedRequest>,
    served: u64,
}

type Shared = Arc<Mutex<MockState>>;

pub struct MockServer {
    base_url: String,
    state: Shared,
    handle: tokio::task::JoinHandle<()>,
}

impl MockServer {
    pub async fn start(script: MockScript) -> anyhow::Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .context("binding the mock provider")?;
        let addr = listener.local_addr()?;
        let state: Shared = Arc::new(Mutex::new(MockState {
            script: script.responses,
            cursor: 0,
            requests: vec![],
            served: 0,
        }));
        let app = Router::new()
            .route("/v1/chat/completions", post(chat))
            .route("/v1/models", get(models))
            .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
            .with_state(state.clone());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            base_url: format!("http://{addr}/v1"),
            state,
            handle,
        })
    }

    /// `http://127.0.0.1:<port>/v1`, the value for `settings.baseURL`.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state.lock().expect("mock state").requests.clone()
    }

    pub fn write_log(&self, path: &Path) -> anyhow::Result<()> {
        let requests = self.requests();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for request in &requests {
            out.push_str(&serde_json::to_string(request)?);
            out.push('\n');
        }
        std::fs::write(path, out)?;
        Ok(())
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn models() -> Json<Value> {
    Json(
        json!({"object": "list", "data": [{"id": "mock-1", "object": "model", "owned_by": "rally-eval"}]}),
    )
}

async fn chat(State(state): State<Shared>, Json(body): Json<Value>) -> Response {
    let raw = body.to_string();
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let message_count = body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let is_title = raw.contains("Reply with only the title");
    let is_compaction = raw.contains("You MUST use this format for your response");
    let recorded_body = redact(&truncate(&raw, MAX_BODY));

    let (index, reply, usage) = {
        let mut st = state.lock().expect("mock state");
        let index = st.requests.len();
        if is_title || is_compaction {
            let aux = if is_title { "title" } else { "compaction" };
            st.requests.push(RecordedRequest {
                index,
                path: "/v1/chat/completions".into(),
                model,
                message_count,
                scripted: false,
                aux: Some(aux.to_string()),
                http_status: 200,
                body: recorded_body,
            });
            let reply = if is_title {
                Reply::Text {
                    text: "Eval session".into(),
                }
            } else {
                Reply::Text { text: "## Goal\nMock summary of the earlier conversation.\n\n## Next Steps\nContinue.".into() }
            };
            (index, reply, MockUsage::default())
        } else {
            let scripted = st.script.get(st.cursor).cloned();
            st.cursor += 1;
            let served = st.served;
            st.served += 1;
            let (reply, usage) = match scripted {
                Some(entry) => (entry.reply, entry.usage),
                None => (
                    Reply::HttpError {
                        status: 500,
                        message: "eval mock script exhausted".into(),
                    },
                    None,
                ),
            };
            let status = match &reply {
                Reply::HttpError { status, .. } => *status,
                _ => 200,
            };
            st.requests.push(RecordedRequest {
                index,
                path: "/v1/chat/completions".into(),
                model,
                message_count,
                scripted: true,
                aux: None,
                http_status: status,
                body: recorded_body,
            });
            let usage = usage.unwrap_or(MockUsage {
                prompt_tokens: 100 + 20 * served,
                completion_tokens: 10,
                cached_tokens: 0,
            });
            (index, reply, usage)
        }
    };
    match reply {
        Reply::Text { text } => {
            let chunks = text_chunks(&format!("eval-{index}"), &text, &usage);
            sse(&chunks)
        }
        Reply::ToolCall { tool, arguments } => {
            let chunks = tool_chunks(&format!("eval-{index}"), &tool, &arguments, &usage);
            sse(&chunks)
        }
        Reply::HttpError { status, message } => {
            let message = if message.is_empty() {
                "mock provider error".to_string()
            } else {
                message
            };
            Response::builder()
                .status(status)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"error": {"message": message, "type": "server_error"}}).to_string(),
                ))
                .unwrap()
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[truncated {} bytes]", &text[..end], text.len() - end)
}

fn usage_json(usage: &MockUsage) -> Value {
    json!({
        "prompt_tokens": usage.prompt_tokens,
        "completion_tokens": usage.completion_tokens,
        "total_tokens": usage.prompt_tokens + usage.completion_tokens,
        "prompt_tokens_details": {"cached_tokens": usage.cached_tokens},
    })
}

fn text_chunks(id: &str, text: &str, usage: &MockUsage) -> Vec<Value> {
    vec![
        json!({"id": id, "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}}]}),
        json!({"id": id, "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage_json(usage)}),
    ]
}

fn tool_chunks(id: &str, tool: &str, arguments: &Value, usage: &MockUsage) -> Vec<Value> {
    let args = arguments.to_string();
    vec![
        json!({"id": id, "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{"index": 0, "id": format!("call_{id}"), "type": "function", "function": {"name": tool, "arguments": ""}}]}}]}),
        json!({"id": id, "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": args}}]}}]}),
        json!({"id": id, "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": usage_json(usage)}),
    ]
}

fn sse(chunks: &[Value]) -> Response {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(body))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn script_parses_every_reply_kind() {
        let script: MockScript = serde_json::from_str(
            r#"{"responses":[
                {"type":"text","text":"hi"},
                {"type":"tool_call","tool":"read","arguments":{"path":"a"}},
                {"type":"http_error","status":500},
                {"type":"text","text":"again","usage":{"prompt_tokens":7,"completion_tokens":3}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(script.responses.len(), 4);
        assert!(matches!(script.responses[0].reply, Reply::Text { .. }));
        assert!(matches!(script.responses[1].reply, Reply::ToolCall { .. }));
        assert!(matches!(
            script.responses[2].reply,
            Reply::HttpError { status: 500, .. }
        ));
        assert_eq!(script.responses[3].usage.as_ref().unwrap().prompt_tokens, 7);
    }

    #[test]
    fn text_and_tool_chunks_end_with_usage_and_finish() {
        let usage = MockUsage {
            prompt_tokens: 5,
            completion_tokens: 2,
            cached_tokens: 1,
        };
        let text = text_chunks("x", "hello", &usage);
        assert_eq!(text.last().unwrap()["choices"][0]["finish_reason"], "stop");
        assert_eq!(text.last().unwrap()["usage"]["prompt_tokens"], 5);
        let tool = tool_chunks("x", "read", &json!({"path": "a"}), &usage);
        assert_eq!(
            tool.last().unwrap()["choices"][0]["finish_reason"],
            "tool_calls"
        );
    }

    #[tokio::test]
    async fn serves_a_scripted_reply_over_http_and_records_it() {
        let script: MockScript =
            serde_json::from_str(r#"{"responses":[{"type":"text","text":"pong"}]}"#).unwrap();
        let server = MockServer::start(script).await.unwrap();
        let addr = server
            .base_url()
            .trim_start_matches("http://")
            .trim_end_matches("/v1")
            .to_string();

        let mut stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let body =
            json!({"model": "m", "messages": [{"role": "user", "content": "ping"}]}).to_string();
        let request = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        let response = String::from_utf8_lossy(&response);
        assert!(response.contains("pong"), "{response}");
        assert!(response.contains("data: [DONE]"), "{response}");

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].scripted);
        assert_eq!(requests[0].message_count, 1);
        assert!(requests[0].body.contains("ping"));
    }

    #[tokio::test]
    async fn an_exhausted_script_is_a_recorded_500() {
        let server = MockServer::start(MockScript::default()).await.unwrap();
        let addr = server
            .base_url()
            .trim_start_matches("http://")
            .trim_end_matches("/v1")
            .to_string();
        let mut stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let body = json!({"model": "m", "messages": []}).to_string();
        let request = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        let response = String::from_utf8_lossy(&response);
        assert!(response.contains("500"), "{response}");
        assert_eq!(server.requests()[0].http_status, 500);
    }
}
