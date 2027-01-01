//! Location service cache (`LocationServiceMap`): one lazily built service graph per requested
//! directory, keyed by its canonical form (`LocationServiceMap.canonical`: normalized, no trailing
//! separator), so `/p/` and `/p` share one location.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use rally_core::app::App;
use rally_core::location::Location;
use rally_git::{Git, SnapshotLocation, Snapshots};
use rally_server::ApiError;
use parking_lot::Mutex;
use serde_json::json;
use tokio::sync::OnceCell;

/// Ephemeral `*.updated` notifications upstream emits when a location boots (see `Locations::build`).
const BOOT_NOTIFICATIONS: [&str; 9] = [
    "integration.updated",
    "provider.updated",
    "model.updated",
    "agent.updated",
    "command.updated",
    "skill.updated",
    "websearch.updated",
    "reference.updated",
    "plugin.updated",
];

/// Services of one loaded location.
pub struct Loc {
    /// The canonical requested directory (cache key, `location.get`'s directory and boot events' location).
    pub key: String,
    pub location: Arc<Location>,
    pub snapshots: Snapshots,
    /// Cached VCS info and the branch watcher.
    pub vcs_state: crate::vcs_watch::VcsState,
}

impl Loc {
    /// Canonical (realpath) location directory.
    pub fn directory(&self) -> &Path {
        &self.location.directory
    }

    /// Project worktree root (`location.project.directory`).
    pub fn project_directory(&self) -> &Path {
        &self.location.project.directory
    }

    pub fn project_id(&self) -> &str {
        &self.location.project.id
    }

    pub fn vcs(&self) -> Option<&'static str> {
        self.location.project.vcs.as_ref().map(|v| v.kind())
    }

    pub fn git_vcs(&self) -> Option<rally_git::GitVcs> {
        (self.vcs() == Some("git")).then(|| rally_git::GitVcs::new(self.directory(), self.project_directory()))
    }
}

type Cell = Arc<OnceCell<Arc<Loc>>>;

/// Computes a gated domain's projection for a location (`crate::notify`).
pub type LocProjector = Arc<dyn Fn(Arc<Loc>, &'static str) -> futures::future::BoxFuture<'static, Option<String>> + Send + Sync>;

/// Locations whose configuration changed: their services are rebuilt, and the rebuild notifies like
/// upstream's in-place State reload instead of a fresh boot. Holds the replaced services, if any.
type Reloading = Arc<Mutex<HashMap<String, Option<Arc<Loc>>>>>;

pub struct Locations {
    app: Arc<App>,
    runner: Option<Arc<rally_core::runner::Engine>>,
    git: Git,
    map: Arc<Mutex<IndexMap<String, Cell>>>,
    /// Runs before a location is built (the models.dev refresh starts when the first location boots).
    on_build: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    reloading: Reloading,
    projector: Mutex<Option<LocProjector>>,
    /// Locations built by [`Locations::get_activating`] whose boot burst waits for [`Locations::finish_boot`],
    /// with their pending notifications.
    deferred: Mutex<HashMap<String, Option<DeferredBoot>>>,
    /// Bumped by `forget`: a build that started before an invalidation
    /// (e.g. trust revoke) must not activate plugins/MCP or hand out
    /// its stale location when it finishes.
    generations: Arc<Mutex<HashMap<String, u64>>>,
}

/// A boot burst that has not been published yet.
struct DeferredBoot {
    loc: Arc<Loc>,
    at: rally_schema::types::LocationRef,
    notify: Notify,
    generation: u64,
}

fn is_dir(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

impl Locations {
    pub fn new(app: Arc<App>, runner: Option<Arc<rally_core::runner::Engine>>) -> Self {
        let map: Arc<Mutex<IndexMap<String, Cell>>> = Arc::new(Mutex::new(IndexMap::new()));
        let reloading: Reloading = Arc::new(Mutex::new(HashMap::new()));
        // Plugins changed a location's VCS providers: the Vcs State notify refreshes the info
        // (once the boot refresh ran).
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let mut rx = app.plugins.subscribe_changes();
            let (weak, app) = (Arc::downgrade(&map), app.clone());
            handle.spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(change) if change.domain == "vcs" => {
                            let Some(map) = weak.upgrade() else { break };
                            let loc = map.lock().get(&change.key).and_then(|c| c.get().cloned());
                            if let Some(loc) = loc.filter(|l| l.vcs_state.cached().is_some()) {
                                crate::vcs_watch::refresh(&app, &loc).await;
                            }
                        }
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak.strong_count() == 0 {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        Locations {
            app,
            runner,
            git: Git::new(),
            map,
            on_build: Mutex::new(None),
            reloading,
            projector: Mutex::new(None),
            deferred: Mutex::new(HashMap::new()),
            generations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Installs the domain projections the boot and reload notifications compare.
    pub fn set_projector(&self, projector: LocProjector) {
        *self.projector.lock() = Some(projector);
    }

    /// Core reloaded a location's configuration (`config.updated`): drop its cached services, keeping them as
    /// the reload's baseline. Whether the location was loaded.
    pub(crate) fn config_updated(&self, directory: &str) -> bool {
        let dir = rally_core::location::canonical_directory(directory);
        let previous = self.map.lock().shift_remove(&dir);
        let Some(previous) = previous else { return false };
        self.reloading.lock().insert(dir, previous.get().cloned());
        true
    }

    /// The services of a loaded location, without building them.
    pub fn loaded(&self, directory: &str) -> Option<Arc<Loc>> {
        self.map.lock().get(&rally_core::location::canonical_directory(directory)).and_then(|c| c.get().cloned())
    }

    pub fn git(&self) -> &Git {
        &self.git
    }

    /// Loaded location keys (`debug.location.list`), in load order.
    pub fn keys(&self) -> Vec<String> {
        self.map.lock().iter().filter(|(_, c)| c.initialized()).map(|(k, _)| k.clone()).collect()
    }

    /// Every location key, including ones still booting (trust reload
    /// must not miss a location loading under the old decision).
    pub fn all_keys(&self) -> Vec<String> {
        self.map.lock().keys().cloned().collect()
    }

    /// Get or build the services for `directory`.
    pub async fn get(&self, directory: &str) -> Result<Arc<Loc>, ApiError> {
        self.get_booting(directory).await.map(|(loc, _)| loc)
    }

    /// [`Locations::get`], also saying whether this call booted the location (a first build, not a configuration
    /// reload): its plugins then activate in the background, after the call went on.
    pub async fn get_booting(&self, directory: &str) -> Result<(Arc<Loc>, bool), ApiError> {
        let canonical = rally_core::location::canonical_directory(directory);
        let directory = canonical.as_str();
        // A build invalidated mid-boot (trust revoke/grant) is dropped
        // and rebuilt under the new decision, bounded so a flapping
        // invalidation cannot loop forever.
        for _ in 0..3 {
            let generation = self.generation(directory);
            let cell = self.map.lock().entry(directory.to_string()).or_default().clone();
            let booted = std::sync::atomic::AtomicBool::new(false);
            let result = cell
                .get_or_try_init(|| {
                    let reload = self.reloading.lock().contains_key(directory);
                    booted.store(!reload, std::sync::atomic::Ordering::Relaxed);
                    self.build(directory, generation)
                })
                .await
                .cloned();
            let invalidated = result.as_ref().is_err_and(|e| {
                format!("{e:?}").contains("location invalidated during boot")
            });
            if invalidated || self.generation(directory) != generation {
                let mut map = self.map.lock();
                if map.get(directory).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
                    map.shift_remove(directory);
                }
                continue;
            }
            if result.is_err() {
                let mut map = self.map.lock();
                if map.get(directory).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
                    map.shift_remove(directory);
                }
            }
            return result.map(|loc| (loc, booted.load(std::sync::atomic::Ordering::Relaxed)));
        }
        Err(ApiError::defect("location kept changing during boot"))
    }

    /// [`Locations::get`] for a request that does not wait for the location's plugins (credential creation at the
    /// global config location): a location it boots is still activating while the request goes on, so its boot
    /// burst comes after the request's own events ([`Locations::finish_boot`]), and [`Locations::activating`]
    /// says so meanwhile.
    pub async fn get_activating(&self, directory: &str) -> Result<Arc<Loc>, ApiError> {
        let canonical = rally_core::location::canonical_directory(directory);
        let fresh = !self.map.lock().contains_key(&canonical);
        if fresh {
            self.deferred.lock().insert(canonical.clone(), None);
        }
        let result = self.get(&canonical).await;
        if fresh && result.is_err() {
            self.deferred.lock().remove(&canonical);
        }
        result
    }

    /// Whether a location booted by [`Locations::get_activating`] has not announced its boot yet.
    pub fn activating(&self, directory: &str) -> bool {
        self.deferred.lock().contains_key(&rally_core::location::canonical_directory(directory))
    }

    /// Publishes the boot burst [`Locations::get_activating`] held back.
    pub async fn finish_boot(&self, directory: &str) {
        let pending = self.deferred.lock().remove(&rally_core::location::canonical_directory(directory)).flatten();
        if let Some(DeferredBoot { loc, at, notify, generation }) = pending {
            if self.generation(&loc.key) == generation {
                boot_notifications(&self.app, &self.git, &loc, &at, notify).await;
            }
        }
    }

    /// Run `f` before every location build.
    pub fn on_build(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.on_build.lock() = Some(f);
    }

    async fn build(&self, directory: &str, generation: u64) -> Result<Arc<Loc>, ApiError> {
        if !is_dir(directory) {
            return Err(ApiError::location_not_found(directory));
        }
        let hook = self.on_build.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        let loaded = match &self.runner {
            Some(r) => r.location(directory).await,
            None => Location::load_with(&self.app.global, &self.app.bus, Path::new(directory), self.app.wellknown.get().cloned()).await.map(Arc::new),
        };
        let location = loaded.map_err(|e| {
            if is_dir(directory) { ApiError::defect(format!("location load failed: {e:#}")) } else { ApiError::location_not_found(directory) }
        })?;
        if self.generation(directory) != generation {
            // Invalidated while loading (e.g. trust revoked): do not
            // activate plugins/MCP from the stale configuration.
            return Err(ApiError::defect("location invalidated during boot"));
        }
        // Plugins activate asynchronously (`PluginSupervisor`); the runner already started them
        // for its own location load.
        self.app.plugins.ensure(&location);
        let snapshots = Snapshots::new(
            self.git.clone(),
            SnapshotLocation {
                data: self.app.global.data.clone(),
                project_id: location.project.id.clone(),
                project_directory: location.project.directory.clone(),
                directory: location.directory.clone(),
                vcs: location.project.vcs.as_ref().map(|v| v.kind().to_string()),
            },
        );
        let loc = Arc::new(Loc { key: directory.to_string(), location, snapshots, vcs_state: Default::default() });
        let at = rally_schema::types::LocationRef { directory: directory.to_string(), workspace_id: None };
        // A configuration reload: the rebuilt services notify like an in-place reload, and keep the VCS info.
        let reload = self.reloading.lock().remove(directory);
        // A boot starts the local model discovery plugins (upstream: during plugin activation, inside the boot batch).
        if reload.is_none() {
            self.app.plugins.local.boot(&loc.key);
        }
        if let Some(Some(previous)) = &reload {
            loc.vcs_state.seed(previous.vcs_state.cached());
        }
        let notify = Notify {
            reload: reload.is_some(),
            previous: reload.flatten(),
            projector: self.projector.lock().clone(),
            runner: self.runner.clone(),
            generation,
            generations: self.generations.clone(),
        };
        // `LocationLifecycle` activates the project inside the location's service scope, so the
        // event carries the location (core/src/location-lifecycle.ts:32, bus.ts publish).
        self.activate(loc.project_id(), Some(at.clone()));
        if rally_core::plugins::Plugins::has_operations(&loc.location) && !self.app.plugins.activated(&loc.key) {
            // Configured plugins: the boot batch ends when their activation settles.
            let (app, git, loc2, at2) = (self.app.clone(), self.git.clone(), loc.clone(), at.clone());
            let generations = self.generations.clone();
            let key = loc.key.clone();
            tokio::spawn(async move {
                app.plugins.await_activation(&loc2.key).await;
                if generations.lock().get(&key).copied().unwrap_or(0) != generation {
                    return;
                }
                boot_notifications(&app, &git, &loc2, &at2, notify).await;
                app.plugins.rebuild(&loc2.location).await;
            });
            return Ok(loc);
        }
        if let Some(slot) = self.deferred.lock().get_mut(directory) {
            *slot = Some(DeferredBoot { loc: loc.clone(), at, notify, generation });
            return Ok(loc);
        }
        boot_notifications(&self.app, &self.git, &loc, &at, notify).await;
        Ok(loc)
    }
}

/// How a built location announces itself.
struct Notify {
    /// Rebuilt after a configuration change rather than booted.
    reload: bool,
    /// The services the reload replaced: their projections are the baseline when none was recorded yet.
    previous: Option<Arc<Loc>>,
    projector: Option<LocProjector>,
    /// Owns the location's MCP servers, which a boot starts.
    runner: Option<Arc<rally_core::runner::Engine>>,
    /// Generation at build time; boot notifications (MCP creation)
    /// are skipped when an invalidation landed since.
    generation: u64,
    generations: Arc<Mutex<HashMap<String, u64>>>,
}

/// A configuration reload's notifications (upstream reloads each domain State in place): provider and model
/// always notify (twice: once for the configuration, once for the provider plugins' rebuild), every other
/// domain only when its projection changed (`State.changes`).
const RELOAD_NOTIFICATIONS: [&str; 11] = [
    "integration",
    "provider",
    "model",
    "provider",
    "model",
    "command",
    "agent",
    "skill",
    "websearch",
    "reference",
    "plugin",
];

/// The `*.updated` notifications of a location's boot batch (or configuration reload), then the branch watcher.
async fn boot_notifications(app: &Arc<App>, git: &Git, loc: &Arc<Loc>, at: &rally_schema::types::LocationRef, notify: Notify) {
    if notify.reload {
        crate::vcs_watch::refresh(app, loc).await;
        for domain in RELOAD_NOTIFICATIONS {
            let gated = rally_core::plugins::GATED_DOMAINS.contains(&domain);
            if gated && let Some(projector) = &notify.projector {
                // A location's first notify always fires (its boot); the replaced services' projection is what
                // it announced, unless a later notify recorded one.
                if !app.plugins.has_projection(&loc.key, domain)
                    && let Some(previous) = &notify.previous
                    && let Some(baseline) = projector(previous.clone(), domain).await
                {
                    app.plugins.note_projection(&loc.key, domain, baseline);
                }
                let changed = match projector(loc.clone(), domain).await {
                    Some(projection) => app.plugins.note_projection(&loc.key, domain, projection),
                    None => true,
                };
                if !changed {
                    continue;
                }
            }
            app.bus.publish(&format!("{domain}.updated"), json!({}), Some(at.clone()));
        }
        // The local model discovery plugins follow the reloaded configuration (after its notifications).
        app.plugins.local.reconfigure(&loc.key);
        let (app, git, loc) = (app.clone(), git.clone(), loc.clone());
        tokio::spawn(async move { crate::vcs_watch::watch(&app, &git, &loc).await });
        return;
    }
    // Booting a location activates the built-in plugins inside one `State.batch`; when the batch
    // ends every State they touched notifies once, in first-change order, and the plugin supervisor
    // then announces its inventory (core/src/plugin.ts `activate`, core/src/state.ts `batch`). With
    // the default plugin set those are exactly these nine events. The MCP State notifies first
    // (`opencode.config.mcp` is the first plugin to touch a State that notifies): it registers the
    // configured servers and starts connecting them, announcing each `pending` (or `disabled`) before
    // the burst (core/src/mcp/index.ts `reconcile`).
    if notify.generations.lock().get(&loc.key).copied().unwrap_or(0) != notify.generation {
        return;
    }
    if let Some(runner) = &notify.runner {
        runner.mcp(&loc.location).await;
    }
    // The VCS providers register in the same batch; the Vcs State notify refreshes the info and
    // announces the branch when it changed from unknown (core/src/vcs.ts `refresh`). The State
    // notifies where it was first changed: by the git plugin (after models, before agents), or in
    // a Mercurial location, where the git plugin skips, by the hg plugin (right after the skills,
    // before the provider plugins, whose `opencode.provider.opencode` touches the artifact State).
    let hg = loc.vcs() == Some("hg");
    // A configured plugin that registers artifact providers (`ctx.experimental.artifact.transform`) changes the
    // artifact State in the same batch, after the built-ins before the configured plugins and before the `post`
    // ones (the first to touch references is `opencode.config.reference`): its first notify always fires.
    let artifacts = app.plugins.transforms(&loc.key, rally_core::artifact::DOMAIN);
    // 2.3.1: the built-in `opencode.provider.opencode` plugin transforms the artifact State too (its OpenCode Console
    // provider, added only while Console offers artifacts), after the skills and before web search.
    let console_artifacts = app.plugins.builtin_enabled(&loc.key, "opencode.provider.opencode");
    // Upstream's local model discovery plugins ask their servers while the boot batch runs: an answer that comes
    // at once is part of these notifications (a server that does not answer within the budget announces later).
    app.plugins.local.first_round(&loc.key, std::time::Duration::from_millis(250)).await;
    for kind in BOOT_NOTIFICATIONS {
        if kind == "agent.updated" && !hg {
            crate::vcs_watch::refresh(app, loc).await;
        }
        if kind == "reference.updated" && artifacts && !console_artifacts {
            app.bus.publish("artifact.updated", json!({}), Some(at.clone()));
        }
        app.bus.publish(kind, json!({}), Some(at.clone()));
        if kind == "skill.updated" {
            if hg {
                crate::vcs_watch::refresh(app, loc).await;
            }
            if console_artifacts {
                app.bus.publish("artifact.updated", json!({}), Some(at.clone()));
            }
        }
    }
    // A booted location's first notify always fires: whatever was recorded for an earlier instance is stale.
    app.plugins.forget_projections(&loc.key);
    // The artifact State announced its providers in the burst; a later notify compares with them.
    if (artifacts || console_artifacts)
        && let Some(projector) = &notify.projector
        && let Some(projection) = projector(loc.clone(), rally_core::artifact::DOMAIN).await
    {
        app.plugins.note_projection(&loc.key, rally_core::artifact::DOMAIN, projection);
    }
    // The local model discovery plugins started with the boot; what they find from now on announces itself.
    app.plugins.local.booted(&loc.key).await;
    // `LocationWatcher` starts once plugins have activated, in the background.
    let (app, git, loc) = (app.clone(), git.clone(), loc.clone());
    tokio::spawn(async move { crate::vcs_watch::watch(&app, &git, &loc).await });
}

impl Locations {

    /// `Project.activate`: records activity at most once per minute per project.
    pub fn activate(&self, project_id: &str, location: Option<rally_schema::types::LocationRef>) {
        rally_core::project::activate(&self.app.bus, &self.app.project_activity, project_id, location);
    }

    /// Shut a location down (`LocationLifecycle.shutdown`): announce `location.shutdown`.
    fn shutdown(&self, directory: &str) {
        self.app.bus.publish(
            "location.shutdown",
            json!({}),
            Some(rally_schema::types::LocationRef { directory: directory.to_string(), workspace_id: None }),
        );
    }

    /// Drop the cached services of a location without announcing a shutdown (configuration reload).
    pub fn forget(&self, directory: &str) {
        let key = rally_core::location::canonical_directory(directory);
        *self.generations.lock().entry(key.clone()).or_default() += 1;
        self.map.lock().shift_remove(&key);
    }

    fn generation(&self, directory: &str) -> u64 {
        self.generations.lock().get(directory).copied().unwrap_or(0)
    }

    /// `Instance.live`: whether the location is loaded or being built, without booting it.
    pub fn is_live(&self, directory: &str) -> bool {
        self.map.lock().contains_key(&rally_core::location::canonical_directory(directory))
    }

    /// `LocationServiceMap.invalidate(ref)` (`debug.location.evict`, `vcs.init`, `location.reload`):
    /// shut the location down (`LocationLifecycle.shutdown`: pending permissions rejected, forms
    /// cancelled, MCP servers stopped via `runner.close_location`), then announce
    /// `location.shutdown`.
    pub async fn evict(&self, directory: &str) {
        let canonical = rally_core::location::canonical_directory(directory);
        let directory = canonical.as_str();
        let removed = self.map.lock().shift_remove(directory);
        match &self.runner {
            Some(r) => r.close_location(directory).await,
            None => self.app.plugins.close(directory).await,
        }
        if removed.is_some_and(|c| c.initialized()) {
            self.shutdown(directory);
        }
    }

    /// `LocationServiceMap.reload()`: invalidate every loaded location and rebuild them all.
    pub async fn reload(&self) -> Result<(), ApiError> {
        let keys = self.keys();
        for key in &keys {
            self.evict(key).await;
        }
        let results = futures::future::join_all(keys.iter().map(|k| self.get(k))).await;
        if let Some(Err(e)) = results.into_iter().find(Result::is_err) {
            let message = match &e {
                ApiError::Typed { body, .. } => body.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string(),
                other => other.to_string(),
            };
            return Err(ApiError::service_unavailable(message, Some("location".into())));
        }
        tracing::info!(count = keys.len(), "location services reloaded");
        Ok(())
    }

    /// Paths of every loaded location, used by `permission.request.list` filtering.
    pub fn canonical_of(&self, directory: &str) -> PathBuf {
        rally_util::fs::canonicalize(directory).unwrap_or_else(|_| PathBuf::from(directory))
    }
}
