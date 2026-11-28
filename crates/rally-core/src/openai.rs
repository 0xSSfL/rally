//! The runtime half of the built-in OpenAI provider plugins (`opencode.provider.openai`,
//! `opencode.provider.chatgpt`, `opencode.provider.openai-context-caps`); the catalog transforms are
//! in `rally_ai::catalog::openai`.
//!
//! - **Loaded state** per location: how the `openai` integration's active connection signs in. It is
//!   loaded when the location's catalog is built and again when the active connection changes
//!   (upstream: when the plugin activates and on every `credential.switched` for the integration).
//! - **Codex's model list** per location: under a Codex sign-in, the account's
//!   `GET /backend-api/codex/models` answer, through the process-wide [`SharedCache`] — the allow-list
//!   the catalog filters against instead of guessing from model ids. Loaded with the first catalog
//!   build (that build waits for it), every 10 minutes, and forced on a `credential.switched`; a
//!   failure keeps the last good list, and without one the catalog falls back to the bundled copy
//!   (`rally_ai::catalog::codex_models::CodexCatalog::bundled`).
//! - **`session.context` / `session.compaction`** (OpenAI plugin, any connection): the default output
//!   limit is dropped for provider `openai`; the ChatGPT backend rejects one, and OpenAI counts one
//!   against rate limits.
//! - **`session.model.request`**: Codex requests go to the Codex base URL with `originator` and
//!   `session-id`; token-sharing requests carry `session-id`, `thread-id` and `x-client-request-id`.
//! - **`session.retry`** (token sharing): sharing failures that will not clear by themselves are not
//!   retried.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use rally_ai::catalog::codex_models::{CodexCatalog, client_version};
use rally_ai::catalog::openai::{CODEX_BASE_URL, INTEGRATION_ID, SignIn};
use rally_ai::credentials::flows::codex;
use rally_ai::credentials::{CredentialValue, Integrations};
use serde_json::Value;

use crate::bus::Bus;
use crate::shared_cache::{GLOBAL, INTERVAL, LoadError, SharedCache};

/// `Codex`'s request timeout for the model list.
const TIMEOUT: Duration = Duration::from_secs(5);

/// What one Codex sign-in may serve: the account's live list, when one was loaded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodexState {
    /// The connection the list was fetched for.
    pub connection: Option<String>,
    /// The account's `/models` answer; `None` until it loads, and the catalog then uses the bundled one.
    pub models: Option<Arc<CodexCatalog>>,
}

struct Location {
    state: RwLock<CodexState>,
    /// One `apply` at a time.
    applying: tokio::sync::Mutex<()>,
    /// The running forced load after an account switch (`FiberHandle`).
    loading: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The 10-minute refresh timer.
    timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
    initialized: tokio::sync::OnceCell<()>,
    integrations: Arc<Integrations>,
}

impl Drop for Location {
    fn drop(&mut self) {
        if let Some(loading) = self.loading.get_mut().take() {
            loading.abort();
        }
        if let Some(timer) = self.timer.get_mut().take() {
            timer.abort();
        }
    }
}

pub struct OpenAi {
    states: Mutex<HashMap<String, SignIn>>,
    /// The loaded Codex model lists, per location.
    locations: Mutex<HashMap<String, Arc<Location>>>,
    http: reqwest::Client,
    user_agent: String,
    bus: Bus,
    cache: Arc<SharedCache>,
    subscribed: std::sync::Once,
    /// Bumped whenever a location's model list changes or a location is dropped: catalogs built from
    /// an older list are stale.
    revision: std::sync::atomic::AtomicU64,
}

impl OpenAi {
    pub fn new(bus: Bus, version: &str) -> Arc<Self> {
        Arc::new(OpenAi {
            states: Mutex::new(HashMap::new()),
            locations: Mutex::new(HashMap::new()),
            http: rally_util::http::client(),
            user_agent: rally_ai::credentials::user_agent(rally_util::version::CHANNEL, version, rally_util::version::ARTIFACT),
            bus,
            cache: GLOBAL.clone(),
            subscribed: std::sync::Once::new(),
            revision: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Records the sign-in state location `key`'s catalog was built with.
    pub fn set(&self, key: &str, state: SignIn) {
        self.states.lock().insert(key.to_string(), state);
    }

    /// The loaded sign-in state of location `key` ([`SignIn::None`] before its catalog is built).
    pub fn get(&self, key: &str) -> SignIn {
        self.states.lock().get(key).cloned().unwrap_or_default()
    }

    /// Forgets a closed location.
    pub fn remove(&self, key: &str) {
        self.states.lock().remove(key);
        if self.locations.lock().remove(key).is_some() {
            self.bump();
        }
    }

    /// The Codex model list loaded for location `key` (`None`: not loaded, the catalog uses the bundled
    /// one).
    pub fn catalog(&self, key: &str) -> Option<Arc<CodexCatalog>> {
        self.locations.lock().get(key).and_then(|l| l.state.read().models.clone())
    }

    /// Changes whenever any location's loaded list changes (part of the catalog cache key).
    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn bump(&self) {
        self.revision.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Called after a catalog build of location `key` under a Codex sign-in: runs the initial load once
    /// (the first build waits for it), then refreshes every 10 minutes. Returns whether the list
    /// changed, i.e. the catalog must be built again.
    pub async fn register(self: &Arc<Self>, key: &str, integrations: &Arc<Integrations>) -> bool {
        let location = self.location(key, integrations);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            self.subscribe(&runtime);
        }
        if location.initialized.initialized() {
            return false;
        }
        let mut changed = false;
        location
            .initialized
            .get_or_init(|| async {
                let loaded = self.load(&location, INTERVAL, false).await;
                changed = self.apply(&location, loaded).await;
            })
            .await;
        self.start_timer(key, &location);
        changed
    }

    fn location(&self, key: &str, integrations: &Arc<Integrations>) -> Arc<Location> {
        self.locations
            .lock()
            .entry(key.to_string())
            .or_insert_with(|| {
                Arc::new(Location {
                    state: RwLock::new(CodexState::default()),
                    applying: tokio::sync::Mutex::new(()),
                    loading: Mutex::new(None),
                    timer: Mutex::new(None),
                    initialized: tokio::sync::OnceCell::new(),
                    integrations: integrations.clone(),
                })
            })
            .clone()
    }

    /// Takes a loaded list unless its connection is no longer the active one. Returns whether the state
    /// changed.
    async fn apply(&self, location: &Location, loaded: CodexState) -> bool {
        let _permit = location.applying.lock().await;
        let active = location.integrations.active(INTEGRATION_ID).await.ok().flatten().map(|c| c.key());
        if loaded.connection != active {
            return false;
        }
        let mut current = location.state.write();
        if *current == loaded {
            return false;
        }
        *current = loaded;
        drop(current);
        self.bump();
        true
    }

    /// `ctx.provider.reload()`: the Provider State notifies, then the Model State.
    fn reload(&self, key: &str) {
        let at = Some(rally_schema::types::LocationRef { directory: key.to_string(), workspace_id: None });
        self.bus.publish("provider.updated", serde_json::json!({}), at.clone());
        self.bus.publish("model.updated", serde_json::json!({}), at);
    }

    /// Loads and applies, reloading the providers when the list changed.
    async fn refresh(self: &Arc<Self>, key: String, location: Arc<Location>, interval: Duration, force: bool) {
        let loaded = self.load(&location, interval, force).await;
        if self.apply(&location, loaded).await {
            self.reload(&key);
        }
    }

    /// Every 10 minutes, a refresh (`FiberHandle.run(..., { onlyIfMissing: true })`). The task holds
    /// a weak location so closing it ends the timer.
    fn start_timer(self: &Arc<Self>, key: &str, location: &Arc<Location>) {
        let mut timer = location.timer.lock();
        if timer.is_some() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let openai = Arc::downgrade(self);
        let target = Arc::downgrade(location);
        let owned = key.to_string();
        *timer = Some(runtime.spawn(async move {
            loop {
                tokio::time::sleep(INTERVAL).await;
                let (Some(openai), Some(target)) = (openai.upgrade(), target.upgrade()) else { return };
                openai.refresh(owned.clone(), target, INTERVAL, false).await;
            }
        }));
    }

    /// After an account switch, the new account's list is fetched (forced) and applied; a switch
    /// replaces a running load.
    fn switched(self: &Arc<Self>, key: String, location: Arc<Location>) {
        let openai = self.clone();
        let target = location.clone();
        let owned = key.clone();
        let task = tokio::spawn(async move {
            let _ = target.initialized.set(());
            openai.refresh(owned, target, INTERVAL, true).await;
        });
        if let Some(previous) = location.loading.lock().replace(task) {
            previous.abort();
        }
    }

    /// `credential.switched` for `openai` refetches every location that has a list.
    fn subscribe(self: &Arc<Self>, runtime: &tokio::runtime::Handle) {
        let mut events = self.bus.subscribe();
        let weak = Arc::downgrade(self);
        self.subscribed.call_once(|| {
            runtime.spawn(async move {
                loop {
                    let event = match events.recv().await {
                        Ok(event) => event,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return,
                    };
                    if event.kind != "credential.switched" || event.data.get("integrationID").and_then(Value::as_str) != Some(INTEGRATION_ID) {
                        continue;
                    }
                    let Some(openai) = weak.upgrade() else { return };
                    let locations: Vec<(String, Arc<Location>)> = openai.locations.lock().iter().map(|(k, l)| (k.clone(), l.clone())).collect();
                    for (key, location) in locations {
                        openai.switched(key, location);
                    }
                }
            });
        });
    }

    /// The account's `/models` answer, through the shared cache. Only a Codex sign-in has one.
    async fn load(&self, location: &Location, interval: Duration, force: bool) -> CodexState {
        let integrations = &location.integrations;
        let connection = integrations.active(INTEGRATION_ID).await.ok().flatten();
        let credential = match &connection {
            Some(connection) => integrations.resolve(connection).await.ok().flatten(),
            None => None,
        };
        let connection_key = connection.as_ref().map(|c| c.key());
        let (Some(key), Some(CredentialValue::Oauth { method_id, access, metadata, .. })) = (connection_key.clone(), credential) else {
            return CodexState { connection: connection_key, models: None };
        };
        if !matches!(method_id.as_str(), codex::BROWSER_METHOD_ID | codex::HEADLESS_METHOD_ID) {
            return CodexState { connection: connection_key, models: None };
        }
        if !fetch_enabled() {
            return CodexState { connection: connection_key, models: None };
        }
        let account = metadata.as_ref().and_then(|m| m.get("accountID")).and_then(Value::as_str).map(String::from);
        let cache_key = format!("codex-models:{key}");
        let (http, user_agent, token) = (self.http.clone(), self.user_agent.clone(), access);
        let models = self
            .cache
            .get(&cache_key, interval, force, move || fetch_models(http.clone(), token.clone(), account.clone(), user_agent.clone()))
            .await
            .ok()
            .flatten();
        CodexState { connection: connection_key, models }
    }
}

/// Test-only: forces the Codex `/models` fetch on even when `OPENCODE_DISABLE_MODELS_FETCH` is set
/// (the suite sets it globally; the mock serves the answer locally).
pub const CODEX_MODELS_FETCH: &str = "RALLY_TEST_CODEX_MODELS_FETCH";

/// Network fetch enabled (`!OPENCODE_DISABLE_MODELS_FETCH`), the switch the models.dev fetch honours too,
/// so the suite never reaches OpenAI unless a test sets the explicit override for its local mock.
fn fetch_enabled() -> bool {
    std::env::var(CODEX_MODELS_FETCH).is_ok_and(|v| v == "1")
        || !std::env::var("OPENCODE_DISABLE_MODELS_FETCH").is_ok_and(|value| value == "1" || value.to_lowercase() == "true")
}

/// Test-only: replaces the Codex backend base for `fetch_models`, so tests can serve `/models` locally.
pub const CODEX_MODELS_URL_OVERRIDE: &str = "RALLY_TEST_CODEX_MODELS_URL";

/// `GET <codex base>/models?client_version=<v>` (5 s): the account's allow-list.
///
/// `client_version` is required — the server filters each model by its `minimal_client_version` and
/// rejects the request without the parameter — and `chatgpt-account-id` is the header Codex sends. A
/// non-2xx answer is a [`LoadError`] so the shared cache keeps the last good list and retries
/// transient failures.
async fn fetch_models(http: reqwest::Client, token: String, account: Option<String>, user_agent: String) -> Result<Option<Arc<CodexCatalog>>, LoadError> {
    let base = std::env::var(CODEX_MODELS_URL_OVERRIDE).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| CODEX_BASE_URL.to_string());
    let url = format!("{}/models?client_version={}", base.trim_end_matches('/'), client_version());
    let exchange = async {
        let mut request = http
            .get(&url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .header("User-Agent", user_agent);
        if let Some(account) = account {
            request = request.header("chatgpt-account-id", account);
        }
        let response = request.send().await.map_err(|e| LoadError::request(&e))?;
        if !response.status().is_success() {
            return Err(LoadError::status(response.status().as_u16()));
        }
        let body: Value = response.json().await.map_err(|e| LoadError::new(e.to_string(), false))?;
        CodexCatalog::decode(&body).map(Arc::new).map(Some).map_err(|e| LoadError::new(e, false))
    };
    tokio::time::timeout(TIMEOUT, exchange).await.map_err(|_| LoadError::new("TimeoutError", true))?
}
