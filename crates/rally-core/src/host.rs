//! `ToolHost` implementation: how tools call back into core.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use rally_schema::types::ModelRef;
use rally_tools::host::*;

use crate::app::App;
use crate::permission::{AssertInput, PermissionError as CoreError, Source};

pub struct CoreHost {
    pub app: Arc<App>,
    /// Skills visible to this session's location.
    pub skills: Arc<Vec<SkillInfo>>,
    /// MCP manager of the session's location.
    pub mcp: Option<Arc<rally_mcp::manager::McpManager>>,
    /// Plugin location key of the session (`shell.create.before`).
    pub location: Option<String>,
    /// The engine, for generation calls tools make at the session's location (`Generate.image`).
    pub engine: Option<std::sync::Weak<crate::runner::Engine>>,
}

#[async_trait]
impl ToolHost for CoreHost {
    fn websearch(&self) -> Option<Arc<rally_tools::websearch::WebSearch>> {
        self.app.plugins.websearch_for(self.location.as_deref()?)
    }

    async fn check_permission(&self, r: PermissionRequest) -> Result<(), PermissionError> {
        let input = AssertInput {
            id: None,
            session_id: r.session_id,
            action: r.action,
            resources: r.resources,
            save: r.save,
            metadata: r.metadata,
            source: Some(Source { kind: "tool".into(), message_id: r.source.message_id, id: r.source.call_id }),
            agent: r.agent,
        };
        self.app.permissions.assert_not_denied(input).await.map_err(|e| match e {
            CoreError::Declined => PermissionError::Declined,
            CoreError::Corrected { feedback } => PermissionError::Corrected { feedback },
            blocked @ CoreError::Blocked { .. } => PermissionError::Blocked { message: blocked.to_string() },
        })
    }

    async fn permission_allows(&self, r: PermissionRequest) -> bool {
        let input = AssertInput {
            id: None,
            session_id: r.session_id,
            action: r.action,
            resources: r.resources,
            save: r.save,
            metadata: r.metadata,
            source: Some(Source { kind: "tool".into(), message_id: r.source.message_id, id: r.source.call_id }),
            agent: r.agent,
        };
        self.app.permissions.allows(input).await
    }

    async fn ask_permission(&self, r: PermissionRequest) -> Result<(), PermissionError> {
        let input = AssertInput {
            id: None,
            session_id: r.session_id,
            action: r.action,
            resources: r.resources,
            save: r.save,
            metadata: r.metadata,
            source: Some(Source { kind: "tool".into(), message_id: r.source.message_id, id: r.source.call_id }),
            agent: r.agent,
        };
        self.app.permissions.assert(input).await.map_err(|e| match e {
            CoreError::Declined => PermissionError::Declined,
            CoreError::Corrected { feedback } => PermissionError::Corrected { feedback },
            blocked @ CoreError::Blocked { .. } => PermissionError::Blocked { message: blocked.to_string() },
        })
    }

    async fn ask_form(&self, request: FormRequest) -> Result<FormResponse, String> {
        let input = serde_json::json!({
            "sessionID": request.session_id,
            "title": request.title,
            "metadata": request.metadata,
            "fields": request.fields,
        });
        match self.app.forms.ask(&input).await.map_err(|e| e.to_string())? {
            crate::form::State::Answered(a) => Ok(FormResponse::Answered(a)),
            crate::form::State::Cancelled(message) => Ok(FormResponse::Cancelled { message }),
            crate::form::State::Pending => Ok(FormResponse::Cancelled { message: None }),
        }
    }

    async fn load_instructions(&self, session_id: &str, paths: Vec<PathBuf>) -> Result<(), String> {
        let session = self.app.sessions.get(session_id).map_err(|e| e.to_string())?;
        // Dedupe against paths already loaded into current history.
        let loaded: Vec<String> = self
            .app
            .db
            .session_messages(session_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter_map(|(_, m)| match m {
                rally_schema::Message::Synthetic { metadata: Some(meta), .. } => meta
                    .get("instruction")
                    .and_then(|i| i.get("paths"))
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect();
        let files: Vec<crate::instructions::File> = paths
            .into_iter()
            .map(|p| p.display().to_string())
            .filter(|p| !loaded.contains(p))
            .filter_map(|p| std::fs::read_to_string(&p).ok().map(|content| crate::instructions::File { path: p, content }))
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        let project = crate::project::get(&self.app.bus, &session.project_id)
            .ok()
            .flatten()
            .and_then(|p| p.get("canonical").and_then(Value::as_str).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from(&session.location.directory));
        let (text, description, metadata) = crate::discovery::nested_synthetic(&files, &project);
        self.app
            .bus
            .commit_one(rally_schema::event::SessionEvent::Synthetic {
                session_id: session_id.into(),
                text,
                description: Some(description),
                metadata: metadata.as_object().cloned(),
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    async fn get_skill(&self, id: &str) -> Result<Option<SkillInfo>, String> {
        Ok(self.skills.iter().find(|s| s.id == id).cloned())
    }

    async fn list_skills(&self) -> Result<Vec<SkillInfo>, String> {
        Ok(self.skills.as_ref().clone())
    }

    async fn resolve_skill(&self, id: &str) -> Result<Option<SkillInfo>, String> {
        let Some((server, uri)) = crate::skill_discovery::parse_skill_address(id) else { return Ok(None) };
        let mcp = self.mcp.as_ref().ok_or_else(|| unsupported("MCP"))?;
        // `skills/get` confirms an unlisted skill without reading any of its files.
        let entry = mcp.get_skill(&server, &uri).await.map_err(|e| e.to_string())?;
        let value = serde_json::to_value(&entry).map_err(|e| e.to_string())?;
        let parsed: crate::skill_discovery::McpSkillEntry = serde_json::from_value(value).map_err(|e| e.to_string())?;
        let skill = crate::skill_discovery::parse_mcp_skill(&server, parsed)
            .map_err(|reason| format!("MCP skill {uri} was rejected: {reason:?}"))?;
        let info = crate::skills::mcp_skills(vec![skill]).skills.first().map(crate::skills::to_host_info);
        if let Some(info) = &info {
            crate::skills::remember_resolved(info.clone());
        }
        Ok(info)
    }

    async fn read_skill_file(&self, id: &str, file: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(skill) = crate::skills::resolved(id)
            .or_else(|| self.skills.iter().find(|s| s.id == id).cloned())
        else {
            return Ok(None);
        };
        let Some(meta) = crate::skills::mcp_meta_of_path(&skill.path) else { return Ok(None) };
        if file != "SKILL.md" && !meta.files.iter().any(|name| name == file) {
            return Ok(None);
        }
        let root = match meta.uri.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/"),
            None => String::new(),
        };
        let mcp = self.mcp.as_ref().ok_or_else(|| unsupported("MCP"))?;
        let text = mcp
            .read_skill_file(&meta.server, &format!("{root}{file}"))
            .await
            .map_err(|e| e.to_string())?;
        Ok(Some(text.into_bytes()))
    }

    async fn mcp_servers(&self) -> Result<Vec<String>, String> {
        Ok(self.mcp.as_ref().map(|m| m.servers().into_iter().map(|s| s.name).collect()).unwrap_or_default())
    }

    async fn mcp_resource_catalog(&self) -> Result<Value, String> {
        let Some(m) = &self.mcp else { return Err(unsupported("MCP")) };
        serde_json::to_value(m.resource_catalog().await).map_err(|e| e.to_string())
    }

    async fn mcp_resources(&self, server: &str) -> Result<Value, String> {
        let Some(m) = &self.mcp else { return Err(unsupported("MCP")) };
        let r = m.resources(server).await.map_err(|e| e.to_string())?;
        serde_json::to_value(r).map_err(|e| e.to_string())
    }

    async fn mcp_read_resource(&self, server: &str, uri: &str) -> Result<Option<Value>, String> {
        let Some(m) = &self.mcp else { return Err(unsupported("MCP")) };
        let r = m.read_resource(server, uri).await.map_err(|e| e.to_string())?;
        Ok(r.map(|r| serde_json::to_value(r).unwrap_or(Value::Null)))
    }

    async fn mcp_call_tool(&self, server: &str, name: &str, args: Value, session_id: &str) -> Result<McpCallResult, McpCallError> {
        let Some(m) = &self.mcp else { return Err(McpCallError::Other(unsupported("MCP"))) };
        match m.call_tool(server, name, Some(args), Some(session_id)).await {
            Ok(r) => Ok(McpCallResult {
                content: r
                    .content
                    .into_iter()
                    .map(|c| match c {
                        rally_mcp::types::CallToolContent::Text { text } => McpContent::Text(text),
                        rally_mcp::types::CallToolContent::Media { data, mime_type, uri } => McpContent::Data { data, mime: mime_type, uri },
                    })
                    .collect(),
                structured: r.structured,
                is_error: r.is_error,
            }),
            Err(rally_mcp::manager::ManagerError::NotFound(s)) => Err(McpCallError::NotFound { server: s }),
            Err(rally_mcp::manager::ManagerError::ToolCall { message, .. }) => Err(McpCallError::ToolCall { message }),
            Err(e) => Err(McpCallError::Other(e.to_string())),
        }
    }

    async fn session_get(&self, session_id: &str) -> Result<SessionSummary, String> {
        let s = self.app.sessions.get(session_id).map_err(|e| e.to_string())?;
        Ok(SessionSummary {
            id: s.id,
            parent_id: s.parent_id,
            agent: s.agent,
            model: s.model,
            name: s.metadata.as_ref().and_then(|m| m.get("agentName")).and_then(|v| v.as_str()).map(str::to_string),
            directory: s.location.directory,
        })
    }

    /// The session's direct children that are still live (not archived). "Active" for the
    /// subagent ceiling means exactly this: a child whose `time.archived` is unset.
    async fn session_children(&self, session_id: &str) -> Result<Vec<SessionSummary>, String> {
        let children = self.app.sessions.children(session_id).map_err(|e| e.to_string())?;
        Ok(children
            .into_iter()
            .filter(|s| s.time.archived.is_none())
            .map(|s| SessionSummary {
                id: s.id,
                parent_id: s.parent_id,
                agent: s.agent,
                model: s.model,
                name: s.metadata.as_ref().and_then(|m| m.get("agentName")).and_then(|v| v.as_str()).map(str::to_string),
                directory: s.location.directory,
            })
            .collect())
    }

    async fn session_create(
        &self,
        parent_id: &str,
        title: &str,
        agent: &str,
        model: Option<ModelRef>,
    ) -> Result<SessionSummary, String> {
        let s = self
            .app
            .sessions
            .create(crate::session::CreateInput {
                parent_id: Some(parent_id.into()),
                title: Some(title.into()),
                agent: Some(agent.into()),
                model,
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        Ok(SessionSummary {
            id: s.id,
            parent_id: s.parent_id,
            agent: s.agent,
            model: s.model,
            name: s.metadata.as_ref().and_then(|m| m.get("agentName")).and_then(|v| v.as_str()).map(str::to_string),
            directory: s.location.directory,
        })
    }

    async fn session_create_in(
        &self,
        parent_id: &str,
        title: &str,
        agent: &str,
        model: Option<ModelRef>,
        directory: Option<String>,
    ) -> Result<SessionSummary, String> {
        let id = if let Some(directory) = directory {
            // `Sessions::create` inherits the parent's location whenever a parent_id is given, so
            // an explicit location has to be committed directly. This mirrors `Sessions::create`
            // with a `LocationRef`: resolve the project, then commit `session.created` outside any
            // location (the Lead's location is not the new child's).
            let parent = self.app.sessions.get(parent_id).map_err(|e| e.to_string())?;
            let project = crate::project::resolve_and_persist(&self.app.bus, std::path::Path::new(&directory))
                .await
                .map_err(|e| e.to_string())?;
            let location = rally_schema::types::LocationRef { directory, workspace_id: None };
            let subpath = crate::session::relative(&project.directory, std::path::Path::new(&location.directory));
            let id = rally_schema::id::session();
            let event = rally_schema::event::SessionEvent::Created {
                session_id: id.clone(),
                project_id: project.id.clone(),
                location: location.clone(),
                subpath: Some(subpath),
                parent_id: Some(parent_id.into()),
                slug: rally_storage::session::slug(),
                title: Some(title.into()),
                agent: Some(agent.into()),
                model,
                metadata: parent.metadata.clone(),
                permissions: parent.permissions.clone(),
                version: self.app.version.clone(),
            };
            crate::bus::without_location(|| self.app.bus.commit_one(event)).map_err(|e| e.to_string())?;
            id
        } else {
            self.session_create(parent_id, title, agent, model).await?.id
        };
        // Read the session back rather than rebuilding the summary from the inputs: the projector
        // canonicalizes the directory and may fill in a model from the session's configuration.
        let s = self.app.db.session_get(&id).map_err(|e| e.to_string())?.ok_or_else(|| "child not created".to_string())?;
        Ok(SessionSummary {
            id: s.id,
            parent_id: s.parent_id,
            agent: s.agent,
            model: s.model,
            name: s.metadata.as_ref().and_then(|m| m.get("agentName")).and_then(|v| v.as_str()).map(str::to_string),
            directory: s.location.directory,
        })
    }

    async fn session_switch_agent(&self, session_id: &str, agent: &str) -> Result<(), String> {
        self.app.sessions.switch_agent(session_id, agent).map_err(|e| e.to_string())
    }

    async fn session_switch_model(&self, session_id: &str, model: ModelRef) -> Result<(), String> {
        self.app.sessions.switch_model(session_id, model).map_err(|e| e.to_string())
    }

    async fn session_prompt(&self, session_id: &str, text: &str, resume: Option<bool>) -> Result<(), String> {
        self.app
            .sessions
            .prompt(session_id, crate::session::PromptInput { text: text.into(), ..Default::default() })
            .await
            .map_err(|e| e.to_string())?;
        if resume != Some(false) {
            if let Some(c) = self.app.coordinator.get() {
                c.wake(session_id, crate::inbox::Scope::Input);
            }
        }
        Ok(())
    }

    /// The parent's **completed** turns, as the seed of a forked child.
    ///
    /// The boundary is the parent's own model, the same one the runner reads its history with
    /// (`history_for_runner`): a native compaction only replays on the model that made it, so the child
    /// inherits exactly the view the parent itself would send. A session with no model set falls back to
    /// `Local`, which keeps local summaries and never replays a native window nobody can verify.
    ///
    /// `history::load` returns the in-flight assistant message too — a child is spawned *during* a parent
    /// turn — so the renderer cuts the transcript at the last assistant message that actually ended its
    /// turn, dropping the in-flight turn's own user message and partial steps with it.
    async fn session_transcript(&self, session_id: &str) -> Result<String, String> {
        let session = self.app.sessions.get(session_id).map_err(|e| e.to_string())?;
        let boundary = match &session.model {
            Some(model) => crate::history::Boundary::Model(model),
            None => crate::history::Boundary::Local,
        };
        let messages = crate::history::load(&self.app.db, session_id, boundary).map_err(|e| e.to_string())?;
        Ok(rally_tools::tools::subagent_backend::transcript(&messages))
    }

    async fn session_interrupt(&self, session_id: &str) -> Result<(), String> {
        if let Some(c) = self.app.coordinator.get() {
            c.interrupt(session_id, Some(crate::coordinator::Reason::User), false).await;
        }
        Ok(())
    }

    async fn session_rename(&self, session_id: &str, title: &str) -> Result<(), String> {
        self.app.sessions.rename(session_id, title).map_err(|e| e.to_string())
    }

    /// `metadata.agentName`: the handle a control tool addresses this child by. The session's
    /// existing metadata is read first so no other key is dropped.
    async fn session_set_name(&self, session_id: &str, name: &str) -> Result<(), String> {
        let session = self.app.sessions.get(session_id).map_err(|e| e.to_string())?;
        let mut metadata = session.metadata.unwrap_or_default();
        metadata.insert("agentName".into(), Value::String(name.into()));
        self.app.sessions.set_metadata(session_id, metadata).map_err(|e| e.to_string())
    }

    async fn session_move(&self, session_id: &str, directory: &str) -> Result<(), String> {
        let Some(mover) = self.app.session_mover.get() else { return Err("Session moves are not available".into()) };
        mover(session_id.to_string(), directory.to_string()).await
    }

    async fn session_synthetic(&self, m: SyntheticMessage) -> Result<(), String> {
        let admit = self.app.sessions.synthetic(&m.session_id, m.id, m.text, Some(m.description), Some(m.metadata), None);
        let admitted = if m.unlocated { crate::bus::without_location_async(admit).await } else { admit.await };
        admitted.map_err(|e| e.to_string())?;
        if let Some(c) = self.app.coordinator.get() {
            c.wake(&m.session_id, crate::inbox::Scope::Input);
        }
        Ok(())
    }

    async fn job_start(&self, start: JobStart) -> Result<JobInfo, String> {
        let metadata_session = start.metadata.get("sessionID").and_then(|v| v.as_str()).map(str::to_string);
        Ok(self.app.jobs.start_with(start.id, start.kind, start.title, metadata_session, start.recovery, start.run))
    }

    async fn job_block(&self, id: &str, session_id: &str) -> Result<Option<JobBlockResult>, String> {
        Ok(self.app.jobs.block(id, session_id).await)
    }

    async fn job_background(&self, id: &str) -> Result<Option<JobInfo>, String> {
        Ok(self.app.jobs.background(id))
    }

    async fn job_wait(&self, id: &str) -> Result<Option<JobInfo>, String> {
        Ok(self.app.jobs.wait(id).await)
    }

    async fn job_cancel(&self, id: &str) -> Result<(), String> {
        self.app.jobs.cancel(id);
        Ok(())
    }

    async fn job_complete_background(&self, notification_id: &str) -> Result<(), String> {
        self.app.jobs.complete_background(notification_id);
        Ok(())
    }

    async fn subagent_job_start(&self, recovery: JobRecovery) -> Result<(), String> {
        if !matches!(recovery, JobRecovery::Subagent { .. }) {
            return Err("not a subagent".into());
        }
        crate::job::start_subagent(&self.app, recovery, None);
        Ok(())
    }

    async fn subagent_running(&self, session_id: &str) -> bool {
        self.app.coordinator.get().is_some_and(|c| c.is_active(session_id))
            || self.app.jobs.get(session_id).is_some_and(|j| j.status == JobStatus::Running)
    }

    /// A live subscription to the host's event bus. `wait_agent` filters the shared
    /// [`rally_schema::event::Envelope`] values for `session.inbox.delivered`.
    fn session_event_subscribe(&self) -> Option<tokio::sync::broadcast::Receiver<std::sync::Arc<rally_schema::event::Envelope>>> {
        Some(self.app.bus.subscribe())
    }

    /// The lineage intersection: the caller's position and every ancestor's, resolved to the agent each
    /// session runs, then [`crate::agent::spawn_allowed`].
    ///
    /// The caller itself is the nearest link — a `general` child denies `subagent: *` for its own
    /// spawns, and that has to count. A link whose agent does not resolve is skipped: one session with a
    /// stale agent id must not fail the whole check. Any error or an empty `agent_id` answers `true`,
    /// because this is an *additional* refusal on top of the per-call permission check — it may add a
    /// deny, never turn a working spawn into a hard failure.
    async fn subagent_spawn_allowed(&self, session_id: &str, agent_id: &str) -> Result<bool, String> {
        if agent_id.is_empty() {
            return Ok(true);
        }
        let Some(engine) = self.engine.as_ref().and_then(std::sync::Weak::upgrade) else { return Ok(true) };
        let mut ancestors: Vec<crate::agent::Agent> = Vec::new();
        let mut next = Some(session_id.to_string());
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = next {
            if !seen.insert(id.clone()) {
                break;
            }
            let Ok(session) = self.app.sessions.get(&id) else { return Ok(true) };
            // The same lookup `title.rs` uses for a session's agents: its location, then the plugin set.
            if let Ok(location) = engine.location(&session.location.directory).await {
                let agents = self.app.plugins.agents(&location, &self.app.global.home).await;
                if let Some(agent) = agents.select(session.agent.as_deref()) {
                    ancestors.push(agent.clone());
                }
            }
            next = session.parent_id;
        }
        Ok(crate::agent::spawn_allowed(&ancestors, agent_id))
    }

    async fn session_environment(&self, session_id: &str) -> Option<std::collections::HashMap<String, String>> {
        self.app.environments.lock().get(session_id).cloned()
    }

    async fn shell_create_before(&self, invocation: &mut ShellInvocation) -> Result<(), String> {
        match &self.location {
            Some(key) => self.app.plugins.shell_before(key, invocation).await,
            None => Ok(()),
        }
    }

    // Phase D state lives in rally's own kv store; no other tool's data is read or written.
    async fn task_worktree_get(&self, root: &str, task: &str) -> Result<Option<Value>, String> {
        self.app.db.kv_get(&task_key(root, task)).map_err(|e| e.to_string())
    }

    async fn task_worktree_set(&self, root: &str, task: &str, record: Value) -> Result<(), String> {
        self.app.db.kv_set(&task_key(root, task), &record).map_err(|e| e.to_string())
    }

    async fn claim_scan(&self, root: &str) -> Result<Vec<(String, Value)>, String> {
        self.app.db.kv_scan(&format!("subagent-claim:{root}:"), None, Some(1000)).map(|(entries, _)| entries).map_err(|e| e.to_string())
    }

    async fn claim_get(&self, root: &str, path: &str) -> Result<Option<Value>, String> {
        self.app.db.kv_get(&claim_key(root, path)).map_err(|e| e.to_string())
    }

    async fn claim_set(&self, root: &str, path: &str, record: Value) -> Result<(), String> {
        self.app.db.kv_set(&claim_key(root, path), &record).map_err(|e| e.to_string())
    }

    async fn claim_remove(&self, root: &str, path: &str) -> Result<(), String> {
        self.app.db.kv_remove(&claim_key(root, path)).map_err(|e| e.to_string())
    }

    async fn claim_check(&self, session_id: &str, path: &std::path::Path) -> Result<(), String> {
        if !claim_enforce(&self.app, session_id) {
            return Ok(());
        }
        let Some(root) = self.root_session(session_id).await else { return Ok(()) };
        let key = path.to_string_lossy();
        let Some(record) = self.app.db.kv_get(&claim_key(&root, &key)).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let expires = record.get("expires").and_then(Value::as_u64).unwrap_or(0);
        if expires <= rally_schema::id::now_ms() {
            return Ok(());
        }
        let owner = record.get("owner").and_then(Value::as_str).unwrap_or("unknown");
        let holder = record.get("sessionID").and_then(Value::as_str).unwrap_or("");
        if holder == session_id {
            return Ok(());
        }
        let expires_text = rally_tools::tools::subagent_control::claimed_by_message(owner, expires);
        Err(expires_text)
    }

    async fn worktree_parent(&self, _project_id: &str) -> Option<String> {
        let session = self.location.as_deref()?;
        let entries = self.app.plugins.entries(session)?;
        rally_config::fold::worktree_directory(&entries, &self.app.global.home, std::path::Path::new(session))
            .map(|p| p.display().to_string())
            .or_else(|| {
                // `experimental.worktree_parent` when present overrides `worktree.directory`.
                rally_config::fold::experimental(&entries)
                    .and_then(|e| e.worktree_parent.clone())
            })
    }

    async fn worktree_create_from(&self, project_id: &str, from: &str, branch: &str, name: &str, parent: Option<&str>) -> Result<Value, String> {
        let strategies = crate::worktree::strategies(&self.app.plugins, &self.app.bus, project_id).await;
        let dir = crate::worktree::create(
            &self.app.bus, &self.app.global, project_id, Some(from), Some(branch), None, Some(name), parent, &strategies,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({"directory": dir.display().to_string(), "branch": branch}))
    }

    async fn worktree_create(&self, project_id: &str, name: &str) -> Result<Value, String> {
        let strategies = crate::worktree::strategies(&self.app.plugins, &self.app.bus, project_id).await;
        let dir = crate::worktree::create(&self.app.bus, &self.app.global, project_id, None, None, None, Some(name), None, &strategies)
            .await
            .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({"directory": dir.display().to_string()}))
    }

    async fn worktree_list(&self, project_id: &str) -> Result<Value, String> {
        crate::worktree::list(&self.app.bus, project_id).map(Value::Array).map_err(|e| e.to_string())
    }

    async fn worktree_remove(&self, project_id: &str, directory: &str, force: bool) -> Result<(), WorktreeRemoveError> {
        let strategies = crate::worktree::strategies(&self.app.plugins, &self.app.bus, project_id).await;
        crate::worktree::remove(&self.app.bus, project_id, directory, force, &strategies).await.map_err(|e| match e {
            crate::worktree::WorktreeError::InvalidDirectory(_) => WorktreeRemoveError::InvalidDirectory,
            crate::worktree::WorktreeError::Git { force_required: Some(true), .. } => WorktreeRemoveError::ForceRequired,
            other => WorktreeRemoveError::Other(other.to_string()),
        })
    }

    async fn models_available(&self) -> Result<Vec<ModelSummary>, String> {
        let catalog = self.location.as_deref().and_then(|key| self.app.plugins.catalog(key)).ok_or("models are unavailable")?;
        Ok(catalog.available_models().into_iter().map(model_summary).collect())
    }

    async fn models_list(&self, types: &[String]) -> Result<Vec<ModelSummary>, String> {
        let catalog = self.location.as_deref().and_then(|key| self.app.plugins.catalog(key)).ok_or("models are unavailable")?;
        Ok(catalog.available_models_of(types).into_iter().map(model_summary).collect())
    }

    async fn generate_image(&self, request: Value) -> Result<Value, String> {
        let engine = self.engine.as_ref().and_then(std::sync::Weak::upgrade).ok_or("image generation is unavailable")?;
        let key = self.location.clone().ok_or("image generation is unavailable")?;
        engine.generate_image(&key, &request).await.map_err(|e| e.to_string())
    }

    async fn providers_list(&self) -> Result<Vec<ProviderSummary>, String> {
        let catalog = self.location.as_deref().and_then(|key| self.app.plugins.catalog(key)).ok_or("providers are unavailable")?;
        Ok(catalog.available_providers().into_iter().map(|p| ProviderSummary { id: p.id.clone(), name: p.name.clone() }).collect())
    }

    async fn fleet_devices(&self) -> Result<Vec<FleetDevice>, String> {
        // The binary that links `rally-connect` installs a reader over the snapshot its own fleet
        // fetch already keeps. An unset hook is an empty fleet.
        match self.app.fleet_devices.get() {
            Some(read) => Ok(read().await),
            None => Ok(Vec::new()),
        }
    }

    async fn agent_resolve(&self, name: &str) -> Result<Option<AgentSummary>, String> {
        let agents = self.app.agents.read();
        Ok(agents.items.get(name).map(|a| AgentSummary {
            id: a.id.clone(),
            name: a.name.clone(),
            mode: serde_json::to_value(a.mode).unwrap().as_str().unwrap_or("primary").to_string(),
            hidden: a.hidden,
            description: a.description.clone(),
            model: a.model.clone(),
        }))
    }
}

/// The absolute paths `session_id` currently holds live claims on, read from rally's own kv.
pub(crate) fn claims_for_host(app: &crate::app::App, root: &str, session_id: &str) -> Vec<String> {
    let now = rally_schema::id::now_ms();
    let mut out = Vec::new();
    let Ok((records, _)) = app.db.kv_scan(&format!("subagent-claim:{root}:"), None, Some(1000)) else { return out };
    for (key, value) in records {
        let path = key.rsplit_once(':').map(|(_, p)| p).unwrap_or(&key).to_string();
        let Some(claim) = serde_json::from_value::<rally_tools::tools::subagent_control::Claim>(value).ok() else { continue };
        if claim.session_id == session_id && claim.expires > now {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Phase D completion extras, read from the child's own kv records and worktree. Returns
/// `Task branch: …`, `Claimed paths: …` and `Diffstat: …` lines ready for `<subagent>`.
pub(crate) async fn task_notice_extras(app: &crate::app::App, child_session_id: &str) -> String {
    let Some(session) = app.db.session_get(child_session_id).ok().flatten() else { return String::new() };
    let root = {
        let mut current = child_session_id.to_string();
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(current.clone()) { break None; }
            match app.db.session_get(&current).ok().flatten() {
                Some(s) => match s.parent_id {
                    Some(parent) => current = parent,
                    None => break Some(current),
                },
                None => break None,
            }
        }
    };
    let Some(root) = root else { return String::new() };
    // Find the task record whose directory is this child's location. Only task children have one.
    let branch = app
        .db
        .kv_scan(&format!("subagent-task:{root}:"), None, Some(1000))
        .ok()
        .and_then(|(records, _)| {
            records.into_iter().find_map(|(_, value)| {
                let matches = value.get("directory").and_then(Value::as_str) == Some(session.location.directory.as_str());
                matches.then(|| value.get("branch").and_then(Value::as_str).unwrap_or_default().to_string())
            })
        });
    let claims = claims_for_host(app, &root, child_session_id);
    let diffstat = crate::job::task_diffstat(app, child_session_id).await;
    crate::job::task_extras(branch.as_deref(), &claims, &diffstat)
}

fn task_key(root: &str, task: &str) -> String {
    format!("subagent-task:{root}:{task}")
}

fn claim_key(root: &str, path: &str) -> String {
    format!("subagent-claim:{root}:{path}")
}

/// The ancestor at depth 0: claims and task worktrees are keyed by the root, not the caller, so
/// every agent in one tree sees the same records.
impl CoreHost {
    pub(crate) async fn root_session(&self, session_id: &str) -> Option<String> {
        let mut current = session_id.to_string();
        let mut seen = std::collections::HashSet::new();
        while seen.insert(current.clone()) {
            let session = self.app.db.session_get(&current).ok().flatten()?;
            match session.parent_id {
                Some(parent) => current = parent,
                None => return Some(current),
            }
        }
        None
    }
}

/// Read `experimental.subagent_claim_enforce` from the session location's own configuration files.
/// The config schema declares it; this direct read is used because the normalization step is not
/// part of this phase's owned files. Later documents win, rally's own names last.
fn claim_enforce(app: &crate::app::App, session_id: &str) -> bool {
    let Some(session) = app.db.session_get(session_id).ok().flatten() else { return false };
    let directory = std::path::Path::new(&session.location.directory);
    let mut value = false;
    for name in ["opencode.json", "opencode.jsonc", "rally.json", "rally.jsonc"] {
        let Ok(text) = std::fs::read_to_string(directory.join(name)) else { continue };
        let Ok(json) = rally_util::jsonc::parse(&text) else { continue };
        if let Some(flag) = json.get("experimental").and_then(|e| e.get("subagent_claim_enforce")).and_then(Value::as_bool) {
            value = flag;
        }
    }
    value
}

/// A catalog model as the `opencode_models` tool lists it.
fn model_summary(model: &rally_ai::catalog::ModelInfo) -> ModelSummary {
    ModelSummary {
        provider_id: model.provider_id.clone(),
        id: model.id.clone(),
        name: model.name.clone(),
        family: model.family.clone(),
        released: model.time.released,
        variants: model.variants.iter().map(|v| v.id.clone()).collect(),
        cost: serde_json::to_value(&model.cost).unwrap_or(Value::Array(vec![])),
        status: serde_json::to_value(model.status).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "active".into()),
        input: model.capabilities.input.clone(),
    }
}
