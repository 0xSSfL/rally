//! The session runner (`core/session/runner/llm.ts`, `context.ts`, `model-request.ts`) and the
//! execution driver (`core/session/execution.ts`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

use rally_ai::types::{ContentPart, GenerationOptions, HttpOptions, Message as LlmMessage, ToolChoice, ToolDefinition, ToolEntry};
use rally_ai::{Client, LLMRequest};
use rally_schema::event::{InterruptReason, SessionEvent};
use rally_schema::message::{CompactionStatus, ToolState};
use rally_schema::types::{Effect, Metadata, ModelRef, SessionError, SessionInfo};
use rally_schema::Message;
use rally_tools::tool::{DefinitionContext, ToolConfig, ToolContext, ToolErrorKind};
use rally_tools::{Registry, Snapshot};

use crate::agent::{Agent, Agents};
use crate::app::App;
use crate::bus::{Bus, Durable1};
use crate::coordinator::{DrainError, Driver, Exit, Reason};
use crate::inbox::{self, Scope};
use crate::instructions::{self, Source};
use crate::location::Location;
use crate::models::Models;
use crate::permission::evaluate;
use crate::retry::{Policy, MAX_STEPS_PROMPT};
use crate::health;
use crate::router::{self, Reason as RouterReason, Router, Switch};
use crate::step::{self, Outcome, StepError, ToolCall, ToolRun, ToolRunner};

pub const CONTINUE_AFTER_OUTPUT_LIMIT: &str = "Your last response hit the output token limit (stop reason: length). Do not apologize, recap, or repeat yourself. Break the remaining work into smaller pieces.";

/// Synthetic instruction after a step that ended with no visible text (reasoning/tool output
/// only): one bounded chance to produce the final answer the user is waiting for.
pub const FINAL_ANSWER_PROMPT: &str = "Your last response contained no visible answer for the user (reasoning and tool output are not shown as your reply). Do not call any tools. Reply now with your final answer in visible text: what you did, what you found, and the result or next step.";

/// Whether the router's configuration problem has already been announced. Process-wide on purpose:
/// the config is read from disk each turn, so without this a single typo would be repeated in every
/// session's transcript forever.
static POLICY_WARNED: AtomicBool = AtomicBool::new(false);

/// What preflight decided for this attempt (see `Engine::router_preflight`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preflight {
    /// Run the step as loaded.
    Proceed,
    /// The model/account changed (or a reset wait elapsed): reload context, re-check.
    Reload,
    /// The owner pressed Retry now during a queued wait: reload, then run without
    /// re-queueing behind the same cooldown once.
    ManualResume,
}

pub struct Engine {
    pub app: Arc<App>,
    pub models: Models,
    pub client: Client,
    pub registry: Registry,
    pub shell: Arc<rally_tools::shell::service::ShellService>,
    locations: Mutex<HashMap<String, Arc<Location>>>,
    /// Bumped by `close_location`: a load that started before the
    /// close must not re-insert its stale location afterwards.
    location_generations: Mutex<HashMap<String, u64>>,
    snapshots: Mutex<HashMap<String, Arc<rally_git::Snapshots>>>,
    mcps: tokio::sync::Mutex<HashMap<String, Arc<rally_mcp::manager::McpManager>>>,
    titles: Mutex<std::collections::HashSet<String>>,
    /// Config watch task per location directory.
    watches: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// OpenCode Console config task per location directory (polling and `credential.switched`).
    consoles: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// The OpenCode Console skill download in flight per location.
    console_skill_downloads: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// The built-in `opencode.goal` plugin (`/goal`).
    pub goals: crate::goal::Goals,
    /// Background summaries held per session (`compaction.background`).
    pub(crate) precomputed: Mutex<HashMap<String, crate::compaction::Precomputed>>,
    /// Automations (`features.automations`, on by default).
    pub automations: Arc<crate::automation::Automations>,
    /// Tools tests register in every location after the built-ins (a stand-in for a plugin's tool transform).
    #[doc(hidden)]
    pub extra_tools: Mutex<Vec<Arc<dyn rally_tools::Tool>>>,
    me: std::sync::Weak<Engine>,
}

#[derive(Clone)]
pub struct Selected {
    pub session: SessionInfo,
    pub location: Arc<Location>,
    pub agents: Agents,
    pub agent: Agent,
    pub permissions: Vec<rally_schema::types::PermissionRule>,
    pub snapshot: Snapshot,
    pub sources: Arc<Vec<Source>>,
    pub skills: Vec<rally_config::sources::Skill>,
    pub mcp: Arc<rally_mcp::manager::McpManager>,
    /// Metadata of MCP skills in `skills`, for approval and on-demand loading.
    pub mcp_skills: Arc<crate::skills::McpSkillSet>,
}

#[derive(Clone)]
pub struct Loaded {
    pub sel: Selected,
    pub resolved: rally_ai::catalog::ResolvedModel,
    pub messages: Vec<Message>,
    pub initial: String,
    /// `initial` per instruction source (key, text).
    pub rendered: Vec<(String, String)>,
    /// The web search tool's context/compaction/generate hook: no tool while web search is disabled or policy
    /// removed every provider (2.2.7).
    pub websearch_disabled: bool,
}

/// `SessionRunnerModel.resolve` for a session without a model: the selected agent's configured model (and
/// variant) when it is available, before the default.
pub(crate) fn agent_model(catalog: &rally_ai::catalog::Catalog, agent: &Agent) -> Option<ModelRef> {
    let m = agent.model.as_ref()?;
    catalog
        .available_models()
        .iter()
        .any(|info| info.provider_id == m.provider_id && info.id == m.id)
        .then(|| m.clone())
}

fn agent_not_found(id: &str) -> anyhow::Error {
    crate::errors::StepFailed(SessionError::new("unknown", format!("Agent not found: \"{id}\""))).into()
}

impl Engine {
    pub fn new(app: Arc<App>, services: &rally_tools::tools::Services) -> Arc<Engine> {
        let mut registry = Registry::default();
        rally_tools::tools::register_builtins(&mut registry, services);
        let models = Models::new(app.db.clone(), app.bus.clone(), rally_util::version::CHANNEL, &app.version);
        models.set_plugins(app.plugins.clone());
        models.set_lock_root(app.global.locks());
        app.plugins.add_websearch(services.websearch.clone());
        let automations = crate::automation::Automations::new(&app);
        Arc::new_cyclic(|me| Engine {
            app,
            models,
            client: Client::new(),
            registry,
            shell: services.shell.clone(),
            locations: Mutex::new(HashMap::new()),
            location_generations: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            mcps: tokio::sync::Mutex::new(HashMap::new()),
            titles: Mutex::new(Default::default()),
            watches: Mutex::new(HashMap::new()),
            consoles: Mutex::new(HashMap::new()),
            console_skill_downloads: Mutex::new(HashMap::new()),
            goals: Default::default(),
            precomputed: Mutex::new(HashMap::new()),
            automations: {
                automations.set_engine(me.clone());
                automations
            },
            extra_tools: Mutex::new(Vec::new()),
            me: me.clone(),
        })
    }

    /// Install this engine as the app's execution driver.
    pub fn install(self: &Arc<Self>) {
        let driver: Arc<dyn Driver> = Arc::new(ExecutionDriver { engine: self.clone(), report: Default::default() });
        if self.app.coordinator.set(crate::coordinator::Coordinator::new(driver)).is_ok() {
            crate::plan::spawn(self.app.clone());
            // A connected server's MCP Skills list changed: let the skill list refresh (the next `select`
            // re-reads it) and tell subscribers to refetch.
            let mut skill_events = self.app.bus.subscribe();
            let skill_bus = self.app.bus.clone();
            tokio::spawn(async move {
                loop {
                    match skill_events.recv().await {
                        Ok(event) if event.kind == "mcp.skills.changed" => {
                            skill_bus.publish("skill.updated", serde_json::json!({}), None);
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
            self.goal_spawn();
            // The warming plugin pings through this engine and learns of request ends and deletions from the bus.
            self.app.plugins.warming.set_generator(Arc::new(crate::warming::EngineGenerator(Arc::downgrade(self))));
            self.app.plugins.warming.listen(self.app.bus.subscribe());
            self.app.plugins.set_tool_source(Arc::new(RunnerTools(Arc::downgrade(self))));
            // Plugin MCP transforms changed: reconcile the location's servers.
            let mut changes = self.app.plugins.subscribe_changes();
            let me = Arc::downgrade(self);
            tokio::spawn(async move {
                loop {
                    let change = match changes.recv().await {
                        Ok(c) => c,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    };
                    if change.domain != "mcp" {
                        continue;
                    }
                    let Some(engine) = me.upgrade() else { break };
                    let Some(location) = engine.locations.lock().get(&change.key).cloned() else { continue };
                    let key = location.directory.display().to_string();
                    let mcp = engine.mcps.lock().await.get(&key).cloned();
                    if let Some(mcp) = mcp {
                        mcp.set_servers(crate::mcp::servers(&engine.app.plugins, &location).await).await;
                    }
                }
            });
            // Hourly retention sweeps (`tool-output.ts`, `shell.ts`).
            let data = self.app.global.data.clone();
            let shell = Arc::downgrade(&self.shell);
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
                loop {
                    tick.tick().await;
                    let d = data.clone();
                    let _ = tokio::task::spawn_blocking(move || rally_tools::tool_output::cleanup(&d)).await;
                    // Keeps the files of commands the process daemon still runs.
                    let Some(shell) = shell.upgrade() else { return };
                    shell.cleanup_all().await;
                }
            });
        }
    }

    pub async fn location(&self, directory: &str) -> anyhow::Result<Arc<Location>> {
        // Equivalent placements (`/p/`, `/p//`) share one location (`LocationServiceMap.canonical`).
        let directory = &crate::location::canonical_directory(directory);
        if let Some(l) = self.locations.lock().get(directory).cloned() {
            return Ok(l);
        }
        let generation = self
            .location_generations
            .lock()
            .get(directory)
            .copied()
            .unwrap_or(0);
        // `FileSystem.node` refuses to build a Location for a directory that is gone (a session whose folder was
        // deleted still admits input since 2.2.7, and its execution then fails with this).
        if !std::path::Path::new(directory).is_dir() {
            // `LocationLifecycle` still builds alongside it and records the project's activity: the Location
            // resolves the project without persisting it, and an existing row is touched and announced.
            let project = crate::project::resolve(std::path::Path::new(directory)).await;
            let at = rally_schema::types::LocationRef { directory: directory.to_string(), workspace_id: None };
            crate::project::activate(&self.app.bus, &self.app.project_activity, &project.id, Some(at));
            anyhow::bail!("Directory not found: {directory}");
        }
        // The OpenCode Console plugin loads the workspace config before the location's config is first read.
        self.console_refresh(directory).await;
        let loc = Arc::new(Location::load_with(&self.app.global, &self.app.bus, std::path::Path::new(directory), self.app.wellknown.get().cloned()).await?);
        loc.fetch_instructions(None).await;
        crate::reference::refresh(&self.app, crate::reference::list(&loc, &self.app.global));
        let (loc, inserted) = {
            let mut locations = self.locations.lock();
            // A concurrent load may have won; keep one location per key.
            // A close during our load invalidates it: never re-insert
            // or activate the stale location.
            let stale = self
                .location_generations
                .lock()
                .get(directory)
                .copied()
                .unwrap_or(0)
                != generation;
            match locations.get(directory) {
                Some(existing) => (existing.clone(), false),
                None if stale => (loc, false),
                None => {
                    locations.insert(directory.to_string(), loc.clone());
                    (loc, true)
                }
            }
        };
        if self
            .location_generations
            .lock()
            .get(directory)
            .copied()
            .unwrap_or(0)
            != generation
            && !inserted
        {
            // Closed while loading and no fresh location replaced it:
            // fail so the caller rebuilds under current state.
            anyhow::bail!("location invalidated during boot");
        }
        self.app.plugins.ensure(&loc);
        // The goal plugin's activation pauses goals an earlier process left active.
        if inserted && self.app.plugins.builtin_enabled(&loc.key, crate::goal::PLUGIN_ID) {
            self.goal_scan();
        }
        self.watch(directory, &loc);
        self.console_watch(directory);
        self.console_skills(directory);
        // Part of the location's boot: its burst announces the artifact providers.
        self.console_features(directory, false).await;
        Ok(loc)
    }

    /// `OpencodePlugin.load` + `publish`: load the location's OpenCode Console config, store it as the location's
    /// integration document and offer the Console web search when the workspace selected it. True when the document
    /// changed (the location's config must reload).
    pub async fn console_refresh(&self, directory: &str) -> bool {
        let integrations = self.models.prepared_integrations(directory).await;
        let previous = crate::console_config::snapshot(directory);
        let user_agent = format!("opencode/{}/{}/{}", rally_util::version::CHANNEL, self.app.version, rally_util::version::ARTIFACT);
        let http: Arc<dyn crate::usage_limits::Http> = Arc::new(crate::usage_limits::ReqwestHttp::default());
        let next = crate::console_config::load(&integrations, http, &user_agent, &previous).await;
        if let Some(websearch) = self.app.plugins.websearch_for(directory) {
            match (&next.connection, next.offers_websearch()) {
                (Some(connection), true) => websearch
                    .add_provider(crate::console_config::websearch_provider_for(integrations.clone(), connection.clone())),
                _ => websearch.remove_provider(crate::console_config::WEBSEARCH_ID),
            }
        }
        crate::console_config::publish(directory, next)
    }

    /// `syncInstructionsAndSkills`: the workspace's skills download in the background, so startup and config
    /// changes never wait on them; the current ones stay until the download replaces them. A newer download
    /// replaces one still in flight. Skills apply only while the location holds the Console document unchanged
    /// (managed `integration.use: deny` withholds them).
    fn console_skills(&self, directory: &str) {
        let snapshot = crate::console_config::snapshot(directory);
        let entries = self.locations.lock().get(directory).map(|l| l.entries.clone());
        let allowed = entries.is_some_and(|entries| snapshot.allowed(&entries));
        let me = self.me.clone();
        let key = directory.to_string();
        let task = tokio::spawn(async move {
            let Some(engine) = me.upgrade() else { return };
            let changed = match (&snapshot.connection, allowed) {
                (Some(connection), true) => {
                    let integrations = engine.models.prepared_integrations(&key).await;
                    match crate::console_config::load_skills(&integrations, connection, &snapshot.skills).await {
                        Some(items) => crate::console_config::set_skills(&key, snapshot.owner(), items),
                        // A failed load keeps the skills already shown.
                        None => false,
                    }
                }
                _ => crate::console_config::clear_skills(&key),
            };
            if changed && engine.app.plugins.domain_changed(&key, "skill").await {
                engine.app.bus.publish("skill.updated", serde_json::json!({}), Some(rally_schema::types::LocationRef { directory: key, workspace_id: None }));
            }
        });
        if let Some(previous) = self.console_skill_downloads.lock().insert(directory.to_string(), task) {
            previous.abort();
        }
    }

    // --- a session's account -------------------------------------------------------------------

    /// The integration a session's provider belongs to: its model's provider through the location's
    /// catalog, else the config's default model, else the first available text model (the same order
    /// `resolve_for_session` picks in). `None` when nothing is selected yet.
    async fn session_integration(&self, session: &SessionInfo) -> Option<String> {
        let loc = self.location(&session.location.directory).await.ok()?;
        let catalog = self.models.catalog_at(&loc.entries, Some(&loc.key)).await.ok()?;
        let carried = crate::turn_config::turn_model(&session.id);
        let picked = session.model.as_ref().or(carried.as_ref()).map(|m| m.provider_id.clone()).or_else(|| {
            let model = catalog.select(None)?;
            Some(model.provider_id.clone())
        });
        picked.map(|provider| catalog.integration_id(&provider))
    }

    /// [`SessionInfo`] with `account` projected from the session's binding (`session.account` shows
    /// the credential the next turn spends, not the integration's interactive default).
    pub async fn session_info(&self, session_id: &str) -> anyhow::Result<Option<SessionInfo>> {
        let Some(mut session) = self.app.db.session_get(session_id)? else { return Ok(None) };
        session.account = self.session_account(session_id).await;
        Ok(Some(session))
    }

    /// The one-shot rewrite of plain-label bindings to `{id,label}`, run by `serve` on first open
    /// (see `Models::migrate_account_bindings`): a failure is logged, never fatal to the server.
    pub async fn migrate_account_bindings(&self) {
        match self.models.migrate_account_bindings().await {
            Ok(report) if report.rewritten > 0 || !report.orphaned.is_empty() => {
                tracing::info!(rewritten = report.rewritten, orphaned = ?report.orphaned, "credential bindings migrated");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "credential binding migration failed"),
        }
    }

    /// The session's account for its current provider's integration, resolved through the session's
    /// location registry.
    pub async fn session_account(&self, session_id: &str) -> Option<rally_schema::types::SessionAccount> {
        let session = self.app.db.session_get(session_id).ok().flatten()?;
        let integration = self.session_integration(&session).await?;
        self.models.project_account(Some(&session.location.directory), session_id, &integration).await
    }

    /// `session.account`: moves `session_id` to the saved credential `credential_id`, which must
    /// belong to the session's provider integration. The binding is rewritten by credential id (so
    /// it survives a rename); `session.updated` is emitted because the session's account changed.
    pub async fn session_account_switch(&self, session_id: &str, credential_id: &str) -> anyhow::Result<()> {
        let session = self.app.db.session_get(session_id)?.ok_or_else(|| anyhow::anyhow!("Session not found: {session_id}"))?;
        let integration = self
            .session_integration(&session)
            .await
            .ok_or_else(|| anyhow::anyhow!("session has no provider yet; choose a model first"))?;
        let integrations = self.models.integrations_for(Some(&session.location.directory));
        let Some(row) = integrations.store().list(&integration).await?.into_iter().find(|row| row.id == credential_id) else {
            anyhow::bail!("credential {credential_id} does not belong to {integration}");
        };
        if self.models.account_binding_entry(session_id, &integration).as_ref().and_then(|b| b.id.as_deref()) != Some(row.id.as_str()) {
            self.models.bind_account_id(session_id, &integration, &row.id, &row.label)?;
            self.app
                .bus
                .publish_session_ephemeral(session_id, "session.updated", serde_json::json!({ "sessionID": session_id }));
        }
        Ok(())
    }

    /// `syncWatches` and `artifacts.sync`: the Console's event watches run while the location holds the Console
    /// document unchanged, the config says the workspace has watches and the `console_watches` flag is on; the
    /// `console` artifact provider is offered while the config says the member may share artifacts (and promises
    /// comment wakes while watches run). Both stop when that no longer holds. `announce`: a change of the artifact
    /// providers announces itself (`artifact.updated`); a booting location's burst announces them instead.
    async fn console_features(&self, directory: &str, announce: bool) {
        use crate::console_config::{self, PLUGIN_ID};
        let snapshot = console_config::snapshot(directory);
        let Some(location) = self.locations.lock().get(directory).cloned() else { return };
        let allowed = self.app.plugins.builtin_enabled(directory, PLUGIN_ID) && snapshot.allowed(&location.entries);
        let watching = allowed && snapshot.watches && rally_config::flag::enabled(&location.entries, "console_watches");
        let user_agent = format!("opencode/{}/{}/{}", rally_util::version::CHANNEL, self.app.version, rally_util::version::ARTIFACT);
        let connection = snapshot.connection.clone().filter(|_| allowed);
        // Signed out, or the Console document withheld: nothing runs, and no credential is looked up.
        if connection.is_none() && !crate::console_watches::active(directory) && crate::console_artifacts::offered(directory).is_none() {
            return;
        }
        let integrations = self.models.prepared_integrations(directory).await;
        match (watching, &connection) {
            (true, Some(connection)) => match self.console_of(&integrations, connection).await {
                Ok(console) => {
                    let host = crate::console_watches::AppHost::new(&self.app, user_agent.clone());
                    crate::console_watches::sync(directory, console, host);
                }
                Err(cause) => tracing::warn!(%cause, "failed to start Console event watches"),
            },
            _ => {
                let host = crate::console_watches::AppHost::new(&self.app, user_agent.clone());
                crate::console_watches::sync(directory, None, host);
            }
        }
        let offered = connection.filter(|_| allowed && snapshot.artifacts).map(|connection| crate::console_artifacts::Current {
            connection,
            wakes: watching,
            integrations: integrations.clone(),
            user_agent,
        });
        if crate::console_artifacts::sync(directory, offered) && announce && self.app.plugins.domain_changed(directory, "artifact").await {
            let at = rally_schema::types::LocationRef { directory: directory.to_string(), workspace_id: None };
            self.app.bus.publish("artifact.updated", serde_json::json!({}), Some(at));
        }
    }

    /// The Console workspace a connection signed in to, for its event watches: `None` when the connection has no
    /// credential of its own. Every request resolves the credential again, so a refreshed token is the one sent.
    async fn console_of(
        &self,
        integrations: &Arc<rally_ai::credentials::integration::Integrations>,
        connection: &rally_ai::credentials::integration::ConnectionInfo,
    ) -> Result<Option<crate::console_watches::Console>, String> {
        use rally_ai::credentials::CredentialValue;
        use rally_ai::credentials::flows::console::{credential_headers, server_url};
        let credential = integrations.resolve(connection).await.map_err(|e| e.to_string())?;
        let credential = match credential {
            Some(c) if !matches!(c, CredentialValue::External { .. }) => c,
            _ => return Ok(None),
        };
        let server = rally_tools::websearch::normalize_server(&server_url(&credential))?;
        let key = crate::console_config::workspace_key(connection, &credential);
        let (integrations, connection) = (integrations.clone(), connection.clone());
        let headers: crate::console_watches::HeadersFn = Arc::new(move || {
            let (integrations, connection) = (integrations.clone(), connection.clone());
            Box::pin(async move {
                match integrations.resolve(&connection).await.map_err(|e| e.to_string())? {
                    Some(c) if !matches!(c, CredentialValue::External { .. }) => Ok(credential_headers(&c)),
                    _ => Err("OpenCode Console is not connected".to_string()),
                }
            })
        });
        Ok(Some(crate::console_watches::Console { key, server, headers }))
    }

    /// Check the Console config again every minute while signed in, and on every `credential.switched` for
    /// `opencode`; a changed document reloads the location's config.
    fn console_watch(&self, directory: &str) {
        let mut consoles = self.consoles.lock();
        if consoles.contains_key(directory) {
            return;
        }
        let mut events = self.app.bus.subscribe();
        let me = self.me.clone();
        let key = directory.to_string();
        consoles.insert(
            directory.to_string(),
            tokio::spawn(async move {
                loop {
                    let connected = crate::console_config::snapshot(&key).connection.is_some();
                    tokio::select! {
                        _ = tokio::time::sleep(crate::console_config::POLL), if connected => {}
                        event = events.recv() => match event {
                            Ok(event)
                                if event.kind == "credential.switched"
                                    && event.data.get("integrationID").and_then(serde_json::Value::as_str) == Some(crate::console_config::INTEGRATION_ID) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                            _ => continue,
                        },
                    }
                    let Some(engine) = me.upgrade() else { return };
                    let reloaded = engine.console_refresh(&key).await;
                    if reloaded && let Err(error) = engine.reload_location(&key).await {
                        tracing::error!(directory = %key, error = %error, "failed to reload config");
                    }
                    engine.console_skills(&key);
                    // A changed document reloads the location, whose plugins announce their artifact providers again.
                    engine.console_features(&key, !reloaded).await;
                }
            }),
        );
    }

    /// Watch the location's config sources; changes (debounced) reload it.
    fn watch(&self, directory: &str, location: &Location) {
        if rally_config::discovery::filewatcher_disabled() || self.watches.lock().contains_key(directory) {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut watch = match crate::config_watch::ConfigWatch::new(tx) {
            Ok(w) => w,
            Err(error) => {
                tracing::warn!(error = %error, "config watcher unavailable");
                return;
            }
        };
        watch.reconcile(location.sources.watch_plan());
        let me = self.me.clone();
        let key = directory.to_string();
        let handle = tokio::spawn(async move {
            while crate::config_watch::debounced(&mut rx).await.is_some() {
                let Some(engine) = me.upgrade() else { break };
                match engine.reload_location(&key).await {
                    Ok(location) => watch.reconcile(location.sources.watch_plan()),
                    Err(error) => tracing::error!(directory = %key, error = %error, "failed to reload config"),
                }
            }
        });
        self.watches.lock().insert(directory.to_string(), handle);
    }

    /// A location scope closed (`location.shutdown`): reject its pending permissions, cancel its forms (including
    /// MCP elicitations of its servers), shut its MCP servers down and drop the cached location.
    pub async fn close_location(&self, directory: &str) {
        let directory = crate::location::canonical_directory(directory);
        let directory = directory.as_str();
        *self
            .location_generations
            .lock()
            .entry(directory.to_string())
            .or_default() += 1;
        let location = self.locations.lock().remove(directory);
        // Mark it closed before rejecting its interactions, so a step whose permission ask or question is
        // cancelled here sees the shutdown (and continues on a fresh load) rather than a user decline.
        if let Some(l) = &location {
            l.mark_closed();
        }
        if let Some(handle) = self.watches.lock().remove(directory) {
            handle.abort();
        }
        if let Some(handle) = self.consoles.lock().remove(directory) {
            handle.abort();
        }
        crate::console_config::forget(directory);
        crate::console_artifacts::sync(directory, None);
        crate::console_watches::sync(directory, None, crate::console_watches::AppHost::new(&self.app, String::new()));
        let canonical = location.as_ref().map(|l| l.directory.display().to_string()).unwrap_or_else(|| directory.to_string());
        let in_location = |session: &str| {
            self.app.sessions.get(session).is_ok_and(|s| {
                let at = crate::location::canonical_directory(&s.location.directory);
                at == directory || s.location.directory == canonical
            })
        };
        self.app.permissions.reject_where(in_location);
        self.app.forms.cancel_where(in_location);
        self.cancel_precomputed(in_location);
        self.app.model_transport.close_where(in_location);
        let mcp = self.mcps.lock().await.remove(&canonical);
        if let Some(mcp) = mcp {
            mcp.shutdown().await;
        }
        self.app.plugins.close(directory).await;
        self.models.close_location(directory);
    }

    /// `Config.reload()`: re-run discovery and load; when the entries or compatibility roots changed, replace the
    /// cached location, reconfigure its MCP servers and publish `config.updated`.
    /// Keys of the loaded locations.
    pub fn loaded_locations(&self) -> Vec<String> {
        self.locations.lock().keys().cloned().collect()
    }

    pub async fn reload_location(&self, directory: &str) -> anyhow::Result<Arc<Location>> {
        let previous = self.locations.lock().get(directory).cloned();
        let next = Location::load_with(&self.app.global, &self.app.bus, std::path::Path::new(directory), self.app.wellknown.get().cloned()).await?;
        if let Some(previous) = &previous
            && previous.entries == next.entries
            && previous.sources.compatibility() == next.sources.compatibility()
        {
            return Ok(previous.clone());
        }
        let next = Arc::new(next);
        // Configured instruction URLs are fetched again on every config update.
        next.fetch_instructions(previous.as_deref()).await;
        crate::reference::refresh(&self.app, crate::reference::list(&next, &self.app.global));
        self.locations.lock().insert(directory.to_string(), next.clone());
        self.app.plugins.ensure_reload(&next);
        let key = next.directory.display().to_string();
        let mcp = self.mcps.lock().await.get(&key).cloned();
        if let Some(mcp) = mcp {
            mcp.set_servers(crate::mcp::servers(&self.app.plugins, &next).await).await;
        }
        self.app.bus.publish(
            "config.updated",
            serde_json::json!({}),
            Some(rally_schema::types::LocationRef { directory: directory.to_string(), workspace_id: None }),
        );
        Ok(next)
    }

    /// The MCP manager for a location (started lazily, events forwarded to the bus).
    pub async fn mcp(&self, location: &Location) -> Arc<rally_mcp::manager::McpManager> {
        let key = location.directory.display().to_string();
        let mut mcps = self.mcps.lock().await;
        if let Some(m) = mcps.get(&key) {
            return m.clone();
        }
        // The manager publishes on the bus as it goes, like upstream's MCP service, so its startup
        // statuses come before what the location boot publishes next.
        let bus = self.app.bus.clone();
        let loc = rally_schema::types::LocationRef { directory: key.clone(), workspace_id: None };
        let sink: rally_mcp::manager::EventSink = Arc::new(move |ev: &rally_mcp::types::McpEvent| {
            bus.publish(ev.event_type(), ev.payload(), Some(loc.clone()));
        });
        let m = crate::mcp::manager(self.models.credential_store(), self.app.global.locks(), &self.app.forms, location, &self.app.version, &self.app.plugins, &self.app.mcp_pool, sink).await;
        // `Credential.Event.Switched` for a server's integration (an OAuth login through the
        // integration API) brings that server back online with the new credential.
        let mut events = self.app.bus.subscribe();
        let manager = Arc::downgrade(&m);
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                };
                if event.kind != "credential.switched" {
                    continue;
                }
                let Some(id) = event.data.get("integrationID").and_then(serde_json::Value::as_str) else { continue };
                let Some(manager) = manager.upgrade() else { return };
                if manager.servers().iter().any(|s| s.integration_id.as_deref() == Some(id)) {
                    manager.credential_switched(id).await;
                }
            }
        });
        mcps.insert(key, m.clone());
        m
    }

    /// Git snapshots for a session location (`Snapshot` service), honoring `snapshots: false`.
    pub fn snapshotter(&self, loaded: &Loaded) -> Option<Arc<dyn step::Snapshotter>> {
        if rally_config::fold::snapshots(&loaded.sel.location.entries) == Some(false) {
            return None;
        }
        let project = &loaded.sel.location.project;
        if !matches!(project.vcs, Some(crate::project::Vcs::Git { .. })) {
            return None;
        }
        let dir = loaded.sel.session.location.directory.clone();
        let snaps = self
            .snapshots
            .lock()
            .entry(dir.clone())
            .or_insert_with(|| {
                Arc::new(rally_git::Snapshots::new(
                    rally_git::Git::new(),
                    rally_git::snapshot::SnapshotLocation {
                        data: self.app.global.data.clone(),
                        project_id: project.id.clone(),
                        project_directory: project.directory.clone(),
                        directory: PathBuf::from(&dir),
                        vcs: Some("git".into()),
                    },
                ))
            })
            .clone();
        Some(Arc::new(GitSnapshots(snaps)))
    }

    pub fn invalidate_locations(&self) {
        self.locations.lock().clear();
    }

    /// `context.select`
    pub async fn select(&self, session_id: &str) -> anyhow::Result<Selected> {
        let session = self.app.sessions.get(session_id)?;
        let location = self.location(&session.location.directory).await?;
        self.app.plugins.await_activation(&location.key).await;
        let agents = self.app.plugins.agents(&location, &self.app.global.home).await;
        *self.app.agents.write() = agents.clone();
        let agent_id = session.agent.clone();
        let agent = agents.select(agent_id.as_deref()).cloned().ok_or_else(|| agent_not_found(agent_id.as_deref().unwrap_or("build")))?;
        let permissions = crate::permission::merge(&[&agent.permissions, session.permissions.as_deref().unwrap_or(&[])]);
        let mcp = self.mcp(&location).await;
        // `mcpTools.flush`: give servers still connecting up to 2 s from when they began, then list what is connected.
        mcp.flush().await;
        let registry = self.artifact_registry(&location, self.base_registry(&location, &mcp).await).await;
        let registry = self.post_registry(&location.key, self.app.plugins.tools(&location.key, registry).await);
        let snapshot = registry.snapshot(&permissions);
        let skills = self.app.plugins.skills(&location, &self.app.global, &self.app.version).await;
        // Skills listed by connected MCP servers join the directory/HTTP ones. The flag gates the whole feature,
        // including the handshake capability (set in `crate::mcp::manager`).
        let mcp_skills = if rally_config::flag::enabled(&location.entries, "mcp_skills") {
            crate::skills::listed_mcp_skills(mcp.skills().await)
        } else {
            crate::skills::McpSkillSet::default()
        };
        let servers_with_skills: Vec<String> = {
            use std::collections::HashSet;
            mcp_skills.origins.values().map(|s| s.server.clone()).collect::<HashSet<_>>().into_iter().collect()
        };
        let skills = crate::skills::with_mcp(skills, &mcp_skills);
        let mut sources = self.sources(&session, &location, &permissions, &skills)?;
        // The selected agent's instructions change whenever the user switches agents, so this source comes last
        // and every other source keeps its cached hash.
        sources.push(instructions::agent_source(&agent));
        // MCP guidance comes first ("most to least shared"). A server that offers skills says what it needs in them.
        let summaries =
            instructions::mcp_summaries_with_servers(mcp.instructions(), &mcp.tools(), &permissions, &servers_with_skills);
        sources.insert(0, instructions::mcp_source(summaries));
        let references = self.app.plugins.references(&location, &self.app.global).await;
        sources.insert(1, crate::reference::source(&references));
        // CodeMode catalog is the most shared source.
        sources.insert(0, crate::codemode::instruction_source(&snapshot));
        Ok(Selected {
            session,
            location,
            agents,
            agent,
            permissions,
            snapshot,
            sources: Arc::new(sources),
            skills,
            mcp,
            mcp_skills: Arc::new(mcp_skills),
        })
    }

    /// The tools the `post` built-in plugins register after the configured plugins' transforms: the
    /// browser plugin's `browser.*` tools.
    pub fn post_registry(&self, key: &str, mut registry: Registry) -> Registry {
        if self.app.plugins.builtin_enabled(key, crate::browser::PLUGIN_ID) {
            crate::browser::tools::register(&mut registry, &self.app.plugins.browsers, key);
        }
        registry
    }

    /// `registry` with the `opencode.tool.artifact` tools where `features.artifacts` is on (the default) (their
    /// description names the location's artifact providers, which plugins transform).
    pub async fn artifact_registry(&self, location: &Arc<Location>, mut registry: Registry) -> Registry {
        if !self.app.plugins.builtin_enabled(&location.key, crate::artifact::tools::PLUGIN_ID) {
            return registry;
        }
        let tools = crate::artifact::tools::tools(&self.app, location).await;
        crate::artifact::tools::insert(&mut registry, tools);
        registry
    }

    /// Why OpenAI image generation is unavailable at `key` (ChatGPT token sharing cannot generate images),
    /// when it is: the image tool stays registered carrying this reason instead of silently vanishing.
    fn image_unavailable(&self, key: &str) -> Option<String> {
        use rally_ai::catalog::openai::{CHATGPT_PLUGIN_ID, SignIn, TOKEN_SHARING_IMAGE_MESSAGE};
        (self.app.plugins.builtin_enabled(key, CHATGPT_PLUGIN_ID)
            && matches!(self.app.plugins.openai.get(key), SignIn::TokenSharing { .. }))
        .then(|| TOKEN_SHARING_IMAGE_MESSAGE.to_string())
    }

    /// The native tool registry of a location: built-ins plus its MCP tools.
    pub async fn base_registry(&self, location: &Location, mcp: &Arc<rally_mcp::manager::McpManager>) -> Registry {
        let key = location.key.as_str();
        let mut registry = self.registry.clone();
        // `opencode.tool.todo` adds `todowrite` only while the `todo` flag is on (`Flag.enabled("todo")`).
        if !rally_config::flag::enabled(&location.entries, "todo") {
            registry.remove(rally_tools::tools::todo::NAME);
        }
        // `opencode.tool.image-generate` registers its tool only while an image model is available — or, under
        // ChatGPT token sharing, while it can explain why OpenAI's image models are not (the catalog build
        // above loads that sign-in state). It is on by default; `experimental.image_generate: false` is still
        // honored for configs from when it was opt-in.
        let image_models = match self.models.catalog_at(&location.entries, Some(key)).await {
            Ok(catalog) => !catalog.available_models_of(&["image".to_string()]).is_empty(),
            Err(_) => false,
        };
        let image_off = matches!(rally_config::fold::image_generate(&location.entries), Some(rally_config::schema::ImageGenerate::Enabled(false)));
        if (!image_models && self.image_unavailable(key).is_none()) || image_off {
            registry.remove(rally_tools::tools::image_generate::NAME);
        }
        // Built-in tool plugins removed by configuration (`-opencode.tool.read`, `-*`, ...).
        if let Some(enabled) = self.app.plugins.enabled(key) {
            for (id, tool) in registry.list() {
                if crate::plugins::tool_plugin(tool.as_ref()).is_some_and(|p| !enabled.iter().any(|e| e == p)) {
                    registry.remove(&id);
                }
            }
        }
        // `opencode.tool.automation` adds its tools only while `features.automations` is on (the default).
        if crate::automation::settings_of(&location.entries).enabled
            && self.app.plugins.enabled(key).is_none_or(|enabled| enabled.iter().any(|e| e == crate::automation::PLUGIN_ID))
        {
            crate::plugins::insert_tools(&mut registry, crate::automation::PLUGIN_ID, crate::automation::tools::tools(&self.automations));
        }
        // `opencode.tools.mcp-events` adds `watch_mcp_event` only while the `mcp_events` flag is on.
        if rally_config::flag::enabled(&location.entries, "mcp_events")
            && self.app.plugins.enabled(key).is_none_or(|enabled| enabled.iter().any(|e| e == crate::mcp_events::PLUGIN_ID))
        {
            let tool: Arc<dyn rally_tools::Tool> = crate::mcp_events::WatchMcpEvent::new(self.app.clone(), mcp.clone());
            crate::plugins::insert_tools(&mut registry, crate::mcp_events::PLUGIN_ID, vec![tool]);
        }
        // The OpenCode Console plugin's `console_watch` tools, while the location watches (`opencode-watches.ts`).
        if let Some((namespace, tools)) = crate::console_watches::tools(key) {
            // The provider plugins register before every tool plugin, whose namespaces follow.
            let _ = registry.insert_namespace(0, namespace);
            crate::plugins::insert_tools(&mut registry, crate::console_config::PLUGIN_ID, tools);
        }
        for tool in self.extra_tools.lock().iter() {
            let _ = registry.add(tool.clone());
        }
        for t in mcp.registered_tools() {
            let _ = registry.add(Arc::new(rally_tools::tools::mcp::McpTool::new(rally_tools::tools::mcp::McpToolInfo {
                server: t.server.clone(),
                name: t.name.clone(),
                description: t.description.clone(),
                input_schema: t.input_schema.clone(),
                output_schema: t.output_schema.clone(),
                codemode: t.codemode != Some(false),
            })));
        }
        registry
    }

    fn sources(
        &self,
        session: &SessionInfo,
        location: &Location,
        permissions: &[rally_schema::types::PermissionRule],
        all_skills: &[rally_config::sources::Skill],
    ) -> anyhow::Result<Vec<Source>> {
        let g = &self.app.global;
        let skills: Vec<instructions::SkillSummary> = all_skills
            .iter()
            .filter(|s| evaluate("skill", &s.id, permissions).effect != Effect::Deny)
            .filter(|s| s.autoinvoke != Some(false))
            .filter_map(|s| {
                Some(instructions::SkillSummary { id: s.id.clone(), name: s.name.clone(), description: s.description.clone()? })
            })
            .collect();
        let configured = crate::discovery::configured_sources(&location.entries);
        let remote = location.remote_instructions.lock().clone();
        // The OpenCode Console plugin's workspace instructions (a provider plugin, so its files come before the
        // instruction config plugin's), while the location holds the Console document unchanged.
        let console = crate::console_config::snapshot(&location.key);
        let console = if self.app.plugins.builtin_enabled(&location.key, crate::console_config::PLUGIN_ID) && console.allowed(&location.entries) {
            console.instruction_files()
        } else {
            vec![]
        };
        let discovery = if self.app.plugins.builtin_enabled(&location.key, "opencode.config.instruction") {
            crate::discovery::discover(&crate::discovery::DiscoveryInput {
                directory: std::path::Path::new(&session.location.directory),
                project_directory: &location.project.canonical,
                home: &g.home,
                global_config: &g.config,
                project: rally_config::discovery::Options::from_env().project != Some(false),
                global: true,
                claude: rally_config::discovery::instructions_claude(),
                instructions: &configured,
                remote: &remote,
            })
        } else {
            Some(vec![])
        };
        let discovery = discovery.map(|files| console.into_iter().chain(files).collect());
        let mut list = vec![
            instructions::skill_source(skills),
            instructions::discovery_source(discovery),
            instructions::date_source(),
            instructions::environment_source(
                &session.location.directory,
                &location.project.canonical.display().to_string(),
                matches!(location.project.vcs, Some(crate::project::Vcs::Git { .. })),
                &g.tmp.display().to_string(),
            ),
        ];
        let entries: Vec<(String, Option<String>)> = self.app.db.with(|c| {
            let mut s = c.prepare("SELECT key, value FROM instruction_entry WHERE session_id = ? ORDER BY key")?;
            let r = s.query_map([&session.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect();
            r
        })?;
        for (key, value) in entries {
            list.push(instructions::entry_source(&key, value.and_then(|v| serde_json::from_str(&v).ok())));
        }
        Ok(list)
    }

    /// `context.load`
    pub async fn load(&self, sel: Selected) -> anyhow::Result<Loaded> {
        self.load_for(sel, crate::plugin_request::Kind::Primary).await
    }

    /// `context.load` with the model resolved for a request of `kind` (`resolveModel(session, {kind, agent})`).
    pub async fn load_for(&self, sel: Selected, kind: crate::plugin_request::Kind) -> anyhow::Result<Loaded> {
        // `catalog_for_session`, not `catalog_at`: a turn driven from another machine resolves
        // against the providers *it* carried, for this turn only (see `turn_config`).
        let catalog = self.models.catalog_for_session(&sel.location.entries, Some(&sel.location.key), &sel.session.id).await?;
        let config_model = rally_config::fold::model(&sel.location.entries).map(|m| ModelRef {
            id: m.model.clone(),
            provider_id: m.provider_id.clone(),
            variant: m.variant.clone(),
        });
        let session_model = sel.session.model.clone().or_else(|| agent_model(&catalog, &sel.agent));
        let resolved = self
            .models
            .resolve_for_session(Some(&sel.location.key), &catalog, &sel.session.id, session_model.as_ref(), config_model.as_ref(), kind, &sel.agent.id)
            .await
            .map_err(|e| crate::errors::StepFailed(SessionError::new("provider.no-route", e.to_string())))?;
        let messages = history_for_runner(&self.app.bus, &sel.session.id, &resolved.model_ref())?;
        let rendered = crate::instruction_state::initial_keyed(&self.app.bus, &sel.session.id, &sel.sources)?;
        let initial = crate::instructions::join(&rendered);
        let websearch_disabled = self.websearch_disabled(&sel).await;
        Ok(Loaded { sel, resolved, messages, initial, rendered, websearch_disabled })
    }

    /// `opencode.tool.websearch`'s hook: `websearch.default()` fails with `WebSearch.Disabled`, or there are no
    /// providers (policy can remove every one, and the model shouldn't be offered a tool that can't search).
    async fn websearch_disabled(&self, sel: &Selected) -> bool {
        let Some(websearch) = self.app.plugins.websearch_for(&sel.location.key) else { return false };
        // Unconditional: removing the config pin must clear the stale
        // selection, not leave the previous pin/disabled in force.
        websearch.set_config_selection(crate::plugins::config_websearch_selection(&sel.location.entries));
        matches!(websearch.default_provider().await, Err(rally_tools::websearch::WebSearchError::Disabled))
            || websearch.providers().await.is_empty()
    }

    async fn prepare_context(&self, session_id: &str) -> anyhow::Result<Selected> {
        let sel = self.select(session_id).await?;
        crate::instruction_state::prepare(&self.app.bus, &sel.sources, session_id)?;
        Ok(sel)
    }

    fn definition_context(&self, loaded: &Loaded) -> DefinitionContext {
        let subagents: Vec<rally_tools::tool::SubagentSummary> = loaded
            .sel
            .agents
            .items
            .values()
            .filter(|a| a.mode != crate::agent::Mode::Primary && !a.hidden)
            .filter(|a| evaluate("subagent", &a.id, &loaded.sel.agent.permissions).effect != Effect::Deny)
            .map(|a| rally_tools::tool::SubagentSummary { id: a.id.clone(), description: a.description.clone() })
            .collect();
        DefinitionContext {
            model_id: Some(loaded.resolved.model.id.clone()),
            // The shell tool always describes the compatible shell (core/src/tool/plugin/shell.ts context
            // hook: `description(ShellSelect.name(compatibleShell))`), not only a configured one.
            shell: Some(rally_tools::shell::select::resolve(
                rally_tools::shell::select::Priority::Compat,
                rally_config::fold::shell(&loaded.sel.location.entries),
                Some(&self.app.global.bin),
            )),
            subagents: Some(subagents),
            websearch_disabled: loaded.websearch_disabled,
            research_disabled: self.app.research.exhausted(&loaded.sel.session.id),
            // A lead is a root session (no `parentID`) or a session whose metadata marks it as the
            // root of its own task. There is no `task_root` flag in the schema today; the metadata
            // key is the convention Phase D's task worktree will write (`.rally/team.md` owner).
            session_is_task_root: loaded.sel.session.parent_id.is_none()
                || loaded
                    .sel
                    .session
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("taskOwner").or_else(|| m.get("taskRoot")).or_else(|| m.get("agentTask")))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            image_unavailable: self.image_unavailable(&loaded.sel.location.key),
        }
    }

    /// The tool definitions `estimatePrompt` counts: the snapshot's (`context.tools.definitions`), as
    /// registered, before the session hooks that drop or describe them for a request (the `patch` /
    /// `edit` + `write` swap, the shell's name, the subagent list, a disabled web search), then `execute`.
    pub fn estimate_tools(&self, loaded: &Loaded) -> Vec<ToolEntry> {
        let snapshot = &loaded.sel.snapshot;
        snapshot
            .definitions(&DefinitionContext::default(), crate::codemode::execute_definition(snapshot))
            .into_iter()
            .map(|d| ToolEntry::Tool(ToolDefinition::new(d.name, d.description, d.input_schema)))
            .collect()
    }

    /// Build the primary request (`baseTranscript` + `request.primary`).
    pub fn request(&self, loaded: &Loaded, step_limit: bool) -> (LLMRequest, Vec<String>) {
        let ctx = self.definition_context(loaded);
        let defs = loaded.sel.snapshot.definitions(&ctx, crate::codemode::execute_definition(&loaded.sel.snapshot));
        let names: Vec<String> = defs.iter().map(|d| d.name.clone()).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let model = &loaded.resolved;
        let model_ref = model.model_ref();
        let system = crate::prompt::system_parts(
            loaded.sel.agent.system.as_deref(),
            &name_refs,
            &crate::prompt::ModelIdentity::of(&model.model),
            &loaded.initial,
        );
        let key = model.language_model.route.provider_metadata_key.clone().unwrap_or_else(|| model.language_model.provider.clone());
        let mut messages = crate::lower::to_request_messages(&loaded.messages, &model_ref, Some(&key));
        if step_limit {
            messages.push(LlmMessage::assistant(vec![ContentPart::text(MAX_STEPS_PROMPT)]));
        }
        crate::prompt::unsupported_parts(&mut messages, &model.capabilities().input, &model.model.provider_id);
        crate::prompt::bound_images(&mut messages);
        let mut req = LLMRequest::new(model.language_model.clone());
        req.system = crate::prompt::system_request(system, &loaded.initial, &loaded.rendered);
        req.messages = messages;
        let freeform = model.capabilities().freeform.clone().unwrap_or_default();
        req.tools = defs.into_iter().map(|d| ToolEntry::Tool(request_tool(d, &freeform))).collect();
        if step_limit {
            req.tool_choice = Some(ToolChoice::from_str("none"));
        }
        let estimate = crate::compaction::estimate_prompt(loaded, &self.estimate_tools(loaded));
        let max = crate::prompt::output_limit(model.output_limit().max(0) as u64, model.context_limit().max(0) as u64, Some(estimate), crate::prompt::WINDOW_HEADROOM);
        req.generation = Some(GenerationOptions { max_tokens: Some(max as f64), ..Default::default() });
        self.session_http(&loaded.sel.session, &mut req);
        req.cache = request_cache(model);
        (req, names)
    }

    /// The per-session request headers and prompt cache key every model request of a session carries
    /// (`SessionModelRequest.prepare`: primary, compaction, title and generate requests alike).
    pub(crate) fn session_http(&self, s: &SessionInfo, req: &mut LLMRequest) {
        let affinity = s.parent_id.clone().or_else(|| s.fork.as_ref().map(|f| f.session_id.clone())).unwrap_or_else(|| s.id.clone());
        let mut headers = indexmap::IndexMap::new();
        headers.insert("x-opencode-session-id".into(), s.id.clone());
        if let Some(p) = &s.parent_id {
            headers.insert("x-opencode-parent-session-id".into(), p.clone());
        }
        headers.insert("x-session-affinity".into(), affinity.clone());
        headers.insert("X-Session-Id".into(), affinity.clone());
        if let Some(p) = &s.parent_id {
            headers.insert("x-parent-session-id".into(), p.clone());
        }
        // `App.useragent`: opencode/<channel>/<version>/<app name> (core/src/app.ts).
        headers.insert(
            "User-Agent".into(),
            format!("opencode/{}/{}/{}", rally_util::version::CHANNEL, self.app.version, rally_util::version::ARTIFACT),
        );
        headers.insert("x-opencode-project".into(), s.project_id.clone());
        headers.insert("x-opencode-session".into(), affinity.clone());
        headers.insert("x-opencode-client".into(), rally_util::version::ARTIFACT.into());
        req.http = Some(HttpOptions { headers: Some(headers), ..Default::default() });
        let re = regex::Regex::new(r"^ses_[0-9a-f]{64}$").unwrap();
        req.prompt_cache_key = Some(if re.is_match(&affinity) { affinity[4..].to_string() } else { affinity });
    }

    /// Runs the `session.context` (and `session.model.request`) plugin hooks on a primary request.
    pub async fn shape_primary(&self, loaded: &Loaded, req: &mut LLMRequest) -> anyhow::Result<crate::plugin_request::Shaped> {
        let s = &loaded.sel.session;
        crate::plugin_request::shape(
            &self.app.plugins,
            &loaded.sel.location.key,
            crate::plugin_request::Kind::Primary,
            &s.id,
            &loaded.sel.agent.id,
            &loaded.resolved.model_ref(),
            &loaded.resolved.capabilities().input,
            req,
            None,
            loaded.sel.agent.system.as_deref(),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
    }

    fn tool_runner(self: &Arc<Self>, loaded: &Loaded, assistant: &str, renamed: Option<HashMap<String, String>>) -> Arc<dyn ToolRunner> {
        let entries = &loaded.sel.location.entries;
        // The location's web search registry with its config selection (`opencode.config.websearch`).
        // Unconditional: removing the config pin clears the stale selection.
        if let Some(websearch) = self.app.plugins.websearch_for(&loaded.sel.location.key) {
            websearch.set_config_selection(crate::plugins::config_websearch_selection(entries));
        }
        // Provider-facing research dimensions: explicit fallback intent and the shared transport
        // ceiling. The selection above still decides the initial provider.
        if let Some(websearch) = self.app.plugins.websearch_for(&loaded.sel.location.key) {
            // Provider-facing settings follow the turn's frozen policy, so a mid-turn config
            // change cannot widen what already-admitted work is allowed to do.
            let policy = self
                .app
                .research
                .policy_for_turn(&loaded.sel.session.id)
                .unwrap_or_else(|_| self.app.research.policy_for(&loaded.sel.session.id));
            self.app.research.configure_websearch(&websearch, &policy);
        }
        let config = ToolConfig {
            tool_output_max_lines: rally_config::fold::tool_output(entries).and_then(|t| t.max_lines).map(|v| v as usize),
            tool_output_max_bytes: rally_config::fold::tool_output(entries).and_then(|t| t.max_bytes).map(|v| v as usize),
            subagent_depth: Some(rally_config::fold::subagent_depth(entries)),
            subagent_max_active: rally_config::fold::subagent_max_active_resolved(entries),
            shell: rally_config::fold::shell(entries).map(str::to_string),
            sandbox: crate::shell_cmd::sandbox_mode(entries),
            instructions_claude: rally_config::discovery::instructions_claude(),
            image_model: match rally_config::fold::image_generate(entries) {
                Some(rally_config::schema::ImageGenerate::Settings { model: Some(m) }) => Some(rally_tools::tools::image_generate::ConfiguredModel {
                    provider_id: m.provider_id.clone(),
                    model: m.model.clone(),
                    variant: m.variant.clone(),
                }),
                _ => None,
            },
            image_unavailable: self.image_unavailable(&loaded.sel.location.key),
            ..Default::default()
        };
        // The tools advertised in this request: a call to a known tool that was not offered (e.g. `patch`
        // for models that edit with `edit`/`write`) fails with "Tool is not available for this request"
        // (core/src/tool.ts Snapshot.execute `input.definitions`).
        let ctx = self.definition_context(loaded);
        let advertised: HashMap<String, String> = renamed.unwrap_or_else(|| {
            loaded
                .sel
                .snapshot
                .definitions(&ctx, crate::codemode::execute_definition(&loaded.sel.snapshot))
                .into_iter()
                .map(|d| (d.name.clone(), d.name))
                .collect()
        });
        Arc::new(LocalTools {
            key: loaded.sel.location.key.clone(),
            engine: self.clone(),
            advertised,
            snapshot: loaded.sel.snapshot.clone(),
            config: Arc::new(config),
            session: loaded.sel.session.clone(),
            agent: loaded.sel.agent.id.clone(),
            message_id: assistant.into(),
            project: loaded.sel.location.project.clone(),
            mcp: loaded.sel.mcp.clone(),
            skills: Arc::new(
                loaded
                    .sel
                    .skills
                    .iter()
                    .map(|s| rally_tools::host::SkillInfo {
                        id: s.id.clone(),
                        name: s.name.clone(),
                        description: s.description.clone(),
                        path: s.path.clone(),
                        content: s.content.clone(),
                        files: s.files.clone(),
                    })
                    .collect(),
            ),
        })
    }

    /// `drain`: `Effect.fn("SessionRunner.drain", { root: true })`, so each drain is one turn under a trace of its
    /// own, whatever woke it (`rally_util::trace::root`); the work it forks keeps that trace.
    pub async fn drain(self: &Arc<Self>, session_id: &str, force: bool, promotable: Scope, cancel: CancellationToken) -> Result<(), DrainError> {
        // Boxed: the turn's future is large and is not built on the execution task's stack.
        rally_util::trace::root(Box::pin(self.drain_turn(session_id, force, promotable, cancel))).await
    }

    async fn drain_turn(self: &Arc<Self>, session_id: &str, mut force: bool, promotable: Scope, cancel: CancellationToken) -> Result<(), DrainError> {
        // A driver's credential is held for exactly this turn: every model resolution inside it
        // (the step, a router switch's reload, a compaction) resolves with it, and the next turn
        // starts from whatever its own driver supplied. A control-only drain that resolves nothing
        // leaves the offer for the prompt behind it.
        let _turn = crate::turn_config::begin_turn(session_id);
        let bus = &self.app.bus;
        let locks = &self.app.sessions.locks;
        // One router per turn: a chain entry is tried at most once, and a mid-turn switch keeps the
        // whole turn on the fallback model. Disabled by default (`cli.json` `router`).
        let router_config = router::Config::load(&self.app.global);
        let policy_error = router_config.policy_error.clone();
        let mut router = Router::new(router_config);
        // A mistyped `policy` must not look like a working config that quietly ignores it. Announced
        // once per process, not once per turn: the config does not change between turns, and a
        // warning on every turn would bury the transcript it is meant to explain.
        if let Some(problem) = policy_error {
            if !POLICY_WARNED.swap(true, Ordering::Relaxed) {
                if let Err(e) = router::warn(bus, session_id, &problem) {
                    tracing::warn!(sessionID = %session_id, error = %e, "router: could not report the configuration problem");
                }
            }
        }
        let mut continuing = false;
        let mut step: u32 = 1;
        let mut entering = true;
        // Whether a step ran in this drain: only drains that ran the model reach the idle hook.
        let mut stepped = false;
        if !force {
            let Some(pending) = inbox::next_promotable(bus, session_id, Scope::Input)? else { return Ok(()) };
            if promotable == Scope::Steer && pending.delivery == rally_schema::event::Delivery::Queue && !pending.is_control() {
                return Ok(());
            }
        }
        // The execution runs inside the session's Location (`instances.provide(session)`): one whose directory is
        // gone fails before anything is delivered.
        if let Ok(session) = self.app.sessions.get(session_id) {
            self.location(&session.location.directory).await.map_err(DrainError::Failed)?;
        }
        settle_stale(bus, session_id)?;
        loop {
            if cancel.is_cancelled() {
                return Err(DrainError::Interrupted);
            }
            // ---- advanceToStep ----
            let ready = loop {
                let pending = {
                    let lock = locks.get(session_id);
                    let _g = lock.lock().await;
                    let next = inbox::next_promotable(bus, session_id, if entering || !continuing { Scope::Input } else { Scope::Steer })?;
                    if let Some(n) = &next {
                        if n.kind == "compaction" {
                            bus.commit(vec![
                                Durable1::from(SessionEvent::InboxDelivered { session_id: session_id.into(), inbox_id: n.id.clone() }),
                                Durable1::from(SessionEvent::CompactionStarted {
                                    session_id: session_id.into(),
                                    reason: rally_schema::message::CompactionReason::Manual,
                                    input_id: Some(n.id.clone()),
                                }),
                            ])?;
                        } else if n.kind == "move" {
                            self.app.model_transport.close(session_id);
                            let p = &n.payload;
                            bus.commit(vec![
                                Durable1::from(SessionEvent::InboxDelivered { session_id: session_id.into(), inbox_id: n.id.clone() }),
                                Durable1::from(SessionEvent::Moved {
                                    session_id: session_id.into(),
                                    location: serde_json::from_value(p["location"].clone())?,
                                    project_id: p["projectID"].as_str().unwrap_or_default().into(),
                                    subpath: p["subpath"].as_str().map(str::to_string),
                                }),
                            ])?;
                        }
                    }
                    next
                };
                if !continuing && pending.as_ref().map(|p| p.delivery) != Some(rally_schema::event::Delivery::Steer) {
                    entering = true;
                    step = 1;
                }
                if let Some(p) = &pending {
                    if p.kind == "move" {
                        self.invalidate_locations();
                        // Upstream returns `DrainResult.Moved` and drains again: a new root span.
                        rally_util::trace::reroot();
                        force = false;
                        continue;
                    }
                    if p.kind == "compaction" {
                        let input_id = p.id.clone();
                        let fail = |error: SessionError| {
                            bus.commit_one(SessionEvent::CompactionFailed {
                                session_id: session_id.into(),
                                reason: rally_schema::message::CompactionReason::Manual,
                                error,
                                input_id: Some(input_id.clone()),
                                cost: None,
                                tokens: None,
                            })
                        };
                        let result = async {
                            let sel = self.select(session_id).await?;
                            let loaded = self.load_for(sel, crate::plugin_request::Kind::Compaction).await?;
                            self.compact(&loaded, crate::compaction::Trigger::Manual { input_id: input_id.clone() }, cancel.clone()).await
                        }
                        .await;
                        match result {
                            Ok(_) => {}
                            Err(e) if e.downcast_ref::<crate::compaction::Interrupted>().is_some() || cancel.is_cancelled() => {
                                fail(SessionError::new("aborted", "Compaction cancelled"))?;
                                return Err(DrainError::Interrupted);
                            }
                            Err(e) => {
                                fail(crate::errors::unknown(&e))?;
                            }
                        }
                        force = false;
                        continue;
                    }
                }
                if !force && !continuing && (pending.is_none() || (pending.as_ref().unwrap().delivery == rally_schema::event::Delivery::Queue && promotable == Scope::Steer)) {
                    // Control-only drains such as a manual compaction never ran the model, so they skip the hook.
                    if pending.is_some() || !stepped {
                        return Ok(());
                    }
                    // The session would go idle; a plugin may admit input to keep this execution working.
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err(DrainError::Interrupted),
                        result = Box::pin(self.idle_hook(session_id)) => result.map_err(DrainError::Failed)?,
                    }
                    if !inbox::has(bus, session_id, None)? {
                        return Ok(());
                    }
                    continue;
                }
                let selected = self.prepare_context(session_id).await?;
                let scope = if entering && !continuing { promotable } else { Scope::Steer };
                let Some(promoted) = inbox::promote(bus, locks, session_id, scope).await? else { continue };
                if promoted > 0
                    && selected.session.parent_id.is_none()
                    && crate::title::is_untitled(&selected.session)
                    && self.spawn_title(session_id)
                {
                    // Upstream's forked title fiber gets its turn at the step's next yield point, before the
                    // step's model context is loaded. A task spawned from a tokio worker waits in that worker's
                    // LIFO slot (not stealable) until this task yields, which can be only once the step's request
                    // is out; yield once so the title starts first.
                    tokio::task::yield_now().await;
                }
                if promoted > 0 {
                    step = 1;
                }
                break self.load(selected).await?;
            };
            // Boxed: a step (its compaction, the provider stream, the tools) is the turn's largest future.
            continuing = Box::pin(self.run_step(ready, step, cancel.clone(), &mut router)).await?;
            stepped = true;
            step += 1;
            force = false;
            entering = false;
        }
    }

    /// `hooks.trigger("session", "experimental.idle", {sessionID, background})`: the built-in goal plugin's hook,
    /// then the plugins'. A plugin hook failure fails the execution.
    async fn idle_hook(self: &Arc<Self>, session_id: &str) -> anyhow::Result<()> {
        let session = self.app.sessions.get(session_id)?;
        let key = crate::location::canonical_directory(&session.location.directory);
        let background = self.outstanding(session_id);
        if self.goal_enabled(&session) {
            self.goal_idle(session_id, &background).await;
        }
        if self.app.plugins.has_hook(&key, "session.experimental.idle", None) {
            let event = serde_json::json!({ "sessionID": session_id, "background": background });
            self.app.plugins.trigger(&key, "session.experimental.idle", event).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        Ok(())
    }

    /// `FiberMap.run(titles, sessionID, title.generate(sessionID), { onlyIfMissing: true })`; false when one
    /// already runs.
    fn spawn_title(self: &Arc<Self>, session_id: &str) -> bool {
        if !self.titles.lock().insert(session_id.to_string()) {
            return false;
        }
        let this = self.clone();
        let id = session_id.to_string();
        // The forked fiber keeps the drain's trace.
        tokio::spawn(rally_util::trace::inherit(async move {
            if let Err(e) = this.generate_title(&id).await {
                tracing::warn!(sessionID = %id, error = %e, "title generation failed");
            }
            this.titles.lock().remove(&id);
        }));
        true
    }

    /// Everything [`Router::rank`] needs to expand wildcards and the policy tier: the location's
    /// cached catalog (no rebuild per failure) and its credentials. The registry is loaded by the
    /// caller, which knows how long it needs it.
    ///
    /// Returns `None` when the location has no cached catalog yet (the first turn of a fresh
    /// location). The router then falls back to the hand-written chain, which needs neither.
    ///
    /// The credential list is returned by value so the caller can borrow it for the duration of one
    /// decision: the store is hit at most once per decision, and nothing outlives the call.
    async fn router_arena(&self, location_key: &str) -> Option<(rally_ai::catalog::Catalog, Vec<rally_ai::credentials::Credential>)> {
        let catalog = self.app.plugins.catalog(location_key)?;
        let store = self.models.integrations_for(Some(location_key)).store().clone();
        let accounts = match store.all().await {
            Ok(accounts) => accounts,
            Err(e) => {
                tracing::warn!(error = %e, "router: could not list credentials");
                Vec::new()
            }
        };
        Some((catalog, accounts))
    }

    /// The credential label that is about to serve `model`, recorded on the assistant message as
    /// `metadata.accountLabel`.
    ///
    /// Keep accounting aligned with authentication even when both routing switches are off: a
    /// persisted binding still wins over the interactive default. Only an unbound session uses
    /// `accounts_of`'s first label, the same fallback as [`router::Arena::selected_label`].
    async fn serving_account(&self, router: &Router, session_id: &str, location_key: &str, model: &ModelRef) -> Option<String> {
        if let Some(label) = router.current_account() {
            return Some(label.to_string());
        }
        let (catalog, accounts) = self.router_arena(location_key).await?;
        if let Some(label) = self.models.account_binding(session_id, &catalog.integration_id(&model.provider_id)) {
            return Some(label);
        }
        router::accounts_of(&accounts, &catalog.integration_id(&model.provider_id)).into_iter().next()
    }

    /// Binds `label` to `session`: `accounts` is the integration's credential list the decision was
    /// made from, so the stable id is written next to the label (the binding survives a rename).
    /// A label `accounts` does not list is written on its own (a legacy-style row).
    fn bind_account_from(&self, accounts: &[rally_ai::credentials::Credential], session: &str, integration: &str, label: &str) -> anyhow::Result<()> {
        match accounts.iter().find(|row| row.label == label) {
            Some(row) => self.models.bind_account_id(session, integration, &row.id, &row.label),
            None => self.models.bind_account(session, integration, label),
        }
    }

    /// Build the quota-aware schedule for `model`'s integration, or `None` when the scheduler is off,
    /// the provider declares no `baseURL`, or there is no catalog yet.
    ///
    /// The schedule is built from the same catalog and credential list [`Self::router_arena`] already
    /// fetched, so turning the scheduler on costs one credential read per step, not a second one.
    fn account_schedule(
        &self,
        router: &Router,
        catalog: &rally_ai::catalog::Catalog,
        accounts: &[rally_ai::credentials::Credential],
        health: &health::Health,
        model: &ModelRef,
        now_ms: f64,
    ) -> Option<crate::scheduler::Schedule> {
        if !router.account_scheduler() {
            return None;
        }
        let integration = catalog.integration_id(&model.provider_id);
        let mut labels = router::accounts_of(accounts, &integration);
        if let Some(approved) = router.approved_account_labels(model) {
            labels.retain(|label| approved.contains(label));
        }
        // A keyless provider (a local runtime) has nothing to choose between.
        if labels.is_empty() {
            return None;
        }
        let base_url = catalog.provider(&model.provider_id).and_then(|provider| provider.base_url());
        Some(self.app.scheduler.plan(
            crate::scheduler::PlanRequest {
                integration_id: &integration,
                provider_id: &model.provider_id,
                model_id: &model.id,
                base_url,
                credentials: accounts,
                health,
                labels,
            },
            now_ms,
        ))
    }

    /// This session execution's manual Retry-now signal, when the coordinator owns it.
    fn resume_signal(&self, session_id: &str) -> Option<Arc<crate::coordinator::RetrySignal>> {
        self.app.coordinator.get().and_then(|c| c.retry_signal(session_id))
    }

    /// Forget the slot pool's recorded cooldown for the serving credential after a manual
    /// Retry now, so the resumed attempt does not park again in slot admission on the very
    /// cooldown the owner overrode. Scoped to that one credential: with no known account
    /// there is nothing to clear, and the integration-wide `*` cooldown is never touched.
    /// Concurrency/RPM limits stay in force.
    fn clear_slot_cooldown(&self, location_key: &str, model: &ModelRef, account: Option<&str>) {
        let Some(label) = account else { return };
        let integration = self
            .app
            .plugins
            .catalog(location_key)
            .map(|catalog| catalog.integration_id(&model.provider_id))
            .unwrap_or_else(|| model.provider_id.clone());
        self.app.scheduler.pool().clear_cooldown(&crate::scheduler::SlotKey::new(integration, label));
    }

    /// Turn start, account dimension: when the scheduler is armed, keep the session's key while it
    /// has headroom and a free slot, else move to the key with the most remaining quota. Returns
    /// whether the credential changed, in which case the caller must reload the context so the step
    /// resolves against the newly selected key.
    ///
    /// This runs whether or not the reactive failover router is armed (`router.enabled`): the
    /// scheduler is a pre-emptive mechanism and has its own switch.
    ///
    /// `manual_resume`: the owner pressed Retry now during a queued wait. Admission
    /// still runs in full — limits are configured, a key is bound, concurrency/RPM and
    /// the integration-wide cooldown bind — only the serving key's health-cooldown
    /// availability is overridden once (see `Schedule::admit_manual_resume`), or the
    /// resumed attempt would queue straight back behind the cooldown just overridden.
    async fn router_schedule(
        &self,
        router: &mut Router,
        session_id: &str,
        loaded: &Loaded,
        current: &ModelRef,
        from_previous_steps: bool,
        manual_resume: bool,
        cancel: &CancellationToken,
    ) -> Result<bool, DrainError> {
        if !router.account_scheduler() {
            return Ok(false);
        }
        if crate::turn_config::turn_credentials(session_id).is_some_and(|c| c.contains_key(&current.provider_id)) {
            return Ok(false);
        }
        let location_key = &loaded.sel.location.key;
        let Some((catalog, accounts)) = self.router_arena(location_key).await else { return Ok(false) };
        let integration = catalog.integration_id(&current.provider_id);
        for label in router::accounts_of(&accounts, &integration) {
            let limits = router.config().account_limits.get(&format!("{integration}/{label}"))
                .or_else(|| router.config().account_limits.get(&integration)).copied().unwrap_or_default();
            self.app.scheduler.pool().configure(&crate::scheduler::SlotKey::new(&integration, label), limits);
        }
        // A fresh Router is created on each turn. Restore only this session's own binding, never
        // the integration's active row (which is an interactive default, not a session assignment).
        let binding = self.models.account_binding(session_id, &integration);
        router.set_account(binding.as_deref());
        {
            let health = health::Health::load(&self.app.global);
            let arena = router::Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: health::now_ms(), current_account: router.current_account(), schedule: None };
            if !router.scheduler_allowed(current, &arena) {
                return Ok(false);
            }
        }
        if let Some(approved) = router.approved_account_labels(current) {
            let integration = catalog.integration_id(&current.provider_id);
            let stored = router::accounts_of(&accounts, &integration);
            if !approved.iter().any(|label| stored.contains(label)) {
                return Err(DrainError::Failed(anyhow::anyhow!("account scheduler: no approved account label is stored for this model")));
            }
        }
        let admission_started = std::time::Instant::now();
        let admission_deadline = admission_started + std::time::Duration::from_secs_f64((router.wait_budget_remaining_ms() / 1000.0).clamp(0.0, 31_536_000.0));
        let mut manual_resume = manual_resume;
        loop {
            let health = health::Health::load(&self.app.global);
            let now = health::now_ms();
            let Some(mut schedule) = self.account_schedule(router, &catalog, &accounts, &health, current, now) else {
                return Ok(false);
            };
            if manual_resume {
                schedule.admit_manual_resume(router.current_account());
            }
            let prefer = self.app.scheduler.prefer_session(session_id, &integration, &schedule, router.current_account());
            let schedule = schedule.with_prefer(prefer);
            let current_account = router.current_account().map(str::to_string);
            // Queue instead of sending with a full/exhausted/default key. Rechecks observe external
            // health changes; cancellation never spends a request.
            if schedule.choose(current_account.as_deref()).is_none() {
                if !router.config().wait_for_reset {
                    return Err(DrainError::Failed(anyhow::anyhow!("account scheduler: no approved account is available and reset waiting is disabled")));
                }
                if std::time::Instant::now() >= admission_deadline {
                    return Err(DrainError::Failed(anyhow::anyhow!("account scheduler: no approved account became available within the reset-wait budget")));
                }
                // Parked admission is a queue like any other: Cancel stops it, Retry now
                // overrides the serving key's cooldown and re-runs admission (binding,
                // concurrency/RPM and the integration-wide cooldown still bind) instead
                // of bypassing it or polling a cooldown the owner explicitly overrode.
                let resume = self.resume_signal(session_id);
                let notified = resume.as_ref().map(|signal| signal.notified());
                match notified {
                    Some(notified) => {
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        let _parked = resume.as_ref().map(|signal| signal.park());
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err(DrainError::Interrupted),
                            _ = notified => {
                                self.clear_slot_cooldown(location_key, current, current_account.as_deref());
                                manual_resume = true;
                                continue;
                            }
                            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => continue,
                        }
                    }
                    None => {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err(DrainError::Interrupted),
                            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => continue,
                        }
                    }
                }
            }
            let arena = router::Arena {
                catalog: &catalog,
                accounts: &accounts,
                health: &health,
                now_ms: now,
                current_account: current_account.as_deref(),
                schedule: Some(&schedule),
            };
            let waited = admission_started.elapsed().as_secs_f64() * 1000.0;
            if waited > 1.0 && !router.reserve_wait(waited) {
                return Err(DrainError::Failed(anyhow::anyhow!("account scheduler: reset-wait budget exhausted")));
            }
            let Some(target) = router.schedule_account(current, &arena) else { return Ok(false) };
            let Some(label) = target.credential_label.clone() else { return Ok(false) };
            if !from_previous_steps {
                let why = schedule.choose(current_account.as_deref()).map(|choice| choice.why)
                    .unwrap_or(crate::scheduler::AccountReason::Spread);
                crate::scheduler::log_move(session_id, current_account.as_deref(), &label, why);
            }
            self.bind_account_from(&accounts, session_id, &integration, &label)?;
            return Ok(true);
        }
    }

    /// The slot to hold for this step's provider request: the credential that will serve it, when the
    /// scheduler is armed. `None` leaves the request unlimited, exactly as before the pool existed.
    ///
    /// Only the cached catalog is consulted (no credential read): the label already names the key. When
    /// the catalog is not cached yet — the first step of a fresh location — the provider id stands in
    /// for the integration, which is exactly what `Catalog::integration_id` falls back to; a turn that
    /// briefly used a different pool key is harmless, an unlimited request is not.
    fn step_slots(&self, router: &Router, location_key: &str, model: &ModelRef, account: Option<&str>) -> Option<crate::scheduler::SlotRequest> {
        if !router.account_scheduler() {
            return None;
        }
        let label = account?;
        let integration = self
            .app
            .plugins
            .catalog(location_key)
            .map(|catalog| catalog.integration_id(&model.provider_id))
            .unwrap_or_else(|| model.provider_id.clone());
        Some(crate::scheduler::SlotRequest::new(
            self.app.scheduler.pool(),
            crate::scheduler::SlotKey::new(integration, label),
        ))
    }

    fn reset_wait_plan(&self, router: &mut Router, reason: RouterReason, error: &SessionError, from: Option<&ModelRef>, from_account: Option<&str>, earliest_candidate_ms: Option<f64>) -> Option<router::SwitchPlan> {
        let config = router.config().clone();
        if !config.wait_for_reset || !config.triggers(reason) || reason != RouterReason::RateLimit { return None; }
        if !matches!(error.kind.as_str(), "provider.free-limit" | "provider.quota" | "provider.rate-limit" | "provider.budget-limit" | "provider.model-budget-limit" | "provider.chatgpt-limit" | "provider.go-limit") { return None; }
        let _ = (from, from_account, earliest_candidate_ms);
        // Known reset only: the provider-declared Retry-After. Health cooldowns are our own
        // backoff, not a reset time, and are never presented as one.
        let delay = error.retry_after_ms.map(|ms| ms as f64).filter(|ms| ms.is_finite() && *ms > 0.0)?;
        if !router.reserve_wait(delay) { return None; }
        Some(router::SwitchPlan::Wait { delay_ms: delay.ceil() as u64, error: error.clone() })
    }

    /// Hand a failed step to the provider router. Records the failure in the health registry, then
    /// picks the next candidate (chain → account rotation → policy). A switch selects the credential
    /// by label and records the move in the log; the caller owns the model reload and retry-policy
    /// reset.
    async fn router_failure(
        &self,
        router: &mut Router,
        session_id: &str,
        location_key: &str,
        reason: RouterReason,
        error: &SessionError,
        from: Option<&ModelRef>,
    ) -> anyhow::Result<router::SwitchPlan> {
        // Captured before any switch: `on_failure_scoped` overwrites `current_account` with the
        // target's label, so reading it afterwards misattributes the failure (and loses retry_at).
        let from_account = router.current_account().map(str::to_string);
        let mut credential_scoped = router::credential_scoped(error);
        // An anonymous Zen timeout is the gateway stalling the free tier, not one model:
        // another model on the same integration stalls identically and multiplies the wait.
        if reason == RouterReason::Timeout
            && router.current_account().is_none()
            && from.is_some_and(|m| matches!(m.provider_id.as_str(), "opencode" | "opencode-go"))
        {
            credential_scoped = false;
        }
        // Anonymous = no stored credential and no env key; an env-key paid user keeps
        // normal retry/failover. (A provider-config apiKey still reads as anonymous
        // here — bounded by the same 15s/120s clamp evidence at the transport.)
        let anon_zen_timeout = reason == RouterReason::Timeout
            && router.current_account().is_none()
            && std::env::var_os("RALLY_API_KEY").is_none()
            && std::env::var_os("OPENCODE_API_KEY").is_none()
            && from.is_some_and(|m| matches!(m.provider_id.as_str(), "opencode" | "opencode-go"));
        if !credential_scoped && !router::provider_wide(error) && reason == RouterReason::RateLimit && router.account_scheduler() {
            if let (Some(model), Some(label), Some(catalog)) = (from, router.current_account(), self.app.plugins.catalog(location_key)) {
                let delay = router::cooldown_for(router.config(), error.retry_after_ms.map(|ms| ms as f64), 0);
                credential_scoped = self.app.scheduler.pool().ambiguous_rate_limit(
                    &catalog.integration_id(&model.provider_id), label,
                    std::time::Duration::from_secs_f64((delay / 1000.0).clamp(0.0, 31_536_000.0)),
                );
            }
        }
        // Remember the failure globally, so every session skips this account until the cooldown
        // expires — including the one that is about to switch away from it. Recording happens before
        // the switch decision so a candidate the router is about to pick already sees it.
        if let Some(model) = from {
            let config = router.config();
            let key = health::Key::new(model.provider_id.clone(), router.current_account().map(str::to_string), model.id.clone());
            // Back off further on a key that keeps failing, so a dead account is not retried every
            // turn at the base cooldown.
            let failures = health::Health::load(&self.app.global).get(&key).map_or(0, |record| record.failures);
            let cooldown = router::cooldown_for(config, error.retry_after_ms.map(|ms| ms as f64), failures);
            if let Err(e) = router::record_failure(&self.app.global, key, error, cooldown) {
                tracing::warn!(sessionID = %session_id, error = %e, "router: could not persist the failure");
            }
            if router.account_scheduler() {
                if let Some(catalog) = self.app.plugins.catalog(location_key) {
                    let integration = catalog.integration_id(&model.provider_id);
                    let label = if credential_scoped { router.current_account().unwrap_or("*") } else { "*" };
                    // The health registry caps its persisted exponential cooldown. The admission
                    // gate additionally honours the full finite Retry-After, even above that cap.
                    let delay = error.retry_after_ms.map(|v| v as f64).unwrap_or(cooldown).max(cooldown);
                    self.app.scheduler.pool().cool_down(
                        crate::scheduler::SlotKey::new(integration, label),
                        std::time::Duration::from_secs_f64((delay / 1000.0).min(31_536_000.0)),
                    );
                }
            }
        }
        let arena_owned = self.router_arena(location_key).await;
        let switch = match &arena_owned {
            Some((catalog, accounts)) => {
                let current_account = router.current_account().map(str::to_string);
                let arena = router::Arena {
                    catalog,
                    accounts: &accounts,
                    health: &health::Health::load(&self.app.global),
                    now_ms: health::now_ms(),
                    current_account: current_account.as_deref(),
                    schedule: None,
                };
                // Provider-wide limits and anonymous Zen stalls must not fail over to
                // another model on the same integration, scheduler or not — identical
                // refusal/stall. Everything else keeps the configured chain, including
                // explicit same-provider entries and per-model limit switches.
                let scoped = credential_scoped || !(router::provider_wide(error) || anon_zen_timeout);
                router.on_failure_scoped(reason, &arena, scoped)
            }
            // No catalog yet: the chain still works, wildcards and the policy tier cannot.
            None => {
                let scoped = credential_scoped || !(router::provider_wide(error) || anon_zen_timeout);
                router.on_failure_with_health_scoped(reason, &health::Health::load(&self.app.global), health::now_ms(), scoped, from.map(|m| m.provider_id.as_str()))
            }
        };
        match switch {
            // The reactive router had nothing to offer. The account scheduler may still have another
            // key of the same integration: with failover off (`router.enabled: false`) that is the
            // whole point — a 429 on one key moves the turn to another key, not to another model.
            Switch::No | Switch::Exhausted => {
                let scheduled = self.schedule_after_failure(router, session_id, location_key, error, from, credential_scoped).await?;
                if matches!(scheduled, router::SwitchPlan::Switched) {
                    Ok(scheduled)
                } else if let Some(wait) = {
                    let earliest = arena_owned.as_ref().and_then(|(catalog, accounts)| {
                        let health = health::Health::load(&self.app.global);
                        let now = health::now_ms();
                        let arena = router::Arena { catalog, accounts, health: &health, now_ms: now, current_account: from_account.as_deref(), schedule: None };
                        let current = from.cloned().unwrap_or_else(|| ModelRef { provider_id: String::new(), id: String::new(), variant: None });
                        arena.rank(&current, router.config()).iter()
                            .filter_map(|target| health.remaining_ms(&router::key_of(target), now))
                            .filter(|ms| *ms > 0.0)
                            .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    });
                    self.reset_wait_plan(router, reason, error, from, from_account.as_deref(), earliest)
                } {
                    Ok(wait)
                } else if matches!(switch, Switch::Exhausted)
                    || anon_zen_timeout
                    || error.retry_after_ms.is_some_and(|ms| ms as f64 > router.wait_budget_remaining_ms())
                {
                    // No fallback + a reset beyond the queue cap (or an anonymous stall
                    // that would otherwise retry the same model for minutes): surface
                    // the error now, annotated with the retry wait.
                    Ok(router::SwitchPlan::Exhausted(router.exhausted(error, reason)))
                } else {
                    Ok(scheduled)
                }
            }
            Switch::To(target) => {
                if let Some(label) = &target.credential_label
                    && let Some((catalog, accounts)) = &arena_owned
                {
                    self.bind_account_from(accounts, session_id, &catalog.integration_id(&target.provider_id), label)?;
                }
                router::log_switch(session_id, from, &target, reason, error);
                let retry_at = from
                    .and_then(|model| {
                        let key = health::Key::new(
                            model.provider_id.clone(),
                            from_account.clone(),
                            model.id.clone(),
                        );
                        health::Health::load(&self.app.global).get(&key).map(|record| record.retry_at)
                    })
                    .unwrap_or(0.0);
                router::notice(
                    &self.app.bus,
                    &self.app.global,
                    session_id,
                    from,
                    from_account.as_deref(),
                    &target,
                    reason,
                    error,
                    retry_at,
                );
                Ok(router::SwitchPlan::Switched)
            }
        }
    }

    /// A failed step's fallback when the reactive router does not take it: move to another credential
    /// of the same integration. The failure was already written to the health registry, so the key
    /// that just failed is excluded by the schedule itself.
    async fn schedule_after_failure(
        &self,
        router: &mut Router,
        session_id: &str,
        location_key: &str,
        error: &SessionError,
        from: Option<&ModelRef>,
        credential_scoped: bool,
    ) -> anyhow::Result<router::SwitchPlan> {
        if !router.account_scheduler() {
            return Ok(router::SwitchPlan::NotHandled);
        }
        // A failure that is not an availability signal (a content filter, a malformed request) must
        // not move the turn to another key: the key is fine, the request was not.
        if health::State::from_kind(&error.kind).is_none() {
            return Ok(router::SwitchPlan::NotHandled);
        }
        // Another key cannot fix an overloaded/unreachable provider or an unscoped 429. Keep the
        // normal bounded retry policy and its delay instead of resetting it once for every key.
        if !credential_scoped {
            return Ok(router::SwitchPlan::NotHandled);
        }
        let Some(model) = from.cloned() else { return Ok(router::SwitchPlan::NotHandled) };
        let Some((catalog, accounts)) = self.router_arena(location_key).await else { return Ok(router::SwitchPlan::NotHandled) };
        let health = health::Health::load(&self.app.global);
        let now = health::now_ms();
        let Some(schedule) = self.account_schedule(router, &catalog, &accounts, &health, &model, now) else {
            return Ok(router::SwitchPlan::NotHandled);
        };
        let integration = catalog.integration_id(&model.provider_id);
        let prefer = self.app.scheduler.prefer_session(session_id, &integration, &schedule, router.current_account());
        let schedule = schedule.with_prefer(prefer);
        let current_account = router.current_account().map(str::to_string);
        {
            let arena = router::Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: now, current_account: current_account.as_deref(), schedule: None };
            if !router.scheduler_allowed(&model, &arena) {
                return Ok(router::SwitchPlan::NotHandled);
            }
        }
        if schedule.choose(current_account.as_deref()).is_none() {
            if !router.config().wait_for_reset {
                return Ok(router::SwitchPlan::NotHandled);
            }
            // Re-enter admission, which waits cancellably for any key to recover. No HTTP request
            // is spent and a non-retryable quota error on the last key does not strand the turn.
            return Ok(router::SwitchPlan::Switched);
        }
        let arena = router::Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: now,
            current_account: current_account.as_deref(),
            schedule: Some(&schedule),
        };
        let Some(target) = router.schedule_account(&model, &arena) else { return Ok(router::SwitchPlan::NotHandled) };
        let Some(label) = target.credential_label.clone() else { return Ok(router::SwitchPlan::NotHandled) };
        self.bind_account_from(&accounts, session_id, &integration, &label)?;
        let why = schedule
            .choose(current_account.as_deref())
            .map(|choice| choice.why)
            .unwrap_or(crate::scheduler::AccountReason::Spread);
        crate::scheduler::log_move(session_id, current_account.as_deref(), &label, why);
        // The same model, a different key: the caller's `Switched` path resets the retry budget and
        // re-runs the step, which is the recovery.
        let _ = error;
        Ok(router::SwitchPlan::Switched)
    }

    /// Turn start: when the model about to be used is in cooldown, switch before spending a request
    /// on it. This is the "check before asking" half of the failover — without it the first call of
    /// every turn pays a wasted 429 to rediscover what the registry already knows.
    ///
    /// Returns whether the model changed, in which case the caller must reload the context.
    /// `ManualResume` is a queued-until-reset wait the owner cut short with Retry now: reload,
    /// but do not preflight straight back into the same queue.
    async fn router_preflight(
        &self,
        router: &mut Router,
        session_id: &str,
        loaded: &Loaded,
        current: &ModelRef,
        from_previous_steps: bool,
        assistant: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<Preflight> {
        let location_key = &loaded.sel.location.key;
        let Some((catalog, accounts)) = self.router_arena(location_key).await else { return Ok(Preflight::Proceed) };
        let health = health::Health::load(&self.app.global);
        // Copy the label out before the arena borrows it: `preflight` needs `&mut Router`, so the
        // arena cannot hold a borrow of the router at the same time.
        let current_account = router.current_account().map(str::to_string)
            .or_else(|| self.models.account_binding(session_id, &catalog.integration_id(&current.provider_id)));
        let arena = router::Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: health::now_ms(),
            current_account: current_account.as_deref(),
            schedule: None,
        };
        let Some(target) = router.preflight(current, &arena) else {
            // Known cooling + no approved fallback available: queue until the earliest
            // legitimate reset instead of spending a request into a known limit.
            let config = router.config().clone();
            let deferred_to_admission = config.account_scheduler && current_account.is_none() && arena.selected_label(&current.provider_id).is_some();
            if !deferred_to_admission && config.wait_for_reset && config.triggers(RouterReason::RateLimit) {
                let now = arena.now_ms;
                let effective_account = router.current_account().map(str::to_string).or_else(|| current_account.clone());
                let current_key = health::Key::new(current.provider_id.clone(), effective_account.clone(), current.id.clone());
                let quota_kind = health.get(&current_key).is_some_and(|r| matches!(r.kind.as_str(), "provider.free-limit" | "provider.quota" | "provider.rate-limit" | "provider.budget-limit" | "provider.model-budget-limit" | "provider.chatgpt-limit" | "provider.go-limit"));
                if quota_kind {
                if let Some(current_delay) = health.remaining_ms(&current_key, now).filter(|ms| *ms > 0.0) {
                    let earliest = arena.rank(current, &config).iter()
                        .filter_map(|target| health.remaining_ms(&router::key_of(target), now))
                        .filter(|ms| *ms > 0.0)
                        .fold(current_delay, f64::min);
                    if router.reserve_wait(earliest) {
                        let error = SessionError::new("provider.quota", "queued until cooldown ends; no approved fallback is available yet");
                        let outcome = crate::retry::wait_resumable(&self.app.bus, session_id, assistant, crate::retry::Decision { attempt: 1, delay: earliest.ceil() as u64 }, error, cancel, self.resume_signal(session_id)).await?;
                        if cancel.is_cancelled() { return Err(anyhow::anyhow!("interrupted")); }
                        if outcome == crate::retry::WaitOutcome::Resumed {
                            self.clear_slot_cooldown(location_key, current, effective_account.as_deref());
                        }
                        return Ok(if outcome == crate::retry::WaitOutcome::Resumed { Preflight::ManualResume } else { Preflight::Reload });
                    }
                }
                }
            }
            return Ok(Preflight::Proceed);
        };
        // The switch this replaces already ran (`from_previous_steps`): log only a fresh one,
        // so a turn does not repeat the same line on every step.
        if !from_previous_steps {
            let skip = SessionError::new("provider.rate-limit", "model is cooling down after a recent failure");
            router::log_switch(session_id, Some(current), &target, RouterReason::RateLimit, &skip);
            let retry_at = health
                .get(&health::Key::new(current.provider_id.clone(), current_account.clone(), current.id.clone()))
                .map(|record| record.retry_at)
                .unwrap_or(0.0);
            router::notice(
                &self.app.bus,
                &self.app.global,
                session_id,
                Some(current),
                current_account.as_deref(),
                &target,
                RouterReason::RateLimit,
                &skip,
                retry_at,
            );
        }
        if let Some(label) = &target.credential_label {
            self.bind_account_from(&accounts, session_id, &catalog.integration_id(&target.provider_id), label)?;
        }
        Ok(Preflight::Reload)
    }

    /// Record a successful step for the model in effect, clearing its cooldown and failure count.
    /// Best effort: a registry that cannot be written must never fail a turn that succeeded.
    ///
    /// `served` is the model that actually answered. It is passed in rather than read from the router
    /// because the router only holds a model override once *failover* has switched: with failover
    /// disabled and only the account scheduler armed, the answering model is still the session's, and
    /// its key must still have its record cleared.
    ///
    /// Nothing is written when neither mechanism is armed: an untouched install must not start
    /// creating health records on every step.
    async fn record_router_success(&self, router: &Router, served: &ModelRef) {
        let key = health::Key::new(served.provider_id.clone(), router.current_account().map(str::to_string), served.id.clone());
        if !router.is_active() && !router.account_scheduler() {
            // Nothing is written for an untouched install; only a recorded failure (e.g. a quota
            // cooldown written while the router was off) is cleared by a success.
            let recorded = health::Health::load(&self.app.global).get(&key).is_some_and(|r| r.state != health::State::Ok);
            if !recorded {
                return;
            }
        }
        if let Err(e) = router::record_success(&self.app.global, key) {
            tracing::warn!(error = %e, "router: could not persist the recovery");
        }
    }

    /// `runStep`
    async fn run_step(
        self: &Arc<Self>,
        first: Loaded,
        step: u32,
        cancel: CancellationToken,
        router: &mut Router,
    ) -> Result<bool, DrainError> {
        let session_id = first.sel.session.id.clone();
        // Additive research policy for this step: the existing `websearch` selection enum is
        // untouched, this only resolves the new `research` object for this session.
        self.app.research.set_policy(
            &session_id,
            crate::research::ResearchPolicy::from_config(rally_config::fold::research(&first.sel.location.entries)),
        );
        let mut assistant = rally_schema::id::message();
        let mut retry = Policy::default();
        // Switching keys resets per-target retry state, not the whole step's failure budget.
        let mut provider_failures = 0u32;
        // A switch from an earlier step of this turn (or from a later retry inside this one) is an
        // override on the context load, never a change to the session's persisted model choice.
        let mut initial = match router.model().cloned() {
            Some(model) => {
                let mut sel = first.sel;
                sel.session.model = Some(model);
                Some(self.load(sel).await?)
            }
            None => Some(first),
        };
        let mut recover_continuation = true;
        let mut recover_overflow = true;
        // One bounded final-answer retry per step (see `Outcome::EmptyFinal`).
        let mut empty_final_retried = false;
        // One preflight per loop entry: after a switch the new model gets its own check, but a model
        // that is healthy must not be re-checked on every retry within the same attempt.
        let mut preflighted = false;
        // Same, for the account dimension: the key chosen for this attempt is not re-chosen on a
        // retry of that same attempt (a retry backoff must not bounce between two idle keys).
        let mut scheduled = false;
        // A manual Retry now arms one admission override (serving key's cooldown only);
        // admission itself always runs, so concurrency/RPM still bind the resumed attempt.
        let mut manual_resume = false;
        loop {
            let loaded = match initial.take() {
                Some(l) => l,
                None => {
                    let mut sel = self.prepare_context(&session_id).await?;
                    if let Some(model) = router.model() {
                        sel.session.model = Some(model.clone());
                    }
                    self.load(sel).await?
                }
            };
            if router.is_active() && router.model().is_none() {
                router.set_model(loaded.resolved.model_ref());
            }
            // Before this step spends a request: if the model in effect is in cooldown, switch now
            // rather than paying a guaranteed 429 to rediscover it. A switch changes the model for
            // the whole turn, so the context is reloaded and the step re-enters with the new one.
            if router.is_active() && !preflighted {
                preflighted = true;
                let current = router.model().cloned().unwrap_or_else(|| loaded.resolved.model_ref());
                match self.router_preflight(router, &session_id, &loaded, &current, step > 1, &assistant, &cancel).await? {
                    Preflight::Proceed => {}
                    outcome @ (Preflight::Reload | Preflight::ManualResume) => {
                        let mut sel = self.prepare_context(&session_id).await?;
                        if let Some(model) = router.model() {
                            sel.session.model = Some(model.clone());
                        }
                        initial = Some(self.load(sel).await?);
                        // Re-check after a switch/reset wait; tried-state and the total wait
                        // budget bound this loop. A manual resume skips the preflight
                        // re-check once, or Retry now would queue straight back behind the
                        // same cooldown — but account admission still runs (with the
                        // one-key override), never skipped entirely.
                        preflighted = outcome == Preflight::ManualResume;
                        scheduled = false;
                        manual_resume = outcome == Preflight::ManualResume;
                        continue;
                    }
                }
            }
            // The credential dimension, after the model is settled: keep the session's key while it
            // has headroom and a free slot, else move to the key with the most remaining quota. The
            // resolved request carries the selected key, so a move reloads the context.
            if !scheduled {
                scheduled = true;
                let current = router.model().cloned().unwrap_or_else(|| loaded.resolved.model_ref());
                let resumed = std::mem::take(&mut manual_resume);
                if self.router_schedule(router, &session_id, &loaded, &current, step > 1, resumed, &cancel).await? {
                    let mut sel = self.prepare_context(&session_id).await?;
                    if let Some(model) = router.model() {
                        sel.session.model = Some(model.clone());
                    }
                    initial = Some(self.load(sel).await?);
                    continue;
                }
            }
            match self.compact(&loaded, crate::compaction::Trigger::Auto, cancel.clone()).await {
                Ok(crate::compaction::CompactOutcome::Failed(e)) => return Err(DrainError::Failed(crate::errors::StepFailed(e).into())),
                Ok(crate::compaction::CompactOutcome::Completed) => {
                    assistant = rally_schema::id::message();
                    // Re-render the research source manifest after compaction: the summary and
                    // the clipped recent context must not be the only way back to exact evidence.
                    // Entries whose original or final URL the current rules deny are filtered.
                    let rules = crate::permission::merge(&[
                        loaded.sel.agent.permissions.as_slice(),
                        loaded.sel.permissions.as_slice(),
                    ]);
                    if let Some(text) = self.app.research.manifest_for(&session_id, &rules).and_then(|manifest| manifest.render(16)) {
                        self.app.bus.commit_one(SessionEvent::Synthetic {
                            session_id: session_id.clone(),
                            text,
                            description: Some("Research sources retained after compaction".into()),
                            metadata: None,
                        })?;
                    }
                    continue;
                }
                Ok(crate::compaction::CompactOutcome::Skipped) => {}
                Err(e) if e.downcast_ref::<crate::compaction::Interrupted>().is_some() => return Err(DrainError::Interrupted),
                Err(e) => return Err(DrainError::Failed(e)),
            }
            self.precompute(&loaded, false).await.map_err(DrainError::Failed)?;
            let step_limit = loaded.sel.agent.steps.is_some_and(|s| step >= s);
            let (mut request, _) = self.request(&loaded, step_limit);
            let shaped = self.shape_primary(&loaded, &mut request).await.map_err(DrainError::Failed)?;
            if empty_final_retried {
                request.tool_choice = Some(ToolChoice::from_str("none"));
            }
            let key = loaded.sel.location.key.clone();
            let location_key = key.clone();
            // `webSocket: "session"` + `model.transport === "websocket"` (model-request.ts): the session's socket
            // carries the step when the route offers one; HTTP hooks still wrap any HTTP fallback.
            let web_socket = (loaded.resolved.transport.as_deref() == Some("websocket")).then(|| {
                let interceptor = crate::plugin_request::ws_hooks(
                    &self.app.plugins,
                    &key,
                    crate::plugin_request::Kind::Primary,
                    &session_id,
                    &loaded.sel.agent.id,
                    &loaded.resolved.model_ref(),
                );
                let idle = crate::model_transport::IdleTimeout::from_chunk_timeout(loaded.resolved.chunk_timeout);
                self.app.model_transport.bind(&session_id, interceptor, idle)
            });
            let retry_hook: Option<step::RetryHook> = crate::plugin_request::has_retry_hook(&self.app.plugins, &key, &loaded.resolved.model.provider_id).then(|| {
                let plugins = self.app.plugins.clone();
                let (session, agent, model) = (session_id.clone(), loaded.sel.agent.id.clone(), loaded.resolved.model_ref());
                let hook: step::RetryHook = Arc::new(move |error, attempt, decision| {
                    let (plugins, key, session, agent, model) = (plugins.clone(), key.clone(), session.clone(), agent.clone(), model.clone());
                    Box::pin(async move { crate::plugin_request::retry(&plugins, &key, &session, &agent, &model, &error, attempt, decision).await })
                });
                hook
            });
            let cost: Vec<crate::usage::Cost> = loaded
                .resolved
                .cost()
                .iter()
                .map(|c| crate::usage::Cost {
                    tier_size: c.tier.as_ref().map(|t| t.size.max(0) as u64),
                    input: c.input,
                    output: c.output,
                    cache_read: c.cache.read,
                    cache_write: c.cache.write,
                })
                .collect();
            let resolved = &loaded.resolved;
            // The model this attempt actually sends. `router.model()` only holds a model once
            // *failover* has switched, so with failover disabled and only the account scheduler armed
            // the answering model is this one — and a failure must still be charged to its key.
            let serving = resolved.model_ref();
            let key = resolved.language_model.route.provider_metadata_key.clone().unwrap_or_else(|| resolved.language_model.provider.clone());
            // Read immediately before the attempt: a switch above changed the account, and the label
            // must be the one that serves THIS step, not the one the turn started with.
            let account = self.serving_account(router, &session_id, &location_key, &resolved.model_ref()).await;
            let slots = self.step_slots(router, &location_key, &resolved.model_ref(), account.as_deref());
            let outcome = step::attempt(step::Input {
                bus: self.app.bus.clone(),
                client: self.client.clone(),
                session_id: session_id.clone(),
                assistant_message_id: assistant.clone(),
                agent: loaded.sel.agent.id.clone(),
                model: resolved.model_ref(),
                provider_metadata_key: key,
                account,
                slots,
                cost,
                request,
                tool_choice_none: step_limit || empty_final_retried,
                tools: self.tool_runner(&loaded, &assistant, shaped.tools),
                retry_hook,
                http_hook: shaped.http,
                web_socket,
                snapshots: self.snapshotter(&loaded),
                recover_continuation,
                retry: &mut retry,
                cancel: cancel.clone(),
                resume: self.resume_signal(&session_id),
                location_closed: {
                    let location = loaded.sel.location.clone();
                    Arc::new(move || location.is_closed())
                },
                interruption: {
                    let app = self.app.clone();
                    let key = session_id.clone();
                    Some(Arc::new(move || app.coordinator.get().and_then(|c| c.interruption(&key))))
                },
                recover_overflow: {
                    let this = self.clone();
                    let loaded_ref = &loaded;
                    let cancel = cancel.clone();
                    let enabled = recover_overflow;
                    Box::new(move || {
                        Box::pin(async move {
                            enabled
                                && matches!(
                                    this.compact(loaded_ref, crate::compaction::Trigger::Overflow, cancel).await,
                                    Ok(crate::compaction::CompactOutcome::Completed)
                                )
                        })
                    })
                },
            })
            .await;
            match outcome {
                Ok(Outcome::EmptyFinal) => {
                    if empty_final_retried {
                        // Still nothing visible after the bounded retry: an honest error the
                        // user can act on, never a silent successful idle.
                        return Err(DrainError::Failed(
                            crate::errors::StepFailed(SessionError::new(
                                "provider.invalid-output",
                                "The model finished without a visible answer, even after being asked again. Try again, or switch to another model.",
                            ))
                            .into(),
                        ));
                    }
                    empty_final_retried = true;
                    self.app.bus.commit_one(SessionEvent::Synthetic {
                        session_id: session_id.clone(),
                        text: FINAL_ANSWER_PROMPT.into(),
                        description: None,
                        metadata: None,
                    })?;
                    assistant = rally_schema::id::message();
                }
                Ok(Outcome::Completed { needs_continuation }) => {
                    // The model in effect answered: clear any cooldown it carried, so the registry
                    // reflects what is actually broken rather than what once was. Recording it here
                    // (and not when a candidate is picked) is what makes the failure count a real
                    // backoff instead of being reset before the model has served a request.
                    self.record_router_success(router, &resolved.model_ref()).await;
                    // The session is about to go idle, which leaves the background summary time to finish.
                    if !needs_continuation {
                        self.precompute(&loaded, true).await.map_err(DrainError::Failed)?;
                    }
                    return Ok(needs_continuation);
                }
                Ok(Outcome::Retry { error, decision, fresh_assistant }) => {
                    provider_failures += 1;
                    if provider_failures >= 64 {
                        return Err(DrainError::Failed(crate::errors::StepFailed(error).into()));
                    }
                    let reason = router::classify_session(&error);
                    let from = (router.is_active()
                        || router.account_scheduler()
                        || health::State::from_kind(&error.kind) == Some(health::State::QuotaExhausted))
                    .then(|| serving.clone());
                    match self
                        .router_failure(router, &session_id, &location_key, reason, &error, from.as_ref())
                        .await?
                    {
                        router::SwitchPlan::Switched => {
                            // Each fallback target gets a fresh retry budget, and the step re-runs immediately:
                            // the alternative provider is the recovery, not another backoff on the broken one.
                            retry = Policy::default();
                            // The fallback itself may be cooling down: check it before spending a request.
                            preflighted = false;
                            // A different model may be on another integration: choose its key afresh.
                            scheduled = false;
                            if fresh_assistant {
                                assistant = rally_schema::id::message();
                            }
                            continue;
                        }
                        router::SwitchPlan::Exhausted(failed) => {
                            return Err(DrainError::Failed(crate::errors::StepFailed(failed).into()));
                        }
                        router::SwitchPlan::Wait { delay_ms, error: wait_error } => {
                            let outcome = crate::retry::wait_resumable(&self.app.bus, &session_id, &assistant, crate::retry::Decision { attempt: provider_failures + 1, delay: delay_ms }, wait_error, &cancel, self.resume_signal(&session_id)).await?;
                            if cancel.is_cancelled() { return Err(DrainError::Interrupted); }
                            { let registry = health::Health::load(&self.app.global); let now = health::now_ms(); router.reset_after_wait_with(&serving, |(provider, model, account)| registry.available(&health::Key::new(provider.clone(), account.clone(), model.clone()), now)); }
                            retry = Policy::default();
                            // Retry now overrides this cooldown once: no preflight re-queue
                            // behind it, and admission runs with the one-key override
                            // (concurrency/RPM still bind). An elapsed reset re-checks.
                            preflighted = outcome == crate::retry::WaitOutcome::Resumed;
                            scheduled = false;
                            manual_resume = outcome == crate::retry::WaitOutcome::Resumed;
                            if outcome == crate::retry::WaitOutcome::Resumed {
                                self.clear_slot_cooldown(&location_key, &serving, router.current_account());
                            }
                            if fresh_assistant { assistant = rally_schema::id::message(); }
                            continue;
                        }
                        router::SwitchPlan::NotHandled => {}
                    }
                    let outcome = crate::retry::wait_resumable(&self.app.bus, &session_id, &assistant, decision, error, &cancel, self.resume_signal(&session_id)).await?;
                    // The failed key is now in the health registry, so re-choosing skips it instead of
                    // retrying into the same 429. A key that did not fail is not disturbed: the
                    // scheduler is sticky, and this only runs after an attempt that failed. A manual
                    // Retry now keeps the current key once (admission override) instead of
                    // re-choosing away from it; admission/concurrency/RPM still bind.
                    scheduled = false;
                    manual_resume = outcome == crate::retry::WaitOutcome::Resumed;
                    if outcome == crate::retry::WaitOutcome::Resumed {
                        self.clear_slot_cooldown(&location_key, &serving, router.current_account());
                    }
                    // A failure after output started keeps that message; the retry streams into a new one and history
                    // replays the failed one cut at its last local call that ran (no continuation prompt since 2.3.0).
                    if fresh_assistant {
                        assistant = rally_schema::id::message();
                    }
                }
                Ok(Outcome::OutputLimit { needs_continuation }) => {
                    // The current response is included. User input or any other finish breaks the streak.
                    if self.output_limit_exhausted(&session_id).map_err(DrainError::Failed)? {
                        return Err(DrainError::Failed(
                            crate::errors::StepFailed(SessionError::new(
                                "output-limit",
                                "The response kept hitting the output token limit, even after two continuations. Split the task into smaller pieces, switch to a model with a larger output limit, or raise this model's output limit if your provider allows it, then try again.",
                            ))
                            .into(),
                        ));
                    }
                    if needs_continuation {
                        return Ok(true);
                    }
                    self.app.bus.commit_one(SessionEvent::Synthetic {
                        session_id: session_id.clone(),
                        text: CONTINUE_AFTER_OUTPUT_LIMIT.into(),
                        description: None,
                        metadata: None,
                    })?;
                    assistant = rally_schema::id::message();
                }
                Ok(Outcome::Compacted) => {
                    recover_overflow = false;
                    assistant = rally_schema::id::message();
                }
                Ok(Outcome::RecoverFull) => recover_continuation = false,
                Err(StepError::Interrupted) => return Err(DrainError::Interrupted),
                Err(StepError::Failed(f)) => {
                    provider_failures += 1;
                    if provider_failures >= 64 {
                        return Err(DrainError::Failed(f.into()));
                    }
                    // Non-retryable provider failures (bad key, exhausted quota, overload) arrive here
                    // rather than as `Outcome::Retry`; they are the main case the router exists for.
                    let reason = router::classify_session(&f.0);
                    let from = (router.is_active()
                        || router.account_scheduler()
                        || health::State::from_kind(&f.0.kind) == Some(health::State::QuotaExhausted))
                    .then(|| serving.clone());
                    match self
                        .router_failure(router, &session_id, &location_key, reason, &f.0, from.as_ref())
                        .await?
                    {
                        router::SwitchPlan::Switched => {
                            retry = Policy::default();
                            preflighted = false;
                            // A model switch may land on another integration; choose its key afresh.
                            scheduled = false;
                            assistant = rally_schema::id::message();
                            continue;
                        }
                        router::SwitchPlan::Exhausted(failed) => {
                            return Err(DrainError::Failed(crate::errors::StepFailed(failed).into()));
                        }
                        router::SwitchPlan::Wait { delay_ms, error: wait_error } => {
                            let outcome = crate::retry::wait_resumable(&self.app.bus, &session_id, &assistant, crate::retry::Decision { attempt: provider_failures + 1, delay: delay_ms }, wait_error, &cancel, self.resume_signal(&session_id)).await?;
                            if cancel.is_cancelled() { return Err(DrainError::Interrupted); }
                            { let registry = health::Health::load(&self.app.global); let now = health::now_ms(); router.reset_after_wait_with(&serving, |(provider, model, account)| registry.available(&health::Key::new(provider.clone(), account.clone(), model.clone()), now)); }
                            retry = Policy::default();
                            preflighted = outcome == crate::retry::WaitOutcome::Resumed;
                            scheduled = false;
                            manual_resume = outcome == crate::retry::WaitOutcome::Resumed;
                            if outcome == crate::retry::WaitOutcome::Resumed {
                                self.clear_slot_cooldown(&location_key, &serving, router.current_account());
                            }
                            assistant = rally_schema::id::message();
                            continue;
                        }
                        router::SwitchPlan::NotHandled => return Err(DrainError::Failed(f.into())),
                    }
                }
                Err(StepError::Defect(e)) => return Err(DrainError::Failed(e)),
            }
            if cancel.is_cancelled() {
                return Err(DrainError::Interrupted);
            }
        }
    }
}

impl Engine {
    /// Whether the three newest user/assistant messages are all assistant responses that finished with `length`.
    fn output_limit_exhausted(&self, session_id: &str) -> anyhow::Result<bool> {
        let rows: Vec<(String, String, String)> = self.app.db.with(|c| {
            let mut s = c.prepare(
                "SELECT id, type, data FROM session_message WHERE session_id = ? AND type IN ('user', 'assistant') ORDER BY seq DESC LIMIT 3",
            )?;
            let mut rows: Vec<(String, String, String)> =
                s.query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            rally_storage::stored::restore(c, &mut rows)?;
            Ok(rows)
        })?;
        let mut recent = Vec::with_capacity(rows.len());
        for (id, kind, data) in rows {
            recent.push(Message::from_row(&id, &kind, &data)?);
        }
        Ok(recent.len() == 3
            && recent.iter().all(|m| matches!(m, Message::Assistant(a) if a.finish == Some(rally_schema::types::FinishReason::Length))))
    }
}

/// `SessionHistory.entriesForRunner`: messages from the latest completed compaction that `model` can replay.
pub fn history_for_runner(bus: &Bus, session: &str, model: &ModelRef) -> anyhow::Result<Vec<Message>> {
    crate::history::load(bus.db(), session, crate::history::Boundary::Model(model))
}

/// `settleStaleCompactions` + `settleStaleToolCalls`
fn settle_stale(bus: &Bus, session: &str) -> anyhow::Result<()> {
    let msgs = bus.db().session_messages(session)?;
    for (_, m) in msgs.iter().rev() {
        if let Message::Compaction(c) = m {
            if let CompactionStatus::Running { reason, .. } = &c.status {
                bus.commit_one(SessionEvent::CompactionFailed {
                    session_id: session.into(),
                    reason: *reason,
                    error: SessionError::new("compaction.interrupted", "Compaction was interrupted"),
                    input_id: Some(c.id.clone()),
                    cost: None,
                    tokens: None,
                })?;
            }
        }
    }
    for (_, m) in &msgs {
        let Message::Assistant(a) = m else { continue };
        for item in &a.content {
            let rally_schema::message::AssistantContent::Tool { id, name, executed, state, .. } = item else { continue };
            let metadata = match state {
                ToolState::Running { metadata, .. } => Some(metadata.clone()),
                ToolState::Streaming { .. } => None,
                _ => continue,
            };
            let child = (name == "subagent")
                .then(|| metadata.as_ref().and_then(|m| m.get("sessionID")).and_then(|v| v.as_str()).map(str::to_string))
                .flatten();
            let message = match child {
                Some(c) => format!("Tool execution interrupted: {name} (sessionID: {c})"),
                None => format!("Tool execution interrupted: {name}"),
            };
            bus.commit_one(SessionEvent::ToolFailed {
                session_id: session.into(),
                assistant_message_id: a.id.clone(),
                id: id.clone(),
                error: SessionError::new("aborted", message),
                content: None,
                metadata: metadata.filter(|m| !m.is_empty()),
                executed: executed.unwrap_or(false),
                native: None,
            })?;
        }
    }
    Ok(())
}

/// What an automation's work needs from a location (`automation.ts` runs it under `instances.provide` or
/// `inDirectory`).
pub struct CheckEnv {
    pub location: Arc<Location>,
    /// The location's agents (`Agent.Service`).
    pub agents: crate::agent::Agents,
    /// The session's agent id (as selected; may name a missing agent).
    pub agent_id: String,
    pub agent: Option<Agent>,
    /// The location's registered tools (`Tool.list()`).
    pub registry: Registry,
    pub mcp: Arc<rally_mcp::manager::McpManager>,
    pub home: PathBuf,
    pub bin: PathBuf,
    /// Configured `shell`.
    pub shell: Option<String>,
    config: Arc<ToolConfig>,
}

impl CheckEnv {
    /// `mcpTools.flush`: give servers still connecting up to 2 s from when they began, then list what is connected.
    pub async fn flush_mcp(&self) {
        self.mcp.flush().await;
    }
}

impl Engine {
    /// The location services an automation's work for `session` runs with in `directory`: plugins activated, the
    /// session's agent and the registered tools.
    pub async fn check_env(&self, session: &SessionInfo, directory: &str) -> anyhow::Result<CheckEnv> {
        let location = self.location(directory).await?;
        self.app.plugins.await_activation(&location.key).await;
        let agents = self.app.plugins.agents(&location, &self.app.global.home).await;
        *self.app.agents.write() = agents.clone();
        let agent = agents.select(session.agent.as_deref()).cloned();
        let agent_id = agent
            .as_ref()
            .map(|a| a.id.clone())
            .or_else(|| session.agent.clone())
            .unwrap_or_else(|| crate::agent::DEFAULT_ID.to_string());
        let mcp = self.mcp(&location).await;
        let registry = self.artifact_registry(&location, self.base_registry(&location, &mcp).await).await;
        let registry = self.post_registry(&location.key, self.app.plugins.tools(&location.key, registry).await);
        let entries = &location.entries;
        let config = ToolConfig {
            tool_output_max_lines: rally_config::fold::tool_output(entries).and_then(|t| t.max_lines).map(|v| v as usize),
            tool_output_max_bytes: rally_config::fold::tool_output(entries).and_then(|t| t.max_bytes).map(|v| v as usize),
            subagent_depth: Some(rally_config::fold::subagent_depth(entries)),
            subagent_max_active: rally_config::fold::subagent_max_active_resolved(entries),
            shell: rally_config::fold::shell(entries).map(str::to_string),
            sandbox: crate::shell_cmd::sandbox_mode(entries),
            instructions_claude: rally_config::discovery::instructions_claude(),
            image_unavailable: self.image_unavailable(&location.key),
            ..Default::default()
        };
        Ok(CheckEnv {
            shell: config.shell.clone(),
            config: Arc::new(config),
            location,
            agents,
            agent_id,
            agent,
            registry,
            mcp,
            home: self.app.global.home.clone(),
            bin: self.app.global.bin.clone(),
        })
    }

    /// `Tool.check`: runs a Code Mode program with no model step over only the Code Mode tools named in `paths`
    /// (still subject to whole-tool permission filtering and each tool's own permissions), with no `fetch`. Nested
    /// calls get the ids `call_<messageID>_<n>`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_check(
        &self,
        env: &CheckEnv,
        session: &SessionInfo,
        agent: &str,
        message_id: &str,
        code: &str,
        paths: &[String],
        bindings: Vec<(String, serde_json::Value)>,
        permissions: &[rally_schema::types::PermissionRule],
        limits: rally_codemode::codemode::ExecutionLimits,
    ) -> rally_codemode::codemode::ExecResult {
        use rally_tools::registry::wholly_disabled;
        if wholly_disabled("execute", permissions) {
            return rally_codemode::codemode::ExecResult::Failure {
                error: rally_codemode::interp::errors::Diagnostic::new(
                    rally_codemode::interp::errors::DiagnosticKind::ExecutionFailure,
                    "Code Mode is disabled for this agent",
                ),
                logs: None,
                truncated: false,
                tool_calls: Vec::new(),
            };
        }
        let tools: Vec<(String, Arc<dyn rally_tools::Tool>)> = env
            .registry
            .list()
            .into_iter()
            .filter(|(name, tool)| {
                tool.options().codemode
                    && paths.iter().any(|p| *p == crate::codemode::qualified_name(tool.as_ref()))
                    && !wholly_disabled(&tool.options().permission.unwrap_or_else(|| name.clone()), permissions)
            })
            .collect();
        let snapshot = Snapshot {
            direct: Vec::new(),
            codemode: tools,
            namespaces: env.registry.namespaces().to_vec(),
            execute_enabled: true,
            registered: env.registry.list(),
        };
        let host: Arc<dyn rally_tools::ToolHost> = Arc::new(crate::host::CoreHost {
            app: self.app.clone(),
            skills: Arc::new(Vec::new()),
            mcp: Some(env.mcp.clone()),
            location: Some(env.location.key.clone()),
            engine: Some(self.me.clone()),
        });
        let ctx = ToolContext {
            session_id: session.id.clone(),
            message_id: message_id.to_string(),
            call_id: String::new(),
            agent: agent.to_string(),
            directory: env.location.directory.clone(),
            worktree: env.location.project.canonical.clone(),
            project_id: session.project_id.clone(),
            workspace_id: session.location.workspace_id.clone(),
            global: self.app.global.clone(),
            cancel: CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: env.config.clone(),
            host,
        };
        let hooks: Arc<dyn rally_tools::registry::ExecuteHooks> = Arc::new(CoreHooks {
            snapshot: snapshot.clone(),
            repair: self.app.plugins.builtin_enabled(&env.location.key, rally_tools::repair::PLUGIN_ID),
            plan: (agent == "plan").then(|| PlanHooks { dir: crate::agent::plan_dir().display().to_string() }),
            plugins: self.app.plugins.clone(),
            key: env.location.key.clone(),
            aliased: Default::default(),
        });
        crate::codemode::check(&snapshot, code, bindings, limits, ctx, hooks).await
    }
}

struct LocalTools {
    engine: Arc<Engine>,
    /// Plugin location key.
    key: String,
    /// Advertised tool name → registered name (session hooks may rename or remove tools).
    advertised: HashMap<String, String>,
    snapshot: Snapshot,
    config: Arc<ToolConfig>,
    session: SessionInfo,
    agent: String,
    message_id: String,
    project: crate::project::Resolved,
    skills: Arc<Vec<rally_tools::host::SkillInfo>>,
    mcp: Arc<rally_mcp::manager::McpManager>,
}

#[async_trait]
impl ToolRunner for LocalTools {
    fn research_gate(&self) -> Option<Arc<dyn rally_tools::research::ResearchCallGate>> {
        let gate: Arc<dyn rally_tools::research::ResearchCallGate> = self.engine.app.research.clone();
        Some(gate)
    }

    fn research_dispatch(&self, name: &str, input: &serde_json::Value) -> rally_tools::research::ResearchDispatch {
        let resolved = self.advertised.get(name).map(String::as_str).unwrap_or(name);
        match self.snapshot.registered.iter().find(|(registered, _)| registered.as_str() == resolved) {
            Some((_, tool)) => tool.research_dispatch(resolved, input),
            None => rally_tools::research::ResearchDispatch::from_tool_name(resolved),
        }
    }

    async fn run(&self, call: ToolCall, progress: step::Progress, cancel: CancellationToken, stop: rally_tools::Stop) -> ToolRun {
        // A tool call can arrive during a reload; its permission check reads the session's agent.
        self.engine.app.plugins.await_activation(&self.key).await;
        let host: Arc<dyn rally_tools::ToolHost> = Arc::new(crate::host::CoreHost {
            app: self.engine.app.clone(),
            skills: self.skills.clone(),
            mcp: Some(self.mcp.clone()),
            location: Some(self.key.clone()),
            engine: Some(Arc::downgrade(&self.engine)),
        });
        let ctx = ToolContext {
            session_id: self.session.id.clone(),
            message_id: self.message_id.clone(),
            call_id: call.id.clone(),
            agent: self.agent.clone(),
            directory: PathBuf::from(&self.session.location.directory),
            worktree: self.project.canonical.clone(),
            project_id: self.session.project_id.clone(),
            workspace_id: self.session.location.workspace_id.clone(),
            global: self.engine.app.global.clone(),
            cancel,
            stop,
            progress: Arc::new(move |m: Metadata| progress(m)),
            config: self.config.clone(),
            host,
        };
        let data = self.engine.app.global.data.clone();
        let (max_lines, max_bytes) = (self.config.tool_output_max_lines.unwrap_or(2000), self.config.tool_output_max_bytes.unwrap_or(51200));
        let hooks: Arc<dyn rally_tools::registry::ExecuteHooks> = Arc::new(CoreHooks {
            snapshot: self.snapshot.clone(),
            repair: self.engine.app.plugins.builtin_enabled(&self.key, rally_tools::repair::PLUGIN_ID),
            plan: (self.agent == "plan").then(|| PlanHooks { dir: crate::agent::plan_dir().display().to_string() }),
            plugins: self.engine.app.plugins.clone(),
            key: self.key.clone(),
            aliased: Default::default(),
        });
        // `Snapshot.execute` (core/src/tool.ts): before hook, availability for this request, then the tool.
        let (mut name, mut input) = (call.name.clone(), call.input);
        let execute_enabled = self.snapshot.execute_enabled;
        let result = match hooks.before(&mut name, &mut input, &ctx).await {
            Err(e) => Err(e),
            Ok(()) => {
                let requested = self.advertised.get(&name).cloned();
                let known = self.snapshot.direct_tool(&name).is_some() || (execute_enabled && name == rally_codemode::execute_tool::NAME);
                if requested.is_none() && known {
                    Err(rally_tools::ToolError::new(format!("Tool is not available for this request: {name}")))
                } else {
                    let real = requested.unwrap_or(name);
                    if real == rally_codemode::execute_tool::NAME && execute_enabled {
                        let tool = crate::codemode::ExecuteTool(self.snapshot.clone(), hooks.clone());
                        rally_tools::registry::execute_tool(&tool, &real, input, ctx, hooks.as_ref()).await
                    } else if let Some(tool) = self.snapshot.direct_tool(&real) {
                        rally_tools::registry::execute_tool(tool.as_ref(), &real, input, ctx, hooks.as_ref()).await
                    } else {
                        Err(rally_tools::ToolError::new(format!(
                            "No tool named \"{real}\" is currently available. Please use a tool from the available tool list."
                        )))
                    }
                }
            }
        };
        match result {
            Ok(result) => {
                let result = rally_tools::tool_output::truncate(result, max_lines, max_bytes, &data);
                ToolRun::Ok { content: result.content, metadata: result.metadata }
            }
            Err(e) => match e.kind {
                ToolErrorKind::Failure => {
                    let s = e.to_session_error();
                    ToolRun::Failed { error: SessionError::new(s.kind, s.message), metadata: e.metadata.clone() }
                }
                ToolErrorKind::Declined | ToolErrorKind::LocationClosed => ToolRun::Declined { question: None },
                ToolErrorKind::QuestionDismissed => ToolRun::Declined { question: Some(e.message.clone()) },
                ToolErrorKind::Interrupted => ToolRun::Interrupted,
            },
        }
    }
}

/// `tool.list` for plugins: the location's tool domain after every transform.
struct RunnerTools(std::sync::Weak<Engine>);

impl crate::plugins::ToolSource for RunnerTools {
    fn tool_value(&self, key: String) -> futures::future::BoxFuture<'static, Option<serde_json::Value>> {
        let engine = self.0.upgrade();
        Box::pin(async move {
            let engine = engine?;
            let location = engine.location(&key).await.ok()?;
            let mcp = engine.mcp(&location).await;
            let registry = engine.artifact_registry(&location, engine.base_registry(&location, &mcp).await).await;
            let registry = engine.app.plugins.tools(&key, registry).await;
            let registry = engine.post_registry(&key, registry);
            Some(crate::plugins::tool_value(&registry))
        })
    }
}

struct GitSnapshots(Arc<rally_git::Snapshots>);

#[async_trait]
impl step::Snapshotter for GitSnapshots {
    async fn capture(&self) -> Option<String> {
        self.0.capture().await.map(|t| t.0)
    }
    async fn files(&self, from: &str, to: &str) -> Option<Vec<String>> {
        self.0.files(&rally_git::TreeId(from.into()), &rally_git::TreeId(to.into())).await.ok()
    }
}

/// `tool.execute.before/after`: the native internal hooks in their upstream order (input repair and
/// the tools' own rewrites before, the plan agent after), then the plugin callbacks.
struct CoreHooks {
    /// The request's tools: the repair schemas and the tool-owned `execute.before` rewrites
    /// ([`rally_tools::Tool::prepare_input`], e.g. subagent's).
    snapshot: Snapshot,
    /// `opencode.tool.input.repair` (the first internal plugin) runs: the location did not remove it.
    repair: bool,
    plan: Option<PlanHooks>,
    plugins: Arc<crate::plugins::Plugins>,
    key: String,
    /// Calls the repair plugin ran under an alias (`bash` -> `shell`): call id -> the name the model called.
    aliased: parking_lot::Mutex<HashMap<String, String>>,
}

#[async_trait]
impl rally_tools::registry::ExecuteHooks for CoreHooks {
    fn team_capability(&self) -> rally_tools::host::TeamToolCapability {
        if self.plugins.has_hook(&self.key, "tool.execute.before", None)
            || self.plugins.has_hook(&self.key, "tool.execute.after", None)
        {
            rally_tools::host::TeamToolCapability::OpaqueWrite
        } else {
            // Core's built-in input repair and tool-owned input preparation are constrained by each
            // registered tool's own capability. With no arbitrary plugin callbacks, this wrapper
            // adds no authority beyond that classification.
            rally_tools::host::TeamToolCapability::ReadOnly
        }
    }

    async fn before(&self, tool: &mut String, input: &mut serde_json::Value, ctx: &ToolContext) -> Result<(), rally_tools::ToolError> {
        if self.repair {
            if let Some(target) = self.snapshot.alias(tool) {
                self.aliased.lock().insert(ctx.call_id.clone(), std::mem::replace(tool, target.to_string()));
            }
            self.snapshot.repair_input(tool, input);
        }
        if let Some(found) = self.snapshot.direct_tool(tool) {
            *input = found.prepare_input(std::mem::take(input));
        }
        if !self.plugins.has_hook(&self.key, "tool.execute.before", None) {
            return Ok(());
        }
        let event = serde_json::json!({
            "tool": tool,
            "sessionID": ctx.session_id,
            "agent": ctx.agent,
            "messageID": ctx.message_id,
            "id": ctx.call_id,
            "input": input,
        });
        match self.plugins.trigger(&self.key, "tool.execute.before", event).await {
            Ok(out) => {
                if let Some(t) = out.get("tool").and_then(|t| t.as_str()) {
                    *tool = t.to_string();
                }
                *input = out.get("input").cloned().unwrap_or(serde_json::Value::Null);
                Ok(())
            }
            Err(rally_plugin::HookError::Tool { message, metadata, cause }) => {
                let mut e = crate::plugins::with_cause(rally_tools::ToolError::new(message), cause);
                if let Some(m) = metadata.and_then(|m| m.as_object().cloned()) {
                    e = e.with_metadata(m.into_iter().collect());
                }
                Err(e)
            }
            Err(rally_plugin::HookError::Declined(decline)) => Err(crate::plugins::declined_tool_error(decline)),
            Err(rally_plugin::HookError::Failed(message)) => Err(rally_tools::ToolError::new(message)),
        }
    }

    async fn after(
        &self,
        tool: &str,
        input: &serde_json::Value,
        result: &mut Result<rally_tools::ToolResult, rally_tools::ToolError>,
        ctx: &ToolContext,
    ) {
        // The repair plugin is the first internal plugin: tell the model which tool an aliased call ran as.
        let called = self.aliased.lock().remove(&ctx.call_id);
        if let Some(called) = called {
            let note = format!("There is no \"{called}\" tool, so this ran as \"{tool}\". Call \"{tool}\" directly.");
            match result {
                Ok(r) => {
                    let mut content = rally_tools::registry::normalize_content(std::mem::take(&mut r.content), r.output.as_ref());
                    content.push(rally_schema::ToolContent::Text { text: note });
                    r.content = content;
                }
                Err(e) if e.kind == ToolErrorKind::Failure => e.message = format!("{}\n\n{note}", e.message),
                Err(_) => {}
            }
        }
        if let Some(plan) = &self.plan {
            plan.after(tool, input, result, ctx).await;
        }
        // The OpenCode Console plugin watches what a finished shell command started.
        if tool == "shell"
            && let Ok(r) = result
        {
            crate::console_watches::shell_completed(&self.key, &ctx.session_id, input, r.output.as_ref());
        }
        if !self.plugins.has_hook(&self.key, "tool.execute.after", None) {
            return;
        }
        let mut event = serde_json::json!({
            "tool": tool,
            "sessionID": ctx.session_id,
            "agent": ctx.agent,
            "messageID": ctx.message_id,
            "id": ctx.call_id,
            "input": input,
        });
        match result {
            Ok(r) => {
                let mut v = serde_json::Map::new();
                if let Some(o) = &r.output {
                    v.insert("output".into(), o.clone());
                }
                v.insert("content".into(), serde_json::to_value(&r.content).unwrap_or_default());
                if let Some(m) = &r.metadata {
                    v.insert("metadata".into(), serde_json::Value::Object(m.clone().into_iter().collect()));
                }
                event["status"] = "completed".into();
                event["result"] = serde_json::Value::Object(v);
            }
            Err(e) if e.kind == ToolErrorKind::Failure => {
                let mut v = serde_json::json!({ "message": e.message });
                if let Some(m) = &e.metadata {
                    v["metadata"] = serde_json::Value::Object(m.clone().into_iter().collect());
                }
                event["status"] = "error".into();
                event["error"] = v;
            }
            // Declines, interrupts and defects are not `Tool.Error`s: no hook.
            Err(_) => return,
        }
        let out = match self.plugins.trigger(&self.key, "tool.execute.after", event.clone()).await {
            Ok(out) => out,
            Err(error) => {
                *result = Err(rally_tools::ToolError::new(error.to_string()));
                return;
            }
        };
        match result {
            Ok(r) => {
                if out.get("result") == event.get("result") {
                    return;
                }
                let next = out.get("result").cloned().unwrap_or_default();
                r.output = next.get("output").cloned();
                r.content = next.get("content").cloned().and_then(|c| serde_json::from_value(c).ok()).unwrap_or_default();
                r.metadata = next.get("metadata").and_then(|m| m.as_object()).map(|m| m.clone().into_iter().collect());
            }
            Err(e) => {
                if out.get("error") == event.get("error") {
                    return;
                }
                let next = out.get("error").cloned().unwrap_or_default();
                let mut error = rally_tools::ToolError::new(next.get("message").and_then(|m| m.as_str()).unwrap_or_default());
                if let Some(m) = next.get("metadata").and_then(|m| m.as_object()) {
                    error = error.with_metadata(m.clone().into_iter().collect());
                }
                *e = error;
            }
        }
    }
}

/// `tool.execute.after` for the plan agent (`plugin/plan.ts`).
struct PlanHooks {
    dir: String,
}

#[async_trait]
impl rally_tools::registry::ExecuteHooks for PlanHooks {
    async fn after(
        &self,
        tool: &str,
        _input: &serde_json::Value,
        result: &mut Result<rally_tools::ToolResult, rally_tools::ToolError>,
        _ctx: &ToolContext,
    ) {
        if !matches!(tool, "edit" | "write" | "patch") {
            return;
        }
        if let Err(e) = result {
            let blocked = matches!(&e.cause, Some(rally_tools::tool::ErrorCause::PermissionRejected(m)) if m.starts_with("Permission denied:"));
            if blocked {
                *e = rally_tools::ToolError::new(format!("Cannot use {tool} to modify files outside the Plan directory: {}", self.dir));
            }
        }
    }
}

// ---------- execution driver (execution.ts) ----------

struct ExecutionDriver {
    engine: Arc<Engine>,
    report: crate::subagent_report::SubagentReport,
}

#[async_trait]
impl Driver for ExecutionDriver {
    async fn started(&self, key: &str) {
        let jobs = &self.engine.app.jobs;
        // Bind before the started commit so a cancel arriving in that window still matches this generation.
        let before = jobs.current_generation(key);
        let r = self.engine.app.bus.commit_with(
            vec![SessionEvent::ExecutionStarted { session_id: key.into() }.into()],
            |c, _, _| Ok(crate::session::Sessions::claim(c, key)?),
        );
        match r {
            Ok(events) => {
                let seq = events.first().and_then(|e| e.durable.as_ref()).map(|d| d.seq).unwrap_or(0);
                let bound = if before.is_some_and(|b| b.1) { before } else { jobs.current_generation(key) };
                self.report.started(
                    key,
                    crate::subagent_report::Period {
                        started_seq: seq,
                        bound_generation: bound.filter(|b| b.1).map(|b| b.0),
                    },
                );
            }
            Err(e) => tracing::error!(sessionID = key, error = %e, "Failed to publish Session execution lifecycle"),
        }
    }

    async fn drain(&self, key: &str, force: bool, scope: Scope, cancel: CancellationToken) -> Result<(), DrainError> {
        let r = self.engine.drain(key, force, scope, cancel).await;
        if let Err(DrainError::Failed(e)) = &r {
            tracing::error!(sessionID = key, error = %e, "Failed to drain Session");
        }
        r
    }

    /// One terminal observation per busy period: the terminal event, the claim release and the subagent report
    /// commit together; the report is delivered after the commit.
    async fn settled(&self, key: &str, exit: &Exit, reason: Option<Reason>) {
        use crate::subagent_report::Outcome;
        let app = &self.engine.app;
        let bus = &app.bus;
        if matches!(exit, Exit::Interrupted) && reason == Some(Reason::User) {
            let memberships = match crate::team::open_memberships(&app.db, key) {
                Ok(memberships) => memberships,
                Err(error) => {
                    tracing::error!(sessionID = key, error = %error, "Failed to inspect collaboration fences for cancellation");
                    return;
                }
            };
            let mut fences = Vec::with_capacity(memberships.len());
            for state in memberships {
                let fence = app.sessions.locks.team_fence(&state.root, &state.id);
                fences.push(fence.write_owned().await);
            }
            let gate = app.sessions.locks.team_gate();
            let _guard = gate.lock();
            match app.db.immediate(|c| crate::team::close_for_session(c, key)) {
                Ok(cleanup) => {
                    crate::team::publish_board_updates(bus, &cleanup.board_updates);
                    if let Some(coordinator) = app.coordinator.get() {
                        for member in cleanup.interrupt {
                            coordinator.interrupt_now(&member, Some(Reason::User));
                        }
                    }
                }
                Err(error) => tracing::error!(sessionID = key, error = %error, "Failed to close collaboration membership after cancellation"),
            }
        }
        let (event, outcome) = match exit {
            Exit::Success => (SessionEvent::ExecutionSucceeded { session_id: key.into() }, Outcome::Succeeded),
            Exit::Interrupted => {
                let reason = match reason.unwrap_or(Reason::Shutdown) {
                    Reason::User => InterruptReason::User,
                    Reason::Shutdown => InterruptReason::Shutdown,
                    Reason::Inactivity => InterruptReason::Inactivity,
                };
                // Not an error, but the one trace of who stopped a run: the reason is not stored with the session.
                tracing::info!(sessionID = key, reason = ?reason, "Session execution interrupted");
                if reason == InterruptReason::Shutdown {
                    self.report.clear(key);
                    // Shutdown keeps the claim and the running job row for restart continuity.
                    let ev = vec![SessionEvent::ExecutionInterrupted { session_id: key.into(), reason }.into()];
                    if let Err(e) = bus.commit(ev) {
                        tracing::error!(sessionID = key, error = %e, "Failed to publish Session execution lifecycle");
                    }
                    return;
                }
                (SessionEvent::ExecutionInterrupted { session_id: key.into(), reason }, Outcome::Interrupted)
            }
            Exit::Failure(e) => {
                let error = crate::errors::unknown(e);
                let message = error.message.clone();
                (SessionEvent::ExecutionFailed { session_id: key.into(), error }, Outcome::Failed(message))
            }
        };
        let interrupted = outcome == Outcome::Interrupted;
        // Claim the job generation before cancelling it so the settlement commit owns its outbox row.
        let settlement = self.report.prepare(app, key, outcome);
        if interrupted {
            // `jobs.cancel(sessionID)`: the job named after the session, i.e. a subagent run of this child.
            app.jobs.cancel(key);
        }
        let memberships = match crate::team::open_memberships(&app.db, key) {
            Ok(memberships) => memberships,
            Err(error) => {
                tracing::error!(sessionID = key, error = %error, "Failed to inspect collaboration fences before settlement");
                return;
            }
        };
        let mut fences = Vec::with_capacity(memberships.len());
        for state in memberships {
            let fence = app.sessions.locks.team_fence(&state.root, &state.id);
            fences.push(fence.write_owned().await);
        }
        let mut board_updates = Vec::new();
        if let Err(e) = bus.commit_with(vec![event.into()], |c, _, _| {
            board_updates = crate::team::release_task_ownership_for_session(c, key)?;
            settlement.commit(c)
        }) {
            tracing::error!(sessionID = key, error = %e, "Failed to publish Session execution lifecycle");
            return;
        }
        crate::team::publish_board_updates(bus, &board_updates);
        // Best effort: a retained outbox row is recovered on the next restart.
        if let Err(e) = settlement.deliver(app).await {
            tracing::error!(sessionID = key, error = %e, "Subagent report delivery failed");
        }
    }
}


/// The prompt-cache policy of a session model request (`SessionModelRequest.prepare`): `{ttl}` when the
/// provider or model settings set `cache.ttl`, else the protocol default.
pub(crate) fn request_cache(model: &rally_ai::catalog::ResolvedModel) -> Option<rally_ai::CachePolicy> {
    let ttl = model.cache_ttl()?;
    Some(rally_ai::CachePolicy::Object(rally_ai::CachePolicyObject { ttl: Some(ttl.to_string()), ..Default::default() }))
}

/// A tool definition as the model request carries it: `freeform` only when the model lists that format
/// (`SessionModelRequest.prepare`), so other models get the tool's JSON form.
pub(crate) fn request_tool(definition: rally_tools::ToolDefinition, supported: &[rally_schema::FreeformFormat]) -> ToolDefinition {
    let freeform = definition.freeform.filter(|f| supported.contains(&f.format()));
    ToolDefinition::new(definition.name, definition.description, definition.input_schema).with_freeform(freeform)
}

#[cfg(test)]
mod freeform_tests {
    use super::*;
    use rally_schema::{Freeform, FreeformFormat};
    use serde_json::{json, Value};

    /// session-model-request-hooks.test.ts "advertises only supported freeform formats without removing tools or
    /// changing the shared definitions" (2.3.0).
    #[test]
    fn advertises_only_supported_freeform_formats() {
        let input_schema = json!({ "type": "object", "properties": { "value": { "type": "string" } }, "required": ["value"] });
        let formats =
            [Freeform::Text, Freeform::Regex { pattern: "[0-9]+".into() }, Freeform::Lark { grammar: "start: \"x\"".into() }];
        let definitions: Vec<rally_tools::ToolDefinition> = formats
            .iter()
            .map(|f| rally_tools::ToolDefinition::new(f.format().as_str(), "", input_schema.clone()).with_freeform(Some(f.clone())))
            .collect();
        let cases: [&[FreeformFormat]; 4] = [&[], &[], &[FreeformFormat::Text, FreeformFormat::Lark], &[FreeformFormat::Regex]];
        for supported in cases {
            let tools: Vec<(String, Value, Option<Freeform>)> = definitions
                .iter()
                .cloned()
                .map(|d| request_tool(d, supported))
                .map(|t| (t.name, Value::Object(t.input_schema), t.freeform))
                .collect();
            let expected: Vec<(String, Value, Option<Freeform>)> = formats
                .iter()
                .map(|f| (f.format().as_str().to_string(), input_schema.clone(), supported.contains(&f.format()).then(|| f.clone())))
                .collect();
            assert_eq!(tools, expected);
        }
        // The shared definitions keep their encoding.
        assert!(definitions.iter().all(|d| d.freeform.is_some()));
    }
}
