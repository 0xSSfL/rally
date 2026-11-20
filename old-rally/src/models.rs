//! Core data model: providers, machines, sessions and their runtime state.

use std::io::Write;
use std::sync::{mpsc, Arc, Mutex};

use ratatui::crossterm::event::{KeyEvent as Key, KeyCode, KeyModifiers};

use vt100::Parser;
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const LOCAL_MACHINE: &str = "local";

// ---------- providers ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Runs a coding CLI inside a terminal pane.
    Cli,
    /// Direct OpenAI-compatible HTTP calls; the TUI chats with the agent.
    Api,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiConfig {
    #[serde(rename = "base_url")]
    pub base_url: String,
    #[serde(rename = "api_key_env")]
    pub api_key_env: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ProviderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<ApiConfig>,
}

impl Provider {
    pub fn is_api(&self) -> bool {
        self.kind == ProviderKind::Api
    }
    pub fn is_cli(&self) -> bool {
        self.kind == ProviderKind::Cli
    }
    pub fn command_or_empty(&self) -> Vec<String> {
        self.command.clone().unwrap_or_default()
    }
}

// ---------- machines ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    pub host: String,
    #[serde(default = "default_ssh_port", skip_serializing_if = "is_default_ssh_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

fn is_default_ssh_port(port: &u16) -> bool {
    *port == 22
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshTarget>,
}

impl Machine {
    pub fn is_local(&self) -> bool {
        self.ssh.is_none()
    }
}

// ---------- sessions ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Cli,
    Api,
    /// Detected opencode chat (or one rally starts with `opencode run`).
    Chat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSpec {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: SessionKind,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "is_local_id")]
    pub machine_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Model override (`provider/model`), or `None` to use the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Connect task id — set when this chat is a remote mirror.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_task: Option<String>,
    #[serde(default)]
    pub created_at: u64,
}

fn is_local_id(id: &str) -> bool {
    id == LOCAL_MACHINE
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStatus {
    Running,
    Idle,
    Failed(String),
    Disconnected,
}

impl SessionStatus {
    pub fn icon(&self) -> &'static str {
        match self {
            SessionStatus::Running => "●",
            SessionStatus::Idle => "○",
            SessionStatus::Failed(_) => "✗",
            SessionStatus::Disconnected => "◌",
        }
    }
    pub fn label(&self) -> String {
        match self {
            SessionStatus::Running => "running".to_string(),
            SessionStatus::Idle => "idle".to_string(),
            // The full error lives in the pane; the status bar stays short.
            SessionStatus::Failed(_) => "failed".to_string(),
            SessionStatus::Disconnected => "disconnected".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ApiChunk {
    Token(String),
    Done,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum ApiMsg {
    User(String),
    Assistant(String),
}

/// Runtime state of a CLI session: the pty screen, writer and child.
pub struct CliState {
    pub screen: Option<Arc<Mutex<Parser>>>,
    pub writer: Option<Box<dyn Write + Send>>,
    pub master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    pub child: Option<Box<dyn portable_pty::Child + Send>>,
    /// Current vt100 scrollback offset; 0 = live view.
    pub scrollback: usize,
}

/// Runtime state of an API session: the chat log and the reply being streamed.
pub struct ApiState {
    pub log: Vec<ApiMsg>,
    pub reply: String,
    pub rx: Option<mpsc::Receiver<ApiChunk>>,
}

pub enum SessionRuntime {
    Cli(Option<CliState>),
    Api(ApiState),
    Chat(ChatState),
}

/// One chat message in a session's transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatMsg {
    User(String),
    Assistant(String),
    System(String),
}

/// Events streamed from a running `opencode run` turn.
#[derive(Clone, Debug)]
pub enum ChatChunk {
    Token(String),
    Done,
    Failed(String),
}

/// State for a chat: the transcript plus a turn the agent is running.
#[derive(Default)]
pub struct ChatState {
    pub messages: Vec<ChatMsg>,
    pub reply: String,
    /// The opencode session id — the conversation resumes across turns.
    pub session_id: String,
    pub busy: bool,
    pub rx: Option<mpsc::Receiver<ChatChunk>>,
    pub child: Option<std::process::Child>,
}

pub struct Session {
    pub spec: SessionSpec,
    pub status: SessionStatus,
    pub runtime: SessionRuntime,
}

impl Session {
    pub fn is_cli(&self) -> bool {
        matches!(self.runtime, SessionRuntime::Cli(_))
    }
    pub fn is_api(&self) -> bool {
        matches!(self.runtime, SessionRuntime::Api(_))
    }
    pub fn is_chat(&self) -> bool {
        matches!(self.runtime, SessionRuntime::Chat(_))
    }
    pub fn chat(&self) -> Option<&ChatState> {
        match &self.runtime {
            SessionRuntime::Chat(c) => Some(c),
            _ => None,
        }
    }
    pub fn chat_mut(&mut self) -> Option<&mut ChatState> {
        match &mut self.runtime {
            SessionRuntime::Chat(c) => Some(c),
            _ => None,
        }
    }
    pub fn runtime_cli(&self) -> Option<&CliState> {
        match &self.runtime {
            SessionRuntime::Cli(cs) => cs.as_ref(),
            _ => None,
        }
    }
    pub fn runtime_cli_mut(&mut self) -> Option<&mut CliState> {
        match &mut self.runtime {
            SessionRuntime::Cli(cs) => cs.as_mut(),
            _ => None,
        }
    }
    pub fn runtime_api_mut(&mut self) -> Option<&mut ApiState> {
        match &mut self.runtime {
            SessionRuntime::Api(a) => Some(a),
            _ => None,
        }
    }
    pub fn runtime_api(&self) -> Option<&ApiState> {
        match &self.runtime {
            SessionRuntime::Api(a) => Some(a),
            _ => None,
        }
    }
    pub fn api_busy(&self) -> bool {
        match &self.runtime {
            SessionRuntime::Api(a) => a.rx.is_some(),
            _ => false,
        }
    }
}

/// Map a keypress to bytes for the CLI pane.
pub fn cli_key_bytes(key: &Key) -> Vec<u8> {
    match key.code {
        KeyCode::Char(c) => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                match c {
                    'c' => vec![0x03],
                    'd' => vec![0x04],
                    'a'..='z' => vec![(c.to_ascii_uppercase() as u8) - b'A' + 1],
                    _ => Vec::new(),
                }
            } else {
                c.to_string().into_bytes()
            }
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        _ => Vec::new(),
    }
}

pub fn is_ctrl(key: &Key, c: char) -> bool {
    key.code == KeyCode::Char(c) && key.modifiers.contains(KeyModifiers::CONTROL)
}
