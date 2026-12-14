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
use crate::publisher::{
    classify_cost, prompt_tokens, HookAccounting, Measurement, PromptEstimate, RequestAccounting, RequestPurpose,
    RequestStatus, TokenAccounting,
};
use crate::router::{self, Reason as RouterReason, Router, Switch};
use crate::step::{self, Outcome, StepError, ToolCall, ToolRun, ToolRunner};

pub const CONTINUE_AFTER_OUTPUT_LIMIT: &str = "Your last response hit the output token limit (stop reason: length). Do not apologize, recap, or repeat yourself. Break the remaining work into smaller pieces.";

/// Whether the router's configuration problem has already been announced. Process-wide on purpose:
/// the config is read from disk each turn, so without this a single typo would be repeated in every
/// session's transcript forever.
static POLICY_WARNED: AtomicBool = AtomicBool::new(false);

/// Prompt assemblies and estimates in this process, for HO-03's acceptance test (one per step).
/// Debug builds only, so a release binary carries no counter.
#[cfg(debug_assertions)]
static ESTIMATE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times a prompt was assembled and estimated. For tests: HO-03 requires one per step.
#[doc(hidden)]
#[cfg(debug_assertions)]
pub fn estimate_calls() -> u64 {
    ESTIMATE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
}

pub struct Engine {
    pub app: Arc<App>,
    pub models: Models,
    pub client: Client,
    pub registry: Registry,
    pub shell: Arc<rally_tools::shell::service::ShellService>,
    locations: Mutex<HashMap<String, Arc<Location>>>,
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
    /// Automations (`experimental.automations`).
    pub automations: Arc<crate::automation::Automations>,
    /// Tools tests register in every location after the built-ins (a stand-in for a plugin's tool transform).
    #[doc(hidden)]
    pub extra_tools: Mutex<Vec<Arc<dyn rally_tools::Tool>>>,
    /// Checkpoints whose reload report was already published, so the event fires once per
    /// compaction instead of on every request that reloads the same checkpoint (HO-16).
    reload_reported: Mutex<std::collections::HashSet<String>>,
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

/// The sizing decisions of one built request, kept beside the request so HO-37 can record them
/// without recomputing them.
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestSize {
    pub anchor_measured: u64,
    pub remainder_estimated: u64,
    /// The measured part came from a real provider response (otherwise it is a character estimate).
    pub anchored: bool,
    pub output_limit: u64,
    pub context_limit: u64,
    pub ceiling: Option<u64>,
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
            reload_reported: Mutex::new(Default::default()),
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
            match locations.get(directory) {
                Some(existing) => (existing.clone(), false),
                None => {
                    locations.insert(directory.to_string(), loc.clone());
                    (loc, true)
                }
            }
        };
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
        // HO-08: deferred MCP/plugin disclosure is opt-in. With `execute` advertised the CodeMode
        // catalog is already the disclosure mechanism, so the bridge only applies to the direct case.
        let search = rally_config::fold::tool_search(&location.entries).then(|| rally_tools::registry::ToolSearchConfig {
            manifest_tokens: rally_config::fold::tool_search_manifest_tokens(&location.entries),
        });
        let snapshot = registry.snapshot_with(&permissions, search);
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
        // `instructions.budget.mcp_instructions` applies per server; with no budget declared the
        // source is exactly the unbudgeted one (HO-04).
        let budgets = rally_config::fold::instruction_budget(&location.entries);
        let (mcp_source, _) = instructions::mcp_source_budgeted(summaries, &budgets);
        sources.insert(0, mcp_source);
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

    /// `registry` with the `opencode.tool.artifact` tools where `experimental.artifacts` is on (their
    /// description names the location's artifact providers, which plugins transform).
    pub async fn artifact_registry(&self, location: &Arc<Location>, mut registry: Registry) -> Registry {
        if !self.app.plugins.builtin_enabled(&location.key, crate::artifact::tools::PLUGIN_ID) {
            return registry;
        }
        let tools = crate::artifact::tools::tools(&self.app, location).await;
        crate::artifact::tools::insert(&mut registry, tools);
        registry
    }

    /// The native tool registry of a location: built-ins plus its MCP tools.
    pub async fn base_registry(&self, location: &Location, mcp: &Arc<rally_mcp::manager::McpManager>) -> Registry {
        let key = location.key.as_str();
        let mut registry = self.registry.clone();
        // `opencode.tool.todo` adds `todowrite` only while the `todo` flag is on (`Flag.enabled("todo")`).
        if !rally_config::flag::enabled(&location.entries, "todo") {
            registry.remove(rally_tools::tools::todo::NAME);
        }
        // `opencode.tool.image-generate` registers its tool only while an image model is available. It is on by
        // default; `experimental.image_generate: false` is still honored for configs from when it was opt-in.
        let image_models = match self.models.catalog_at(&location.entries, Some(key)).await {
            Ok(catalog) => !catalog.available_models_of(&["image".to_string()]).is_empty(),
            Err(_) => false,
        };
        let image_off = matches!(rally_config::fold::image_generate(&location.entries), Some(rally_config::schema::ImageGenerate::Enabled(false)));
        if !image_models || image_off {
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
        // `opencode.tool.automation` adds its tools only while `experimental.automations` is on.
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
        // `opencode.tool.skill` also offers staged skill proposals while agent-authored skills are on.
        if rally_config::fold::skill_lifecycle(&location.entries).agent_authored()
            && self.app.plugins.enabled(key).is_none_or(|enabled| enabled.iter().any(|e| e == "opencode.tool.skill"))
        {
            crate::plugins::insert_tools(
                &mut registry,
                "opencode.tool.skill",
                vec![Arc::new(rally_tools::tools::skill::SkillManageTool)],
            );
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
        // `instructions.budget`: per-source caps. With none declared every source is exactly the
        // unbudgeted one, so a default configuration is unchanged (HO-04).
        let budgets = rally_config::fold::instruction_budget(&location.entries);
        let (skill, _) = instructions::skill_source_budgeted(skills, &budgets);
        let (discovery, _) = instructions::discovery_source_budgeted(discovery, &budgets);
        let mut list = vec![
            skill,
            discovery,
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
        // HO-19/HO-20: the repository map is an optional, explicitly budgeted context item. It is
        // an ordinary instruction source, so the single estimate counts it and the reload/epoch
        // contract applies; it is off by default and never walks another project's directory.
        let repo_map = rally_config::fold::repo_map(&location.entries);
        if repo_map.enabled() {
            let cap = budgets
                .repo_map
                .as_ref()
                .filter(|b| matches!(b.unit.unwrap_or(rally_config::schema::InstructionBudgetUnit::Tokens), rally_config::schema::InstructionBudgetUnit::Tokens))
                .map(|b| b.limit)
                .unwrap_or(u64::MAX);
            if let Some(source) = crate::discovery::repo_map_source(
                std::path::Path::new(&session.location.directory),
                &g.cache.join("repomap"),
                repo_map.budget_tokens().min(cap),
            ) {
                list.push(source);
            }
        }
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
        // The reload policy runs beside a checkpoint: re-attach what it keeps, report what it
        // dropped (HO-16). rally.db is only read; the model-visible view is what changes.
        // `compaction.reload_contract` gates it: off restores the plain history read.
        let settings = crate::compaction::Settings::from_entries(&sel.location.entries);
        let (mut messages, reload) = if settings.reload_contract {
            history_for_runner_with_reload(&self.app.bus, &sel.session.id, &resolved.model_ref())?
        } else {
            (history_for_runner(&self.app.bus, &sel.session.id, &resolved.model_ref())?, Default::default())
        };
        // `handoff.enabled` gates the handoff artifact on its own, inside the reload contract.
        // The handoff is the synthetic message the reload inserts right after the checkpoint; it
        // is dropped from the model-visible view here, and the stored rows are untouched.
        if !rally_config::fold::handoff_enabled(&sel.location.entries) {
            messages.retain(|message| !is_reloaded_handoff(message));
        }
        if !reload.checkpoint.is_empty() && self.reload_reported.lock().insert(reload.checkpoint.clone()) {
            self.app.bus.publish_session_ephemeral(
                &sel.session.id,
                "session.compaction.reloaded",
                serde_json::to_value(&reload).unwrap_or_default(),
            );
        }
        let rendered = crate::instruction_state::initial_keyed(&self.app.bus, &sel.session.id, &sel.sources)?;
        let initial = crate::instructions::join(&rendered);
        let websearch_disabled = self.websearch_disabled(&sel).await;
        Ok(Loaded { sel, resolved, messages, initial, rendered, websearch_disabled })
    }

    /// `opencode.tool.websearch`'s hook: `websearch.default()` fails with `WebSearch.Disabled`, or there are no
    /// providers (policy can remove every one, and the model shouldn't be offered a tool that can't search).
    async fn websearch_disabled(&self, sel: &Selected) -> bool {
        let Some(websearch) = self.app.plugins.websearch_for(&sel.location.key) else { return false };
        if let Some(selection) = crate::plugins::config_websearch_selection(&sel.location.entries) {
            websearch.set_config_selection(Some(selection));
        }
        matches!(websearch.default_provider().await, Err(rally_tools::websearch::WebSearchError::Disabled))
            || websearch.providers().await.is_empty()
    }

    async fn prepare_context(&self, session_id: &str) -> anyhow::Result<Selected> {
        let sel = self.select(session_id).await?;
        crate::instruction_state::prepare(&self.app.bus, &sel.sources, session_id)?;
        Ok(sel)
    }

    /// HO-09: the advertised-tool preset of the running agent, if its definition declares one.
    /// The agent documents are folded here because the resolved agent does not carry this field.
    fn tool_selection(&self, loaded: &Loaded) -> Option<rally_tools::tool::ToolSelection> {
        let documents = rally_config::sources::agent_documents(&loaded.sel.location.entries);
        let folded = rally_config::fold::agents(&documents, &self.app.global.home, Default::default());
        let tools = folded.agents.get(&loaded.sel.agent.id)?.tools.as_ref()?;
        Some(rally_tools::tool::ToolSelection {
            preset: match tools.preset.unwrap_or(rally_config::schema::ToolPreset::Full) {
                rally_config::schema::ToolPreset::Full => rally_tools::tool::ToolPreset::Full,
                rally_config::schema::ToolPreset::Core => rally_tools::tool::ToolPreset::Core,
            },
            include: tools.include.clone().unwrap_or_default(),
            exclude: tools.exclude.clone().unwrap_or_default(),
        })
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
        }
    }

    /// Build the primary request (`baseTranscript` + `request.primary`).
    /// The request plus what the builder knew when it sized it (HO-37 records the second part;
    /// the request itself is unchanged).
    pub fn request_with_size(&self, loaded: &Loaded, step_limit: bool) -> (LLMRequest, Vec<String>, RequestSize) {
        self.request_with_size_for(loaded, step_limit, crate::compaction::AnchorPolicy::Request)
    }

    /// [`Self::request_with_size`] with an explicit anchor policy: the request path is strict about
    /// the measured response it trusts, the context-size checks are not.
    pub fn request_with_size_for(
        &self,
        loaded: &Loaded,
        step_limit: bool,
        anchor: crate::compaction::AnchorPolicy,
    ) -> (LLMRequest, Vec<String>, RequestSize) {
        #[cfg(debug_assertions)]
        ESTIMATE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ctx = self.definition_context(loaded);
        let selection = self.tool_selection(loaded);
        let defs = loaded.sel.snapshot.definitions_selected(&ctx, crate::codemode::execute_definition(&loaded.sel.snapshot), selection.as_ref());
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
        // The estimate is the request itself (system parts, tools, messages, step-limit tail), so
        // it cannot describe a different request than the one sent. `session.context` hooks run
        // after this sizing and may still grow the request: `prompt::output_limit` keeps a 15%
        // margin on the estimated remainder (plus the window headroom) for exactly that.
        let (anchor_measured, remainder_estimated, anchored) =
            crate::compaction::estimate_prompt_request_with(loaded, &req, self.estimator(loaded), anchor);
        let estimate = (anchor_measured, remainder_estimated);
        let max = crate::prompt::output_limit(model.output_limit().max(0) as u64, model.context_limit().max(0) as u64, Some(estimate), crate::prompt::WINDOW_HEADROOM);
        req.generation = Some(GenerationOptions { max_tokens: Some(max as f64), ..Default::default() });
        self.session_http(&loaded.sel.session, &mut req);
        req.cache = request_cache(model);
        let settings = crate::compaction::Settings::from_entries(&loaded.sel.location.entries);
        let limit = model.limit();
        let ceiling = crate::compaction::calculate_ceiling(limit.context, limit.input, settings.buffer.as_ref());
        let size = RequestSize {
            anchor_measured,
            remainder_estimated,
            anchored,
            output_limit: max as u64,
            context_limit: model.context_limit().max(0) as u64,
            ceiling: ceiling.map(|c| c.max(0) as u64),
        };
        (req, names, size)
    }

    pub fn request(&self, loaded: &Loaded, step_limit: bool) -> (LLMRequest, Vec<String>) {
        let (request, names, _) = self.request_with_size(loaded, step_limit);
        (request, names)
    }

    /// The per-session request headers and prompt cache key every model request of a session carries
    /// (`SessionModelRequest.prepare`: primary, compaction, title and generate requests alike).
    pub(crate) fn session_http(&self, s: &SessionInfo, req: &mut LLMRequest) {
        let affinity = cache_affinity(s, cache_key_policy());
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
        req.prompt_cache_key = Some(prompt_cache_key_of(&affinity));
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
        if let Some(selection) = crate::plugins::config_websearch_selection(entries)
            && let Some(websearch) = self.app.plugins.websearch_for(&loaded.sel.location.key)
        {
            websearch.set_config_selection(Some(selection));
        }
        let config = ToolConfig {
            tool_output_max_lines: rally_config::fold::tool_output(entries).and_then(|t| t.max_lines).map(|v| v as usize),
            tool_output_max_bytes: rally_config::fold::tool_output(entries).and_then(|t| t.max_bytes).map(|v| v as usize),
            tool_output_grep_max_bytes: rally_config::fold::tool_output(entries).and_then(|t| t.grep_max_bytes).map(|v| v as usize),
            tool_output_legacy_truncated: rally_config::fold::tool_output(entries).and_then(|t| t.legacy_truncated).unwrap_or(false),
            skill_body_budget: rally_config::fold::instruction_budget(entries).skill_body.as_ref().map(|b| match b.unit() {
                rally_config::schema::InstructionBudgetUnit::Chars => b.limit as usize,
                rally_config::schema::InstructionBudgetUnit::Tokens => (b.limit as usize).saturating_mul(4),
            }),
            skill_trust: match rally_config::fold::skill_lifecycle(entries).trust() {
                rally_config::schema::SkillTrustPolicy::Allow => rally_tools::tools::skill::SkillTrustPolicy::Allow,
                rally_config::schema::SkillTrustPolicy::Ask => rally_tools::tools::skill::SkillTrustPolicy::Ask,
                rally_config::schema::SkillTrustPolicy::Deny => rally_tools::tools::skill::SkillTrustPolicy::Deny,
            },
            skill_trusted_dirs: rally_config::fold::skill_lifecycle(entries).trusted_dirs().to_vec(),
            subagent_depth: Some(rally_config::fold::subagent_depth(entries)),
            subagent_max_active: rally_config::fold::subagent_max_active(entries),
            shell: rally_config::fold::shell(entries).map(str::to_string),
            instructions_claude: rally_config::discovery::instructions_claude(),
            image_model: match rally_config::fold::image_generate(entries) {
                Some(rally_config::schema::ImageGenerate::Settings { model: Some(m) }) => Some(rally_tools::tools::image_generate::ConfiguredModel {
                    provider_id: m.provider_id.clone(),
                    model: m.model.clone(),
                    variant: m.variant.clone(),
                }),
                _ => None,
            },
            ..Default::default()
        };
        // The tools advertised in this request: a call to a known tool that was not offered (e.g. `patch`
        // for models that edit with `edit`/`write`) fails with "Tool is not available for this request"
        // (core/src/tool.ts Snapshot.execute `input.definitions`).
        let ctx = self.definition_context(loaded);
        let selection = self.tool_selection(loaded);
        let advertised: HashMap<String, String> = renamed.unwrap_or_else(|| {
            loaded
                .sel
                .snapshot
                .definitions_selected(&ctx, crate::codemode::execute_definition(&loaded.sel.snapshot), selection.as_ref())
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
        // whole turn on the fallback model. The router is on by default (`cli.json` `router`);
        // the per-credential account scheduler is the separate, off-by-default switch.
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
        let labels = router::accounts_of(accounts, &integration);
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

    /// Turn start, account dimension: when the scheduler is armed, keep the session's key while it
    /// has headroom and a free slot, else move to the key with the most remaining quota. Returns
    /// whether the credential changed, in which case the caller must reload the context so the step
    /// resolves against the newly selected key.
    ///
    /// This runs whether or not the reactive failover router is armed (`router.enabled`): the
    /// scheduler is a pre-emptive mechanism and has its own switch.
    async fn router_schedule(
        &self,
        router: &mut Router,
        session_id: &str,
        loaded: &Loaded,
        current: &ModelRef,
        from_previous_steps: bool,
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
        // HO-36: the quota-driven model switch is tried at most once per admission, and only when
        // the current model's pool is exhausted.
        let mut tried_quota_switch = false;
        loop {
            let health = health::Health::load(&self.app.global);
            let now = health::now_ms();
            let Some(schedule) = self.account_schedule(router, &catalog, &accounts, &health, current, now) else {
                return Ok(false);
            };
            let prefer = self.app.scheduler.prefer_session(session_id, &integration, &schedule, router.current_account());
            let schedule = schedule.with_prefer(prefer);
            let current_account = router.current_account().map(str::to_string);
            // Queue instead of sending with a full/exhausted/default key. Rechecks observe external
            // health changes; cancellation never spends a request.
            if schedule.choose(current_account.as_deref()).is_none() {
                // HO-36 (experiment, off by default): every key of this model is unusable, so a
                // same-provider model whose own pool has a usable key may serve instead.
                if !tried_quota_switch {
                    tried_quota_switch = true;
                    if self.try_quota_model_switch(router, &catalog, &accounts, &health, current, now, &schedule, session_id)? {
                        return Ok(true);
                    }
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(DrainError::Interrupted),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => continue,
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
            let Some(target) = router.schedule_account(current, &arena) else { return Ok(false) };
            let Some(label) = target.credential_label.clone() else { return Ok(false) };
            if !from_previous_steps {
                let why = schedule.choose(current_account.as_deref()).map(|choice| choice.why)
                    .unwrap_or(crate::scheduler::AccountReason::Spread);
                crate::scheduler::log_move(session_id, current_account.as_deref(), &label, why);
            }
            self.models.bind_account(session_id, &integration, &label)?;
            return Ok(true);
        }
    }

    /// HO-36 (experiment, off by default, `router.quota_model_switch`): when every credential of
    /// the current model is unusable, switch to a same-provider model whose own credential pool
    /// has a usable key. The candidates are the same provider's text models, cheapest first and
    /// bounded, each with the schedule its own pool would give it.
    #[allow(clippy::too_many_arguments)]
    fn try_quota_model_switch(
        &self,
        router: &mut Router,
        catalog: &rally_ai::catalog::Catalog,
        accounts: &[rally_ai::credentials::Credential],
        health: &health::Health,
        current: &ModelRef,
        now_ms: f64,
        schedule: &crate::scheduler::Schedule,
        session_id: &str,
    ) -> Result<bool, DrainError> {
        if !crate::router::quota_model_switch_enabled(router.config()) {
            return Ok(false);
        }
        let mut models: Vec<&rally_ai::catalog::ModelInfo> = catalog
            .models()
            .iter()
            .filter(|m| m.provider_id == current.provider_id && m.enabled && m.supports_text())
            .filter(|m| m.id != current.id)
            .collect();
        let price = |m: &rally_ai::catalog::ModelInfo| m.cost.first().map(|c| c.input).unwrap_or(f64::MAX);
        models.sort_by(|a, b| price(a).total_cmp(&price(b)).then_with(|| a.id.cmp(&b.id)));
        models.truncate(4);
        let candidates: Vec<crate::router::QuotaCandidate> = models
            .into_iter()
            .filter_map(|m| {
                let model = ModelRef { provider_id: m.provider_id.clone(), id: m.id.clone(), variant: None };
                let schedule = self.account_schedule(router, catalog, accounts, health, &model, now_ms)?;
                Some(crate::router::QuotaCandidate { model, schedule })
            })
            .collect();
        // Owned before the arena: the arena borrows it, and the switch below needs `router` mutably.
        let current_account = router.current_account().map(str::to_string);
        let arena = crate::router::Arena {
            catalog,
            accounts,
            health,
            now_ms,
            current_account: current_account.as_deref(),
            schedule: Some(schedule),
        };
        let enabled = crate::router::quota_model_switch_enabled(router.config());
        let Some(candidate) = crate::router::quota_model_switch(current, &arena, &candidates, enabled) else {
            return Ok(false);
        };
        let label = candidate.schedule.choose(None).map(|choice| choice.entry.label.clone());
        crate::router::log_quota_switch(&self.app.bus, session_id, current, &candidate.model).map_err(DrainError::Failed)?;
        router.apply_quota_switch(candidate.model.clone(), label);
        Ok(true)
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
        let mut credential_scoped = router::credential_scoped(error);
        if !credential_scoped && reason == RouterReason::RateLimit && router.account_scheduler() {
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
                if router.account_scheduler() {
                    router.on_failure_scoped(reason, &arena, credential_scoped)
                } else {
                    // Model routing without the credential pool retains its configured chain,
                    // including another model on the same provider.
                    router.on_failure_with(reason, &arena)
                }
            }
            // No catalog yet: the chain still works, wildcards and the policy tier cannot.
            None => router.on_failure(reason),
        };
        match switch {
            // The reactive router had nothing to offer. The account scheduler may still have another
            // key of the same integration: with failover off (`router.enabled: false`) that is the
            // whole point — a 429 on one key moves the turn to another key, not to another model.
            Switch::No => self.schedule_after_failure(router, session_id, location_key, error, from, credential_scoped).await,
            Switch::Exhausted if router.account_scheduler() => {
                self.schedule_after_failure(router, session_id, location_key, error, from, credential_scoped).await
            }
            Switch::Exhausted => Ok(router::SwitchPlan::Exhausted(router.exhausted(error, reason))),
            Switch::To(target) => {
                if let Some(label) = &target.credential_label {
                    if let Some(catalog) = self.app.plugins.catalog(location_key) {
                        self.models.bind_account(session_id, &catalog.integration_id(&target.provider_id), label)?;
                    }
                }
                router::log_switch(session_id, from, &target, reason, error);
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
        if schedule.choose(current_account.as_deref()).is_none() {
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
        self.models.bind_account(session_id, &integration, &label)?;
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
    async fn router_preflight(
        &self,
        router: &mut Router,
        session_id: &str,
        loaded: &Loaded,
        current: &ModelRef,
        from_previous_steps: bool,
    ) -> anyhow::Result<bool> {
        let location_key = &loaded.sel.location.key;
        let Some((catalog, accounts)) = self.router_arena(location_key).await else { return Ok(false) };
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
        let Some(target) = router.preflight(current, &arena) else { return Ok(false) };
        // The switch this replaces already ran (`from_previous_steps`): log only a fresh one,
        // so a turn does not repeat the same line on every step.
        if !from_previous_steps {
            let skip = SessionError::new("provider.rate-limit", "model is cooling down after a recent failure");
            router::log_switch(session_id, Some(current), &target, RouterReason::RateLimit, &skip);
        }
        if let Some(label) = &target.credential_label {
            self.models.bind_account(session_id, &catalog.integration_id(&target.provider_id), label)?;
        }
        Ok(true)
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
        if !router.is_active() && !router.account_scheduler() {
            return;
        }
        let key = health::Key::new(served.provider_id.clone(), router.current_account().map(str::to_string), served.id.clone());
        if let Err(e) = router::record_success(&self.app.global, key) {
            tracing::warn!(error = %e, "router: could not persist the recovery");
        }
    }

    /// `runStep`
    /// HO-37: whether request-accounting records are written for this location. On by default;
    /// `telemetry.request_accounting: false` is the rollback.
    fn request_accounting_enabled(loaded: &Loaded) -> bool {
        rally_config::fold::request_accounting(&loaded.sel.location.entries)
    }

    /// HO-37: the request side of one primary attempt. Measurement only -- nothing here changes the
    /// request that `request_with_size` built.
    #[allow(clippy::too_many_arguments)]
    fn begin_request_accounting(
        &self,
        loaded: &Loaded,
        size: RequestSize,
        assistant: &str,
        attempt: u32,
        fallback_from: Option<&ModelRef>,
        account: Option<&str>,
        hooks: HookAccounting,
        compaction_due: Option<String>,
        precompute_trigger: bool,
        created: u64,
    ) -> RequestAccounting {
        let model = &loaded.resolved;
        let model_ref = model.model_ref();
        let mut record = RequestAccounting::new(
            format!("primary:{assistant}:{attempt}"),
            loaded.sel.session.id.clone(),
            loaded.sel.session.parent_id.clone(),
            RequestPurpose::Primary,
            model.model.provider_id.clone(),
            model.model.id.clone(),
            model_ref.variant.clone(),
            created,
        );
        record.credential = account.map(|a| Measurement::Reported(a.to_string())).unwrap_or(Measurement::Missing);
        record.agent = Measurement::Reported(loaded.sel.agent.id.clone());
        // HO-11: which key the request carried and which policy chose it, so a paired eval can
        // compare the two policies from the records alone.
        let policy = cache_key_policy();
        record.cache_key = Some(prompt_cache_key(&loaded.sel.session, policy));
        record.cache_key_policy = Some(policy.label().to_string());
        record.estimate = PromptEstimate {
            // A measured anchor is provider-reported; without one there is nothing measured.
            anchor_measured: if size.anchored {
                Measurement::Reported(size.anchor_measured)
            } else {
                Measurement::Missing
            },
            remainder_estimated: Measurement::Estimated(size.remainder_estimated),
            prompt: Measurement::Estimated(size.anchor_measured.saturating_add(size.remainder_estimated)),
            measured_prompt: Measurement::Missing,
            // rally computed these from the window and config: estimates, not provider reports.
            output_limit: Measurement::Estimated(size.output_limit),
            context_limit: Measurement::Reported(size.context_limit),
            ceiling: size.ceiling.map(Measurement::Estimated).unwrap_or(Measurement::Missing),
        };
        record.compaction = crate::publisher::CompactionAccounting { due_reason: compaction_due, precompute_trigger };
        record.hooks = hooks;
        record.token_semantics = crate::publisher::token_semantics(
            model.language_model.route.provider_metadata_key.as_deref().unwrap_or(&model.model.provider_id),
        );
        record.retry = crate::publisher::RetryAccounting {
            attempt,
            fallback_from: fallback_from.map(model_ref_label),
            router_switch: fallback_from.is_some(),
        };
        record
    }

    /// HO-37: the response side plus persistence. `read_row` is false only while the assistant
    /// message is still live (a retry that reuses it): the row's tokens then belong to a later
    /// attempt and reading them now would count them twice.
    fn finish_request_accounting(
        &self,
        mut record: RequestAccounting,
        outcome: &Result<Outcome, StepError>,
        assistant: &str,
        read_row: bool,
        costs: &[crate::usage::Cost],
        enabled: bool,
    ) {
        let status = accounting_status(outcome, self.app.coordinator.get().and_then(|c| c.interruption(&record.session_id)));
        if read_row {
            match assistant_request_usage(self.app.bus.db(), &record.session_id, assistant) {
                Some(row) => {
                    if let Some(tokens) = &row.tokens {
                        record.tokens = TokenAccounting::reported(tokens);
                        record.estimate.measured_prompt = Measurement::Reported(prompt_tokens(tokens));
                        let priced = costs
                            .iter()
                            .any(|c| c.input > 0.0 || c.output > 0.0 || c.cache_read > 0.0 || c.cache_write > 0.0);
                        let catalog = priced.then(|| crate::usage::calculate_cost(costs, tokens));
                        record.catalog_cost = catalog.map(Measurement::Estimated).unwrap_or(Measurement::Missing);
                        let (cost, source) = classify_cost(row.cost, catalog);
                        record.cost = cost;
                        record.pricing = source;
                    } else {
                        // The request reached a terminal state with no usage row: UNKNOWN, never zero.
                        record.tokens = TokenAccounting::unknown();
                        let (cost, source) = classify_cost(row.cost, None);
                        record.cost = cost;
                        record.pricing = source;
                    }
                }
                None => record.tokens = TokenAccounting::unknown(),
            }
        }
        record.finish(status, rally_schema::id::now_ms());
        if enabled {
            crate::publisher::persist_request_accounting(self.app.bus.db(), &record);
        }
    }

    /// HO-01: when calibration is enabled and this attempt finished its message, fold the ratio
    /// of the provider's reported prompt to the estimate the request was sized with into the
    /// stored per-model correction. The assistant id is the anchor, so a retried message is
    /// counted once.
    fn record_estimate_calibration(
        &self,
        loaded: &Loaded,
        size: RequestSize,
        outcome: &Result<Outcome, StepError>,
        assistant: &str,
    ) {
        if !crate::compaction::calibration_enabled(&loaded.sel.location.entries) || !matches!(outcome, Ok(Outcome::Completed { .. })) {
            return;
        }
        let Some(row) = assistant_request_usage(self.app.bus.db(), &loaded.sel.session.id, assistant) else { return };
        let Some(tokens) = &row.tokens else { return };
        let model = &loaded.resolved;
        crate::compaction::record_calibration(
            self.app.bus.db(),
            &model.model.provider_id,
            &model.model.id,
            size.anchor_measured.saturating_add(size.remainder_estimated),
            prompt_tokens(tokens),
            Some(assistant),
        );
    }

    async fn run_step(
        self: &Arc<Self>,
        first: Loaded,
        step: u32,
        cancel: CancellationToken,
        router: &mut Router,
    ) -> Result<bool, DrainError> {
        let session_id = first.sel.session.id.clone();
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
        // One preflight per loop entry: after a switch the new model gets its own check, but a model
        // that is healthy must not be re-checked on every retry within the same attempt.
        let mut preflighted = false;
        // Same, for the account dimension: the key chosen for this attempt is not re-chosen on a
        // retry of that same attempt (a retry backoff must not bounce between two idle keys).
        let mut scheduled = false;
        // HO-37 accounting state: one record per attempt, keyed by (assistant message, attempt).
        // A fresh assistant message resets the attempt counter; a router switch is remembered for
        // exactly the next attempt.
        let mut accounting_attempt = 0u32;
        let mut accounting_fallback: Option<ModelRef> = None;
        let mut accounting_compaction: Option<String> = None;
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
                if self.router_preflight(router, &session_id, &loaded, &current, step > 1).await? {
                    accounting_fallback = Some(current.clone());
                    let mut sel = self.prepare_context(&session_id).await?;
                    if let Some(model) = router.model() {
                        sel.session.model = Some(model.clone());
                    }
                    initial = Some(self.load(sel).await?);
                    // The new model may be on another integration, so its keys are chosen afresh.
                    scheduled = false;
                    continue;
                }
            }
            // The credential dimension, after the model is settled: keep the session's key while it
            // has headroom and a free slot, else move to the key with the most remaining quota. The
            // resolved request carries the selected key, so a move reloads the context.
            if !scheduled {
                scheduled = true;
                let current = router.model().cloned().unwrap_or_else(|| loaded.resolved.model_ref());
                if self.router_schedule(router, &session_id, &loaded, &current, step > 1, &cancel).await? {
                    let mut sel = self.prepare_context(&session_id).await?;
                    // `model_in_effect`, not `model`: a quota-driven switch applies even when
                    // the reactive failover router is off (HO-36).
                    if let Some(model) = router.model_in_effect() {
                        sel.session.model = Some(model.clone());
                    }
                    initial = Some(self.load(sel).await?);
                    continue;
                }
            }
            // HO-03: one estimate per step. The request is assembled and estimated once, and
            // that same size decides the output limit (it sizes `request.generation`), the
            // auto-compaction trigger, the precompute trigger and the accounting record below.
            // The context anchor is the conservative one the due and precompute checks have
            // always used; for a session whose newest measured response is its own model's, it
            // is the same anchor the request path uses.
            let step_limit = loaded.sel.agent.steps.is_some_and(|s| step >= s);
            let (mut request, _, request_size) =
                self.request_with_size_for(&loaded, step_limit, crate::compaction::AnchorPolicy::Context);
            let estimate = (request_size.anchor_measured, request_size.remainder_estimated);
            let settings = crate::compaction::Settings::from_entries(&loaded.sel.location.entries);
            let due = settings.auto && {
                let limit = loaded.resolved.limit();
                let ceiling = crate::compaction::calculate_ceiling(limit.context, limit.input, settings.buffer.as_ref());
                self.compaction_due_with(&loaded, ceiling, Some(estimate))
            };
            if due {
                match self.compact_with_estimate(&loaded, crate::compaction::Trigger::Auto, cancel.clone(), Some(estimate)).await {
                    Ok(crate::compaction::CompactOutcome::Failed(e)) => return Err(DrainError::Failed(crate::errors::StepFailed(e).into())),
                    Ok(crate::compaction::CompactOutcome::Completed) => {
                        accounting_compaction = Some("auto".into());
                        assistant = rally_schema::id::message();
                        continue;
                    }
                    Ok(crate::compaction::CompactOutcome::Skipped) => {}
                    Err(e) if e.downcast_ref::<crate::compaction::Interrupted>().is_some() => return Err(DrainError::Interrupted),
                    Err(e) => return Err(DrainError::Failed(e)),
                }
            }
            let precompute_trigger = self.precompute_with_estimate(&loaded, false, Some(estimate)).await.map_err(DrainError::Failed)?;
            let (tools_before, messages_before, system_before) = (request.tools.len(), request.messages.len(), request.system.len());
            let shaped = self.shape_primary(&loaded, &mut request).await.map_err(DrainError::Failed)?;
            // What the hooks changed, in counts only (never content).
            let hooks = HookAccounting {
                tools_before,
                tools_after: request.tools.len(),
                messages_before,
                messages_after: request.messages.len(),
                system_parts_before: system_before,
                system_parts_after: request.system.len(),
                tools_remapped: shaped.tools.is_some(),
                result_override: shaped.result.is_some(),
                http_hook: shaped.http.is_some(),
            };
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
            // Kept for the accounting record: `cost` moves into the step input below.
            let accounting_costs = cost.clone();
            let resolved = &loaded.resolved;
            // The model this attempt actually sends. `router.model()` only holds a model once
            // *failover* has switched, so with failover disabled and only the account scheduler armed
            // the answering model is this one — and a failure must still be charged to its key.
            let serving = resolved.model_ref();
            let key = resolved.language_model.route.provider_metadata_key.clone().unwrap_or_else(|| resolved.language_model.provider.clone());
            // Read immediately before the attempt: a switch above changed the account, and the label
            // must be the one that serves THIS step, not the one the turn started with.
            let account = self.serving_account(router, &session_id, &location_key, &resolved.model_ref()).await;
            let accounting_account = account.clone();
            let slots = self.step_slots(router, &location_key, &resolved.model_ref(), account.as_deref());
            accounting_attempt += 1;
            let accounting_enabled = Self::request_accounting_enabled(&loaded);
            let accounting_fallback_now = accounting_fallback.take();
            let accounting_record = accounting_enabled.then(|| {
                self.begin_request_accounting(
                    &loaded,
                    request_size,
                    &assistant,
                    accounting_attempt,
                    accounting_fallback_now.as_ref(),
                    accounting_account.as_deref(),
                    hooks.clone(),
                    accounting_compaction.take(),
                    precompute_trigger,
                    rally_schema::id::now_ms(),
                )
            });
            if let Some(start) = &accounting_record {
                // The start row, so a process that dies mid-request leaves a visible `started`
                // attempt instead of nothing. The terminal write below replaces it by request id.
                let mut started = start.clone();
                started.status = RequestStatus::Started;
                crate::publisher::persist_request_accounting(self.app.bus.db(), &started);
            }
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
                tool_choice_none: step_limit,
                tools: self.tool_runner(&loaded, &assistant, shaped.tools),
                retry_hook,
                http_hook: shaped.http,
                web_socket,
                snapshots: self.snapshotter(&loaded),
                recover_continuation,
                retry: &mut retry,
                cancel: cancel.clone(),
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
            if let Some(record) = accounting_record {
                // Read the assistant row only when this attempt is terminal for that message. A
                // retry that reuses the message will overwrite it, so reading it now would count
                // the next attempt's tokens here too.
                let read_row = !matches!(
                    &outcome,
                    Ok(Outcome::Retry { fresh_assistant: false, .. }) | Ok(Outcome::RecoverFull)
                );
                self.finish_request_accounting(record, &outcome, &assistant, read_row, &accounting_costs, accounting_enabled);
            }
            // HO-01: fold this request's estimate against the provider's reported prompt into the
            // stored per-model correction.
            self.record_estimate_calibration(&loaded, request_size, &outcome, &assistant);
            match outcome {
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
                    let from = (router.is_active() || router.account_scheduler()).then(|| serving.clone());
                    match self
                        .router_failure(router, &session_id, &location_key, reason, &error, from.as_ref())
                        .await?
                    {
                        router::SwitchPlan::Switched => {
                            // Each fallback target gets a fresh retry budget, and the step re-runs immediately:
                            // the alternative provider is the recovery, not another backoff on the broken one.
                            retry = Policy::default();
                            accounting_fallback = Some(serving.clone());
                            // The fallback itself may be cooling down: check it before spending a request.
                            preflighted = false;
                            // A different model may be on another integration: choose its key afresh.
                            scheduled = false;
                            if fresh_assistant {
                                // A new assistant message is a new record series. When the message is
                                // reused (a pre-output failure), the attempt number keeps counting, so
                                // the fallback's record cannot overwrite the failed attempt's.
                                assistant = rally_schema::id::message();
                                accounting_attempt = 0;
                            }
                            continue;
                        }
                        router::SwitchPlan::Exhausted(failed) => {
                            return Err(DrainError::Failed(crate::errors::StepFailed(failed).into()));
                        }
                        router::SwitchPlan::NotHandled => {}
                    }
                    crate::retry::wait(&self.app.bus, &session_id, &assistant, decision, error, &cancel).await?;
                    // The failed key is now in the health registry, so re-choosing skips it instead of
                    // retrying into the same 429. A key that did not fail is not disturbed: the
                    // scheduler is sticky, and this only runs after an attempt that failed.
                    scheduled = false;
                    // A failure after output started keeps that message; the retry streams into a new one and history
                    // replays the failed one cut at its last local call that ran (no continuation prompt since 2.3.0).
                    if fresh_assistant {
                        assistant = rally_schema::id::message();
                        accounting_attempt = 0;
                    }
                }
                Ok(Outcome::OutputLimit { needs_continuation }) => {
                    // The current response is included. User input or any other finish breaks the streak.
                    if self.output_limit_exhausted(&session_id).map_err(DrainError::Failed)? {
                        return Err(DrainError::Failed(
                            crate::errors::StepFailed(SessionError::new(
                                "output-limit",
                                "Response still truncated after two output token limit continuations",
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
                    accounting_attempt = 0;
                }
                Ok(Outcome::Compacted) => {
                    recover_overflow = false;
                    accounting_compaction = Some("overflow".into());
                    assistant = rally_schema::id::message();
                    accounting_attempt = 0;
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
                    let from = (router.is_active() || router.account_scheduler()).then(|| serving.clone());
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

/// HO-37: the terminal status of one attempt. Only a user-requested stop is `Cancelled`;
/// shutdown, supersession and inactivity are `Interrupted`.
fn accounting_status(outcome: &Result<Outcome, StepError>, reason: Option<crate::coordinator::Reason>) -> RequestStatus {
    match outcome {
        Ok(Outcome::Completed { .. }) | Ok(Outcome::OutputLimit { .. }) => RequestStatus::Completed,
        Ok(_) => RequestStatus::Failed,
        Err(StepError::Interrupted) => match reason {
            Some(crate::coordinator::Reason::User) => RequestStatus::Cancelled,
            Some(_) | None => RequestStatus::Interrupted,
        },
        Err(StepError::Failed(_)) | Err(StepError::Defect(_)) => RequestStatus::Failed,
    }
}

/// `{providerID}/{modelID}[#variant]`, the label used in accounting records (never a credential).
fn model_ref_label(m: &ModelRef) -> String {    match &m.variant {
        Some(v) => format!("{}/{}#{}", m.provider_id, m.id, v),
        None => format!("{}/{}", m.provider_id, m.id),
    }
}

/// What the projected assistant row knows about one request's usage. `None` fields are missing,
/// never zero.
struct AssistantRequestUsage {
    tokens: Option<rally_schema::types::TokenUsage>,
    cost: Option<f64>,
}

/// Read the assistant message row's token and cost fields. The row is the event-sourced projection
/// of `StepEnded`/`StepFailed`, so this is the same data the session footer shows.
fn assistant_request_usage(db: &rally_storage::Database, session: &str, message: &str) -> Option<AssistantRequestUsage> {
    use rusqlite::OptionalExtension;
    let data: Option<String> = db
        .with(|c| {
            c.query_row(
                "SELECT data FROM session_message WHERE id = ?1 AND session_id = ?2 AND type = 'assistant'",
                rusqlite::params![message, session],
                |r| r.get(0),
            )
            .optional()
        })
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&data?).ok()?;
    Some(AssistantRequestUsage {
        tokens: value.get("tokens").and_then(|t| serde_json::from_value(t.clone()).ok()),
        cost: value.get("cost").and_then(serde_json::Value::as_f64),
    })
}

/// `SessionHistory.entriesForRunner`: messages from the latest completed compaction that `model` can replay.
pub fn history_for_runner(bus: &Bus, session: &str, model: &ModelRef) -> anyhow::Result<Vec<Message>> {
    history_for_runner_with_reload(bus, session, model).map(|(messages, _)| messages)
}

/// [`history_for_runner`] plus the reload report for the checkpoint at its head (HO-16).
pub fn history_for_runner_with_reload(
    bus: &Bus,
    session: &str,
    model: &ModelRef,
) -> anyhow::Result<(Vec<Message>, crate::history::ReloadReport)> {
    crate::history::load_with_reload(bus.db(), session, crate::history::Boundary::Model(model))
}

/// The handoff message the reload inserts after a checkpoint: a synthetic note with this id
/// prefix. Matched by id because the reload lives in `history.rs` and the `handoff.enabled` gate
/// is in the runner.
pub fn is_reloaded_handoff(message: &Message) -> bool {
    matches!(message, Message::Synthetic { id, .. } if id.starts_with("reload:handoff:"))
}

/// `settleStaleCompactions` + `settleStaleToolCalls`
fn settle_stale(bus: &Bus, session: &str) -> anyhow::Result<()> {
    // HO-15: a lock with no running compaction is a crash's leftover; a running row beside a
    // lock is an interrupted compaction, and the lock names its trigger and age.
    let lock = crate::compaction::lock_info(bus.db(), session);
    let msgs = bus.db().session_messages(session)?;
    for (_, m) in msgs.iter().rev() {
        if let Message::Compaction(c) = m {
            if let CompactionStatus::Running { reason, .. } = &c.status {
                let error = match &lock {
                    Some(info) => SessionError::new(
                        "compaction.interrupted",
                        format!("Compaction was interrupted ({} started at {}, pid {})", info.trigger, info.started, info.pid),
                    ),
                    None => SessionError::new("compaction.interrupted", "Compaction was interrupted"),
                };
                bus.commit_one(SessionEvent::CompactionFailed {
                    session_id: session.into(),
                    reason: *reason,
                    error,
                    input_id: Some(c.id.clone()),
                    cost: None,
                    tokens: None,
                })?;
            }
        }
    }
    if let Some(info) = crate::compaction::clear_orphaned_lock(bus.db(), session)? {
        tracing::warn!(trigger = %info.trigger, started = info.started, pid = info.pid, "cleared an interrupted compaction's lock");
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
            tool_output_grep_max_bytes: rally_config::fold::tool_output(entries).and_then(|t| t.grep_max_bytes).map(|v| v as usize),
            tool_output_legacy_truncated: rally_config::fold::tool_output(entries).and_then(|t| t.legacy_truncated).unwrap_or(false),
            skill_body_budget: rally_config::fold::instruction_budget(entries).skill_body.as_ref().map(|b| match b.unit() {
                rally_config::schema::InstructionBudgetUnit::Chars => b.limit as usize,
                rally_config::schema::InstructionBudgetUnit::Tokens => (b.limit as usize).saturating_mul(4),
            }),
            skill_trust: match rally_config::fold::skill_lifecycle(entries).trust() {
                rally_config::schema::SkillTrustPolicy::Allow => rally_tools::tools::skill::SkillTrustPolicy::Allow,
                rally_config::schema::SkillTrustPolicy::Ask => rally_tools::tools::skill::SkillTrustPolicy::Ask,
                rally_config::schema::SkillTrustPolicy::Deny => rally_tools::tools::skill::SkillTrustPolicy::Deny,
            },
            skill_trusted_dirs: rally_config::fold::skill_lifecycle(entries).trusted_dirs().to_vec(),
            subagent_depth: Some(rally_config::fold::subagent_depth(entries)),
            subagent_max_active: rally_config::fold::subagent_max_active(entries),
            shell: rally_config::fold::shell(entries).map(str::to_string),
            instructions_claude: rally_config::discovery::instructions_claude(),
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
            search: None,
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
                let result = rally_tools::tool_output::truncate_with(result, max_lines, max_bytes, &data, self.config.tool_output_legacy_truncated);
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

// ---------------------------------------------------------------------------------------------
// HO-11: subagent prompt-cache-key policy
// ---------------------------------------------------------------------------------------------

/// How a session's prompt-cache key is chosen (HO-11). The planned config key is
/// `subagent.cache_key`; until the rally-config schema carries it the mode reads the environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheKeyPolicy {
    /// Every child shares its parent's key (today's behaviour): one cache for the whole family.
    Parent,
    /// A fresh child is keyed on itself; a forked or seeded child keeps the parent's key,
    /// because its prefix is the parent's.
    Own,
}

impl CacheKeyPolicy {
    pub fn label(self) -> &'static str {
        match self {
            CacheKeyPolicy::Parent => "parent",
            CacheKeyPolicy::Own => "own",
        }
    }
}

/// `RALLY_SUBAGENT_CACHE_KEY=own` (or the OPENCODE_ fallback) selects the per-child policy.
/// Unset keeps the current parent key, the documented default until a paired eval says otherwise.
pub const CACHE_KEY_ENV: &str = "SUBAGENT_CACHE_KEY";

pub fn cache_key_policy() -> CacheKeyPolicy {
    match rally_util::variable::env_var(CACHE_KEY_ENV).as_deref().map(str::trim) {
        Some("own") => CacheKeyPolicy::Own,
        _ => CacheKeyPolicy::Parent,
    }
}

/// The session a request's prompt cache is keyed on, under `policy`. Pure, so the rule is testable
/// without a session: `parent` is the spawning session, `fork` the session a fork copied, `seed`
/// the session a seed replays.
pub(crate) fn cache_affinity_for(
    id: &str,
    parent: Option<&str>,
    fork: Option<&str>,
    seed: Option<&str>,
    policy: CacheKeyPolicy,
) -> String {
    match policy {
        // Today's behaviour, unchanged: a child shares its parent's (or fork's) key.
        CacheKeyPolicy::Parent => parent.or(fork).unwrap_or(id).to_string(),
        // A fork or a seed replays the parent's prefix, so it keeps that key; a fresh child has
        // its own brief and system prompt, so it is keyed on itself and cannot evict the parent's
        // cache entries.
        CacheKeyPolicy::Own => fork.or(seed).unwrap_or(id).to_string(),
    }
}

/// [`cache_affinity_for`] for one session.
pub(crate) fn cache_affinity(session: &SessionInfo, policy: CacheKeyPolicy) -> String {
    let fork = session.fork.as_ref().map(|f| f.session_id.as_str());
    let seed = session
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("seed"))
        .and_then(|seed| seed.get("from"))
        .and_then(|from| from.as_str());
    cache_affinity_for(&session.id, session.parent_id.as_deref(), fork, seed, policy)
}

/// The `prompt_cache_key` sent for a session: its affinity without the `ses_` prefix.
pub(crate) fn prompt_cache_key(session: &SessionInfo, policy: CacheKeyPolicy) -> String {
    prompt_cache_key_of(&cache_affinity(session, policy))
}

/// The `prompt_cache_key` for an affinity: the id without the `ses_` prefix, the provider-facing
/// key form.
pub(crate) fn prompt_cache_key_of(affinity: &str) -> String {
    let re = regex::Regex::new(r"^ses_[0-9a-f]{64}$").unwrap();
    if re.is_match(affinity) { affinity[4..].to_string() } else { affinity.to_string() }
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

    /// HO-37: a reported outcome maps to one terminal status; only a user stop is cancelled.
    #[test]
    fn accounting_status_maps_terminal_outcomes() {
        use crate::coordinator::Reason;
        assert_eq!(
            accounting_status(&Ok(Outcome::Completed { needs_continuation: false }), None),
            RequestStatus::Completed
        );
        assert_eq!(
            accounting_status(&Ok(Outcome::OutputLimit { needs_continuation: true }), None),
            RequestStatus::Completed
        );
        assert_eq!(accounting_status(&Ok(Outcome::Compacted), None), RequestStatus::Failed);
        assert_eq!(accounting_status(&Err(StepError::Interrupted), Some(Reason::User)), RequestStatus::Cancelled);
        // Shutdown, supersession and inactivity are not a user cancellation.
        assert_eq!(accounting_status(&Err(StepError::Interrupted), Some(Reason::Shutdown)), RequestStatus::Interrupted);
        assert_eq!(accounting_status(&Err(StepError::Interrupted), None), RequestStatus::Interrupted);
        assert_eq!(
            accounting_status(&Err(StepError::Defect(anyhow::anyhow!("boom"))), None),
            RequestStatus::Failed
        );
    }

    /// HO-37: the accounting record reads the projected assistant row, and a missing row is `None`
    /// (never a zero-usage row).
    #[test]
    fn assistant_request_usage_reads_the_projected_row() {
        let db = rally_storage::Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_a', 'global', 's', '/tmp', 'v', 1, 1);",
            )?;
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('msg_a','ses_a','assistant',1,1,1,?)",
                rusqlite::params![
                    r#"{"tokens":{"input":10,"output":2,"reasoning":1,"cache":{"read":3,"write":4}},"cost":0.25}"#
                ],
            )?;
            Ok(())
        })
        .unwrap();
        let row = assistant_request_usage(&db, "ses_a", "msg_a").unwrap();
        assert_eq!(row.tokens.unwrap().cache.read, 3);
        assert_eq!(row.cost, Some(0.25));
        // The row is absent, not zero.
        assert!(assistant_request_usage(&db, "ses_a", "msg_missing").is_none());
        // Another session's row is not readable through this session id.
        assert!(assistant_request_usage(&db, "ses_b", "msg_a").is_none());
    }

    #[test]
    fn model_ref_labels_are_provider_model_and_variant() {
        let plain = ModelRef { provider_id: "openai".into(), id: "gpt-x".into(), variant: None };
        assert_eq!(model_ref_label(&plain), "openai/gpt-x");
        let variant = ModelRef { variant: Some("high".into()), ..plain };
        assert_eq!(model_ref_label(&variant), "openai/gpt-x#high");
    }

    /// HO-11: the subagent cache-key rule, per policy and child kind.
    #[test]
    fn the_subagent_cache_key_policy_is_explicit() {
        use super::{cache_affinity_for, prompt_cache_key_of, CacheKeyPolicy};
        let (child, parent, forked, seed) = ("ses_child", Some("ses_parent"), Some("ses_forked"), Some("ses_seeded"));
        // Default: every child shares its parent's key, exactly as before.
        assert_eq!(cache_affinity_for(child, parent, None, None, CacheKeyPolicy::Parent), "ses_parent");
        assert_eq!(cache_affinity_for(child, parent, forked, None, CacheKeyPolicy::Parent), "ses_parent");
        assert_eq!(cache_affinity_for(child, None, forked, None, CacheKeyPolicy::Parent), "ses_forked");
        // Per-child: a fresh child gets its own key...
        assert_eq!(cache_affinity_for(child, parent, None, None, CacheKeyPolicy::Own), child);
        // ...while a fork or a seed keeps the key of the session whose prefix it replays.
        assert_eq!(cache_affinity_for(child, parent, forked, None, CacheKeyPolicy::Own), "ses_forked");
        assert_eq!(cache_affinity_for(child, parent, None, seed, CacheKeyPolicy::Own), "ses_seeded");
        // A root session is always its own key.
        for policy in [CacheKeyPolicy::Parent, CacheKeyPolicy::Own] {
            assert_eq!(cache_affinity_for("ses_root", None, None, None, policy), "ses_root");
        }
        // The provider-facing key drops the `ses_` prefix of a real id, and only that shape.
        let real = format!("ses_{}", "a".repeat(64));
        assert_eq!(prompt_cache_key_of(&real), "a".repeat(64));
        assert_eq!(prompt_cache_key_of("ses_parent"), "ses_parent");
        // Both policies are labelled for the accounting record.
        assert_eq!((CacheKeyPolicy::Parent.label(), CacheKeyPolicy::Own.label()), ("parent", "own"));
    }

    /// `handoff.enabled` drops the handoff the reload put back, and nothing else.
    #[test]
    fn the_handoff_gate_matches_only_the_reloaded_handoff() {
        let message = |value: serde_json::Value| -> Message { serde_json::from_value(value).unwrap() };
        let synthetic = |id: &str| {
            message(serde_json::json!({"type": "synthetic", "id": id, "time": {"created": 0}, "text": "x"}))
        };
        assert!(is_reloaded_handoff(&synthetic("reload:handoff:msg_c")));
        assert!(!is_reloaded_handoff(&synthetic("reload:recent-files")));
        // The same id on another message type is not the handoff note.
        assert!(!is_reloaded_handoff(&message(
            serde_json::json!({"type": "user", "id": "reload:handoff:msg_c", "time": {"created": 0}, "text": "x"})
        )));
    }
}
