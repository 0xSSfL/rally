//! Chat orchestration — ported from rally's per-turn process model.
//!
//! A "turn" spawns `opencode run -s <session> -m <model> <message>`, streams
//! the reply out, then exits. The session id is reused next turn so the
//! conversation resumes in opencode. This is how rally's `architect` +
//! workers, and its work from users, run: process-per-turn, no long-lived
//! agents, chat persisted by the agent.

use anyhow::Result;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;

use crate::models::{ChatChunk, ChatState, SessionSpec};

/// Start a turn: spawn the agent for `message`, returning the chat state with
/// a streaming channel.
pub fn start_turn(spec: &SessionSpec, message: String) -> Result<ChatState> {
    let mut cmd = Command::new("opencode");
    cmd.arg("run").arg("-s").arg(&spec.id).arg(message.clone());
    if let Some(model) = spec
        .model
        .as_deref()
        .filter(|m| !m.is_empty() && *m != "default")
    {
        cmd.arg("-m").arg(model);
    }
    if let Some(cwd) = spec.cwd.as_deref().filter(|c| std::path::Path::new(c).is_dir()) {
        cmd.current_dir(cwd);
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("starting opencode: {e}"))?;
    let mut stdout = child.stdout.take().ok_or_else(|| {
        anyhow::anyhow!("opencode stdout not captured")
    })?;

    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("chat-{}", spec.id))
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).to_string();
                        if tx.send(ChatChunk::Token(chunk)).is_err() {
                            break;
                        }
                    }
                }
            }
            let status = child.wait().unwrap_or_else(|_| {
                panic!("opencode wait");
            });
            if status.success() {
                let _ = tx.send(ChatChunk::Done);
            } else {
                let _ = tx.send(ChatChunk::Failed(format!(
                    "opencode exited with {}",
                    status.code().unwrap_or(-1)
                )));
            }
        })
        .ok();

    Ok(ChatState {
        messages: vec![crate::models::ChatMsg::User(message)],
        reply: String::new(),
        session_id: spec.id.clone(),
        busy: true,
        rx: Some(rx),
        child: None,
    })
}

/// Load an existing opencode session's transcript so opening a detected chat
/// shows its messages instead of a blank pane.
pub fn load_transcript(session_id: &str) -> Vec<crate::models::ChatMsg> {
    use crate::models::ChatMsg;
    let out = match std::process::Command::new("opencode")
        .args(["session", "export", session_id])
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        _ => return Vec::new(),
    };
    let value: serde_json::Value = match serde_json::from_slice(&out) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let mut messages = Vec::new();
    if let Some(msgs) = value.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("info").and_then(|i| i.get("role")).and_then(|r| r.as_str());
            let text = msg
                .get("parts")
                .and_then(|p| p.as_array())
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| {
                            if p.get("type").and_then(|t| t.as_str()) == Some("text") {
                                p.get("text").and_then(|t| t.as_str()).map(str::to_string)
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            match role {
                Some("user") => messages.push(ChatMsg::User(text)),
                Some("assistant") => messages.push(ChatMsg::Assistant(text)),
                _ => {}
            }
        }
    }
    messages
}

/// Kill a running turn.
pub fn stop_turn(state: &mut ChatState) {
    if let Some(child) = state.child.as_mut() {
        let _ = child.kill();
    }
}
