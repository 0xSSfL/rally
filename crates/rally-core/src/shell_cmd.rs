//! User shell commands (`!` prefix): `Session.shell` (`core/session/session.ts:179-222`,
//! `core/session/shell.ts`, `core/shell/result.ts`).

use std::sync::Arc;

use rally_schema::event::SessionEvent;
use rally_tools::host::{SandboxRequest, ShellInvocation};
use rally_tools::shell::sandbox::SandboxMode;
use rally_tools::shell::{result, select};

use crate::bus::Durable1;
use crate::runner::Engine;

/// The `sandbox` flag for `entries` in rally-tools' mirror type: the one conversion
/// point between `rally_config::flag::SandboxMode` (where the flag is resolved, with
/// its source) and the mode the shell service enforces. Default-on stays default-on
/// (loud fallback where bubblewrap is unavailable); only an explicit opt-in is
/// fail-closed, and only an explicit opt-out is off.
pub fn sandbox_mode(entries: &[rally_config::schema::Entry]) -> SandboxMode {
    match rally_config::flag::sandbox_mode(entries) {
        rally_config::flag::SandboxMode::Off => SandboxMode::Off,
        rally_config::flag::SandboxMode::DefaultOn => SandboxMode::DefaultOn,
        rally_config::flag::SandboxMode::Explicit => SandboxMode::Explicit,
    }
}

/// The sandbox request an agent shell surface in `workspace` carries for `entries`
/// (`None` only on the explicit opt-out).
pub fn sandbox_request(entries: &[rally_config::schema::Entry], workspace: String) -> Option<SandboxRequest> {
    SandboxRequest::new(workspace, sandbox_mode(entries))
}

impl Engine {
    /// Runs a user shell command to completion, recording shell started/ended and the synthetic notice.
    pub async fn session_shell(self: &Arc<Self>, session_id: &str, id: Option<String>, command: &str) -> anyhow::Result<()> {
        let session = self.app.sessions.get(session_id)?;
        let location = self.location(&session.location.directory).await?;
        let shell = select::resolve(select::Priority::Config, rally_config::fold::shell(&location.entries), Some(&self.app.global.bin));
        let mut env: std::collections::HashMap<String, String> = if session.location.workspace_id.is_some() {
            Default::default()
        } else {
            self.app.environments.lock().get(session_id).cloned().unwrap_or_else(|| std::env::vars().collect())
        };
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("OPENCODE_TERMINAL".into(), "1".into());
        let mut invocation = ShellInvocation { command: command.into(), cwd: session.location.directory.clone(), timeout: 0, shell, env, sandbox: None };
        self.app.plugins.shell_before(&location.key, &mut invocation).await.map_err(|e| anyhow::anyhow!(e))?;
        let mut metadata = serde_json::Map::new();
        metadata.insert("sessionID".into(), session_id.into());
        metadata.insert("background".into(), true.into());
        let placement = rally_tools::shell::daemon::Placement {
            project_id: session.project_id.clone(),
            directory: location.directory.to_string_lossy().into_owned(),
            workspace_id: session.location.workspace_id.clone(),
            tool_call: None,
            waited: false,
        };
        let started = match self.shell.create(&invocation, metadata, &placement).await {
            Ok(info) => info,
            Err(e) => {
                let mut meta = serde_json::Map::new();
                meta.insert("source".into(), "shell".into());
                meta.insert("state".into(), "error".into());
                self.app
                    .sessions
                    .synthetic(session_id, None, format!("User shell command failed to start:\n{command}\n\n{e}"), Some(command.into()), Some(meta), None)
                    .await?;
                anyhow::bail!(e);
            }
        };
        self.app.bus.commit(vec![Durable1 {
            event: SessionEvent::ShellStarted { session_id: session_id.into(), shell: started.clone() },
            metadata: None,
            id: id.map(|m| m.replacen("msg_", "evt_", 1)),
        }])?;
        let entries = &location.entries;
        let max_lines = rally_config::fold::tool_output(entries).and_then(|t| t.max_lines).unwrap_or(2000) as usize;
        let max_bytes = rally_config::fold::tool_output(entries).and_then(|t| t.max_bytes).unwrap_or(51200) as usize;
        let terminal = self.shell.result(&started, max_lines, max_bytes).await;
        let preview = self.shell.output(&started.id, None, Some(1024 * 1024)).unwrap_or(rally_schema::message::ShellOutput {
            output: result::MISSING.into(),
            cursor: 0,
            size: 0,
            truncated: false,
        });
        self.app.bus.commit_one(SessionEvent::ShellEnded { session_id: session_id.into(), shell: terminal.info.clone(), output: preview })?;
        let note = result::user_notification(&terminal);
        // `resume: false`: delivered at the next drain, without waking.
        let _ = self.app.sessions.synthetic(session_id, None, note.text, None, Some(note.metadata), None).await;
        Ok(())
    }
}
