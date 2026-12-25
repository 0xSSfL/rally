//! Shell actions (`core/src/automation/shell.ts`): a fixed shell command an automation runs on each trigger with no
//! model call.
//!
//! The command is scanned and its `shell` (and `external_directory`) permissions are asked for once at creation,
//! while the user is present, without saving an "always" grant: the approval only covers the command stored in this
//! automation. A run executes through the same [`ShellService`] the shell tool uses, but with no tool call, no job a
//! session could move to the background, and no re-check of permissions. A command still running at its timeout is
//! stopped; its exit code and bounded output are the run's `lastOutput`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rally_schema::message::ShellStatus;
use rally_schema::types::SessionInfo;
use rally_tools::file_access::{self, Kind};
use rally_tools::host::ShellInvocation;
use rally_tools::shell::daemon::Placement;
use rally_tools::shell::result as shell_result;
use rally_tools::shell::service::ShellService;
use rally_tools::shell::{parse, select};
use serde_json::{Map, Value, json};

use super::{AutomationError, Automations, Invocation, code, matches_author};
use crate::permission::AssertInput;

/// How long one command may run before it is stopped (the same cap as a code action).
pub const TIMEOUT_MS: u64 = 30_000;
const MAX_LINES: usize = 1_000;
const MAX_BYTES: usize = 32 * 1024;

/// What one run recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub exit: Option<i64>,
    /// `Exit code: …\n<captured output>`, bounded to the same 32 KB as code output.
    pub output: String,
    pub timed_out: bool,
}

fn command_of(action: &Value) -> &str {
    action.get("command").and_then(Value::as_str).unwrap_or_default()
}

fn assert_input(
    session: &SessionInfo,
    agent: &str,
    invocation: Option<&Invocation>,
    action: &str,
    resources: Vec<String>,
    metadata: Option<Map<String, Value>>,
) -> AssertInput {
    AssertInput {
        id: None,
        session_id: invocation.map(|i| i.session_id.clone()).unwrap_or_else(|| session.id.clone()),
        action: action.into(),
        resources,
        // "once": the approval belongs to this automation's fixed command, not to a project-wide pattern.
        save: None,
        metadata,
        source: invocation.map(|i| i.source.clone()),
        agent: Some(invocation.map(|i| i.agent.clone()).unwrap_or_else(|| agent.to_string())),
    }
}

/// `AutomationShell.authorize`: asks once, in the creating session's location, for the fixed command's permissions.
pub async fn authorize(
    automations: &Automations,
    session: &SessionInfo,
    name: &str,
    trigger: &Value,
    action: &Value,
    invocation: Option<&Invocation>,
    directory: &str,
) -> Result<(), AutomationError> {
    let command = command_of(action);
    if command.trim().is_empty() {
        return Err(AutomationError::Invalid("A shell action needs a non-empty command".into()));
    }
    let env = automations.env(session, directory).await?;
    if let Some(invocation) = invocation
        && !matches_author(session, env.agent.as_ref().map(|a| a.id.as_str()), invocation)
    {
        return Err(AutomationError::Invalid("Create the automation with the session's current agent".into()));
    }
    let program = select::resolve(select::Priority::Compat, env.shell.as_deref(), Some(&env.bin));
    let scanned = parse::scan(command, &program, directory, &env.home).map_err(AutomationError::Invalid)?;
    let resources = if scanned.commands.is_empty() {
        vec![command.to_string()]
    } else {
        scanned.commands.iter().map(|item| item.resource.clone()).collect()
    };
    // Directory arguments are relative to the command's fixed working directory.
    let base = Path::new(directory);
    let mut external: Vec<String> = Vec::new();
    for dir in &scanned.directories {
        let target = file_access::resolve_in(base, base, &env.home, dir, Some(Kind::Directory));
        if let Some(outside) = target.external_directory
            && !external.contains(&outside.resource)
        {
            external.push(outside.resource);
        }
    }
    let mut metadata = Map::new();
    metadata.insert("automation".into(), json!(name));
    metadata.insert("trigger".into(), trigger.clone());
    metadata.insert("unattended".into(), json!(true));
    metadata.insert("command".into(), json!(command));
    let app = automations.app().ok_or(AutomationError::Declined)?;
    let agent = env.agent_id.clone();
    // Fail fast on a deny before asking about any of the others.
    for (item, list) in [("external_directory", &external), ("shell", &resources)] {
        if list.is_empty() {
            continue;
        }
        app.permissions
            .assert_not_denied(assert_input(session, &agent, invocation, item, list.clone(), Some(metadata.clone())))
            .await
            .map_err(AutomationError::from_permission)?;
    }
    for (item, list) in [("external_directory", &external), ("shell", &resources)] {
        if list.is_empty() {
            continue;
        }
        app.permissions
            .assert(assert_input(session, &agent, invocation, item, list.clone(), Some(metadata.clone())))
            .await
            .map_err(AutomationError::from_permission)?;
    }
    Ok(())
}

/// Cancelling a run stops its command: an automation has no session a job could move to the background.
struct Stop {
    service: Arc<ShellService>,
    id: String,
    armed: bool,
}

impl Drop for Stop {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.service.stop(&self.id, ShellStatus::Killed);
        }
    }
}

/// `AutomationShell.start`: runs the fixed command in the saved directory with no model, tool call or job, and waits
/// for its exit. Hooks may still change the environment, but never the command, its shell or its working directory.
pub async fn run(automations: &Arc<Automations>, session: &SessionInfo, action: &Value, directory: &str) -> Result<Outcome, AutomationError> {
    run_with_timeout(automations, session, action, directory, Duration::from_millis(TIMEOUT_MS)).await
}

/// [`run`] with an explicit cap, so a timeout can be tested without waiting for the production 30 seconds.
pub async fn run_with_timeout(
    automations: &Arc<Automations>,
    session: &SessionInfo,
    action: &Value,
    directory: &str,
    timeout: Duration,
) -> Result<Outcome, AutomationError> {
    let env = automations.env(session, directory).await?;
    let engine = automations.engine().ok_or_else(|| AutomationError::Other("Session runner is not available".into()))?;
    let program = select::resolve(select::Priority::Compat, env.shell.as_deref(), Some(&env.bin));
    let app = automations.app().ok_or(AutomationError::Declined)?;
    let mut variables = app.environments.lock().get(&session.id).cloned().unwrap_or_else(|| std::env::vars().collect());
    variables.insert("TERM".into(), "xterm-256color".into());
    variables.insert("OPENCODE_TERMINAL".into(), "1".into());
    variables.insert("AGENT".into(), "1".into());
    variables.insert("OPENCODE".into(), "1".into());
    if variables.get("AI_AGENT").is_none_or(|v| v.is_empty()) {
        variables.insert("AI_AGENT".into(), "opencode".into());
    }
    variables.insert("OPENCODE_SESSION_ID".into(), session.id.clone());
    let invocation = ShellInvocation {
        command: command_of(action).to_string(),
        cwd: directory.to_string(),
        // The service has no deadline; this call owns the timeout so it can stop the command instead of handing it
        // over to a job the session could background.
        timeout: 0,
        shell: program,
        env: variables,
        // Automation shell is an agent surface: it inherits the session's sandbox mode
        // (the location's config entries; on by default, explicit opt-in fail-closed),
        // jailed to the automation's fixed directory.
        sandbox: crate::shell_cmd::sandbox_request(&env.location.entries, directory.to_string()),
    };
    let placement = Placement {
        project_id: session.project_id.clone(),
        directory: directory.to_string(),
        workspace_id: session.location.workspace_id.clone(),
        // No tool call and no job: nothing can take this command over after a timeout.
        tool_call: None,
        waited: true,
    };
    let mut metadata = Map::new();
    metadata.insert("sessionID".into(), json!(session.id));
    let info = engine.shell.create(&invocation, metadata, &placement).await.map_err(AutomationError::Other)?;
    let mut stop = Stop { service: engine.shell.clone(), id: info.id.clone(), armed: true };
    let timed_out = match tokio::time::timeout(timeout, engine.shell.wait(&info.id)).await {
        Ok(result) => {
            result.map_err(|e| AutomationError::Other(format!("Shell command not found: {}", e.id)))?;
            false
        }
        Err(_) => {
            let _ = engine.shell.stop(&info.id, ShellStatus::Timeout);
            true
        }
    };
    let ended = if timed_out {
        // A stop asks politely first and escalates to SIGKILL after 3 s; do not wait for it forever.
        match tokio::time::timeout(Duration::from_secs(5), engine.shell.wait(&info.id)).await {
            Ok(Ok(info)) => info,
            _ => engine.shell.get(&info.id).unwrap_or(info.clone()),
        }
    } else {
        engine.shell.get(&info.id).unwrap_or(info)
    };
    let result = engine.shell.result_within(&ended, Some(Duration::from_millis(500)), MAX_LINES, MAX_BYTES).await;
    stop.armed = false;
    let captured = shell_result::output(&result);
    let exit = captured.exit.map(|code| code.to_string()).unwrap_or_else(|| "unknown".into());
    Ok(Outcome {
        exit: captured.exit,
        output: code::bounded_output(&format!("Exit code: {exit}\n{}", captured.output)),
        timed_out,
    })
}
