//! Detect opencode chats on a machine (local or SSH).
//!
//! opencode keeps its sessions in `~/.local/share/opencode/opencode.db`;
//! `opencode session list --format json` is the supported way to list them
//! (its output is `[{"id","title","updated","created","projectId","directory"}, …]`).
//! We ask for that on each machine rally connects to, so rally's chats panel
//! shows opencode's chats from the server and the local machine alike.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::process::Command;

use crate::models::Machine;
use crate::pty_session::ssh_args;

#[derive(Debug, Clone, PartialEq)]
pub struct DetectedChat {
    pub id: String,
    pub title: String,
    pub directory: Option<String>,
    pub updated: u64,
    pub created: u64,
}

#[derive(Deserialize)]
struct OpencodeSession {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    updated: u64,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    directory: Option<String>,
}

pub fn parse_opencode_sessions(text: &str) -> Result<Vec<DetectedChat>> {
    let sessions: Vec<OpencodeSession> = serde_json::from_str(text.trim()).unwrap_or_else(|_| {
        serde_json::from_str(text).unwrap_or_default()
    });
    Ok(sessions
        .into_iter()
        .map(|s| DetectedChat {
            id: s.id,
            title: s.title,
            directory: s.directory,
            updated: s.updated,
            created: s.created,
        })
        .collect())
}

/// `opencode session list --format json` on the machine (local or via ssh).
pub fn detect_opencode_chats(machine: &Machine) -> Result<Vec<DetectedChat>> {
    let stdout = run_opencode_session_list(machine)?;
    parse_opencode_sessions(&stdout)
}

fn run_opencode_session_list(machine: &Machine) -> Result<String> {
    let mut cmd;
    if machine.is_local() {
        cmd = Command::new("opencode");
        cmd.args(["session", "list", "--format", "json"]);
    } else {
        let ssh = machine
            .ssh
            .as_ref()
            .context("machine has no ssh target")?;
        let argv = ssh_args(ssh);
        // One remote argument: ssh runs it in the server's shell.
        let mut full = argv;
        full.push("opencode session list --format json".to_string());
        cmd = Command::new(&full[0]);
        cmd.args(&full[1..]);
    }
    let out = cmd
        .output()
        .with_context(|| format!("running opencode session list on {:?}", machine.id))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        anyhow::bail!("opencode session list failed on {:?}: {}", machine.id, msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// A readable fallback when opencode returns an untitled chat.
pub fn fallback_title(id: &str) -> String {
    let short = id.strip_prefix("ses_").unwrap_or(id);
    format!("Chat {}", short.chars().take(8).collect::<String>())
}

pub fn sort_by_updated_desc(chats: &mut [DetectedChat]) {
    chats.sort_by(|a, b| b.updated.cmp(&a.updated));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_opencode_session_json() {
        let json = r#"[
          {
            "id": "ses_abc",
            "title": "Bash history commands",
            "updated": 1795172471995,
            "created": 1794994567677,
            "projectId": "e86beb56894f4a6abd4a9f381c0ec74ddb5b2373",
            "directory": "/home/sohaib/work/dotfiles"
          },
          {
            "id": "ses_def",
            "title": "Greeting",
            "updated": 1795095246028,
            "created": 1795095083001,
            "directory": "/home/sohaib"
          }
        ]"#;
        let chats = parse_opencode_sessions(json).unwrap();
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].id, "ses_abc");
        assert_eq!(chats[0].title, "Bash history commands");
        assert_eq!(chats[0].updated, 1795172471995);
        assert_eq!(chats[0].directory.as_deref(), Some("/home/sohaib/work/dotfiles"));
    }

    #[test]
    fn parses_empty_and_tolerates_missing_fields() {
        assert!(parse_opencode_sessions("[]").unwrap().is_empty());
        let json = r#"[{"id":"ses_x"}]"#;
        let chats = parse_opencode_sessions(json).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].id, "ses_x");
        assert!(chats[0].title.is_empty());
    }

    #[test]
    fn sort_by_updated_desc_test() {
        let mut chats = vec![
            DetectedChat { id: "a".into(), title: String::new(), directory: None, updated: 1, created: 0 },
            DetectedChat { id: "b".into(), title: String::new(), directory: None, updated: 3, created: 0 },
        ];
        sort_by_updated_desc(&mut chats);
        assert_eq!(chats[0].id, "b");
    }
}
