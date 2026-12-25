//! Web search backend (`core/src/websearch.ts`, `core/src/plugin/websearch/*`,
//! OpenCode Console provider from `core/src/plugin/provider/opencode.ts`).
//!
//! The service owns provider registration, the persisted/configured selection and
//! provider cooldowns. With no selection the service is automatic over the five
//! built-in providers only (keyed built-ins first, then the keyless order),
//! falling back across the chain on failure or empty results. Plugin/Console
//! providers are privacy boundaries: they run only when explicitly pinned,
//! named by an explicit provider id, or allowlisted in
//! `research.fallback.providers`. Providers perform the actual HTTP calls.

mod console;
mod exa;
mod firecrawl;
mod http;
mod parallel;
mod tavily;
mod tinyfish;

pub use console::{ConsoleCredential, ConsoleCredentialFn, ConsoleProvider, normalize_server, DEFAULT_SERVER};
pub use exa::ExaProvider;
pub use firecrawl::FirecrawlProvider;
pub use http::{MAX_RESPONSE_BYTES, parse_response};
pub use parallel::ParallelProvider;
pub use tavily::TavilyProvider;
pub use tinyfish::TinyFishProvider;

use crate::research::{AttemptAdmission, AttemptContext, AttemptDecision};
use async_trait::async_trait;
use parking_lot::{Mutex, RwLock};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

/// KV key holding the persisted selection.
pub const PROVIDER_KEY: &str = "websearch:provider";
/// `App.make()` defaults: `opencode/${channel}/${version}/${name}`.
pub const DEFAULT_USER_AGENT: &str = "opencode/unknown/unknown/opencode";

/// `WebSearch.Selection` = provider id | `"random"` | `false`.
///
/// No selection at all is automatic (see the module docs); `"random"` is kept
/// decodable for compatibility and means the same automatic chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Provider(String),
    Random,
    Disabled,
}

impl Selection {
    pub fn to_json(&self) -> Value {
        match self {
            Selection::Provider(id) => Value::String(id.clone()),
            Selection::Random => Value::String("random".into()),
            Selection::Disabled => Value::Bool(false),
        }
    }

    /// Decode like `Schema.Union([ID, Literal("random"), Literal(false)])`.
    pub fn from_json(value: &Value) -> Option<Selection> {
        match value {
            Value::String(s) if s == "random" => Some(Selection::Random),
            Value::String(s) => Some(Selection::Provider(s.clone())),
            Value::Bool(false) => Some(Selection::Disabled),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
}

/// `WebSearch.Result`: `{url, title?, content?, time:{published?}}` (published = ms since epoch).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SearchResult {
    pub url: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub published: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct SearchResultWire {
    url: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    content: Option<String>,
    time: TimeWire,
}

#[derive(Serialize, Deserialize)]
struct TimeWire {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    published: Option<f64>,
}

impl Serialize for SearchResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SearchResultWire {
            url: self.url.clone(),
            title: self.title.clone(),
            content: self.content.clone(),
            time: TimeWire { published: self.published.map(|p| p as f64) },
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SearchResult {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = SearchResultWire::deserialize(deserializer)?;
        if let Some(p) = wire.time.published
            && !p.is_finite()
        {
            return Err(serde::de::Error::custom("Expected a finite number"));
        }
        Ok(SearchResult {
            url: wire.url,
            title: wire.title,
            content: wire.content,
            published: wire.time.published.map(|p| p as i64),
        })
    }
}

/// `WebSearch.Response`: `{providerID, results}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    pub results: Vec<SearchResult>,
}

/// Why a provider attempt failed. Fallback and research admission use this to
/// tell a genuine outage from a provider that answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderErrorKind {
    /// The request never reached an HTTP response (connect/DNS/body stream).
    Transport,
    /// The request or MCP call exceeded its time budget.
    Timeout,
    /// A well-formed HTTP/MCP exchange carried an invalid protocol shape.
    Protocol,
    /// A provider payload could not be decoded.
    Decode,
    /// The MCP tool reported an execution error with no more specific cause.
    Tool,
    /// The provider rejected the credential (HTTP 401/403 or an auth message).
    Authentication,
    /// The provider refused anonymous/keyless access; a credential is required.
    AnonymousUnavailable,
    /// The provider asked the caller to slow down (HTTP 429 or a rate-limit message).
    RateLimited,
    /// The account is out of credits or over its plan (HTTP 402 or a quota message).
    QuotaExceeded,
    /// Local research admission denied this attempt; no request was sent.
    Admission,
    /// No classification applies.
    Unknown,
}

impl ProviderErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderErrorKind::Transport => "transport",
            ProviderErrorKind::Timeout => "timeout",
            ProviderErrorKind::Protocol => "protocol",
            ProviderErrorKind::Decode => "decode",
            ProviderErrorKind::Tool => "tool",
            ProviderErrorKind::Authentication => "authentication",
            ProviderErrorKind::AnonymousUnavailable => "anonymous_unavailable",
            ProviderErrorKind::RateLimited => "rate_limited",
            ProviderErrorKind::QuotaExceeded => "quota_exceeded",
            ProviderErrorKind::Admission => "admission",
            ProviderErrorKind::Unknown => "unknown",
        }
    }
}

fn kind_for_status(status: u16) -> ProviderErrorKind {
    match status {
        401 | 403 => ProviderErrorKind::Authentication,
        402 => ProviderErrorKind::QuotaExceeded,
        408 | 504 => ProviderErrorKind::Timeout,
        429 => ProviderErrorKind::RateLimited,
        400..=499 => ProviderErrorKind::Protocol,
        500..=599 => ProviderErrorKind::Protocol,
        _ => ProviderErrorKind::Unknown,
    }
}

/// Failure of a provider call. `status` is set only for HTTP status failures
/// (Effect `HttpClientError` with a response), `retry_after` is that response's header.
/// `message` is always credential-redacted; `kind` classifies the failure.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderError {
    pub message: String,
    pub status: Option<u16>,
    pub retry_after: Option<String>,
    pub kind: ProviderErrorKind,
}

impl ProviderError {
    pub fn new(message: impl Into<String>) -> Self {
        let message: String = message.into();
        ProviderError {
            message: redact_secrets(&message),
            status: None,
            retry_after: None,
            kind: ProviderErrorKind::Unknown,
        }
    }

    /// A classified error without an HTTP status.
    pub fn with_kind(kind: ProviderErrorKind, message: impl Into<String>) -> Self {
        let message: String = message.into();
        ProviderError { message: redact_secrets(&message), status: None, retry_after: None, kind }
    }

    pub fn decode(message: impl Into<String>) -> Self {
        Self::with_kind(ProviderErrorKind::Decode, message)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::with_kind(ProviderErrorKind::Protocol, message)
    }

    pub fn transport(message: impl Into<String>) -> Self {
        Self::with_kind(ProviderErrorKind::Transport, message)
    }

    pub fn status(status: u16, method: &str, url: &str, retry_after: Option<String>) -> Self {
        ProviderError {
            message: format!("StatusCode: non 2xx status code ({status} {method} {})", redact_url(url)),
            status: Some(status),
            retry_after,
            kind: kind_for_status(status),
        }
    }

    pub fn kind(&self) -> ProviderErrorKind {
        self.kind
    }
}

impl From<String> for ProviderError {
    fn from(message: String) -> Self {
        ProviderError::decode(message)
    }
}

impl From<&str> for ProviderError {
    fn from(message: &str) -> Self {
        ProviderError::decode(message)
    }
}

static BEARER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(bearer\s+)([A-Za-z0-9._~+/=-]+)").unwrap());
/// `Authorization: …`, `"Authorization":"Bearer …"` and quoted JSON variants. The leading
/// word boundary keeps it from matching inside a longer identifier.
static AUTH_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\bauthorization["']?\s*[:=]\s*["']?(?:bearer\s+)?)([^"'\s,;)]+)"#).unwrap()
});
/// `X-API-Key: …`, `api-key=…`, `X-Auth-Token: …`, quoted JSON included. The value stops at
/// `&` so redacting one parameter never consumes the query parameters after it.
static API_KEY_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\b(?:x-)?(?:api[_-]?key|auth[_-]?token)["']?\s*[:=]\s*["']?)([^"'\s,;)&]+)"#).unwrap()
});
static SECRET_QUERY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([?&](?:exaapikey|api[_-]?key|apikey|key|token|access[_-]?token|auth|authorization|secret|password|sig|signature)=)([^&\s#]+)").unwrap()
});
static USERINFO_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://([^/@\s]+)@").unwrap());
/// JWT-shaped credentials (`header.payload.signature`).
static JWT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap());

/// Hide credential-bearing URL parts: userinfo and secret query values.
pub fn redact_url(input: &str) -> String {
    let out = SECRET_QUERY_RE.replace_all(input, "${1}<REDACTED>");
    USERINFO_RE.replace_all(&out, "://<REDACTED>@").into_owned()
}

/// Hide bearer tokens, authorization/API-key header values, JWT-shaped credentials
/// and credential-bearing URLs in a message.
pub fn redact_secrets(input: &str) -> String {
    let out = AUTH_HEADER_RE.replace_all(input, "${1}<REDACTED>");
    let out = API_KEY_HEADER_RE.replace_all(&out, "${1}<REDACTED>");
    let out = BEARER_RE.replace_all(&out, "${1}<REDACTED>");
    let out = JWT_RE.replace_all(&out, "<REDACTED>");
    redact_url(&out)
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}

#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn info(&self) -> ProviderInfo;
    /// True only for the five built-in provider executors. Automatic search
    /// trusts this, never the id alone: a plugin executor registered under a
    /// built-in id (e.g. `parallel`) is still a plugin privacy boundary and
    /// must not join the automatic chain.
    fn is_builtin(&self) -> bool {
        false
    }
    async fn execute(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError>;
}

/// Persistence and credentials the service needs from core.
#[async_trait]
pub trait WebSearchStore: Send + Sync {
    async fn kv_get(&self, key: &str) -> Option<Value>;
    async fn kv_set(&self, key: &str, value: Value);
    async fn kv_remove(&self, key: &str);
    /// Active `key` credential for an integration (`connection.active` + `resolve`), if any.
    async fn api_key(&self, integration_id: &str) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum WebSearchError {
    /// `WebSearch.ProviderRequired`
    ProviderRequired,
    /// `WebSearch.ProviderNotFound`
    ProviderNotFound(String),
    /// `WebSearch.Disabled`
    Disabled,
    /// `WebSearch.Request`
    Request { provider_id: String, error: ProviderError },
}

impl WebSearchError {
    pub fn tag(&self) -> &'static str {
        match self {
            WebSearchError::ProviderRequired => "WebSearch.ProviderRequired",
            WebSearchError::ProviderNotFound(_) => "WebSearch.ProviderNotFound",
            WebSearchError::Disabled => "WebSearch.Disabled",
            WebSearchError::Request { .. } => "WebSearch.Request",
        }
    }
}

impl std::fmt::Display for WebSearchError {
    // Effect TaggedErrors without a message getter have an empty message.
    fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl std::error::Error for WebSearchError {}

/// Integration auth method (`editor.method.update`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationMethod {
    Key,
    Env { names: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationDescriptor {
    pub id: String,
    pub name: String,
    pub methods: Vec<IntegrationMethod>,
}

/// Integrations registered by the built-in web search plugins, in plugin order.
pub fn integrations() -> Vec<IntegrationDescriptor> {
    [
        ("exa", "Exa", "EXA_API_KEY"),
        ("firecrawl", "Firecrawl", "FIRECRAWL_API_KEY"),
        ("parallel", "Parallel", "PARALLEL_API_KEY"),
        ("tavily", "Tavily", "TAVILY_API_KEY"),
        ("tinyfish", "TinyFish", "TINYFISH_API_KEY"),
    ]
    .into_iter()
    .map(|(id, name, env)| IntegrationDescriptor {
        id: id.into(),
        name: name.into(),
        methods: vec![IntegrationMethod::Key, IntegrationMethod::Env { names: vec![env.into()] }],
    })
    .collect()
}

type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Keyless built-in providers in automatic-chain order (live-probed: Parallel
/// answers keyless reliably; the rest are fallbacks when it is limited/down).
const KEYLESS_ORDER: [&str; 5] = ["parallel", "exa", "tavily", "tinyfish", "firecrawl"];

/// Failures that cool a provider down so the next query skips it. Timeout and
/// transport are included so a hanging head is not retried every query.
fn cools_down(kind: ProviderErrorKind) -> bool {
    matches!(
        kind,
        ProviderErrorKind::RateLimited
            | ProviderErrorKind::AnonymousUnavailable
            | ProviderErrorKind::QuotaExceeded
            | ProviderErrorKind::Authentication
            | ProviderErrorKind::Timeout
            | ProviderErrorKind::Transport
    )
}

/// Longest cooldown a provider may ask for via Retry-After.
const MAX_COOLDOWN_MS: f64 = 15.0 * 60.0 * 1000.0;
/// Overall query deadline: no new provider attempt starts after this much
/// elapsed time (the first attempt always runs).
const QUERY_DEADLINE_MS: f64 = 75_000.0;

/// How a query's first candidate was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Explicit provider id argument: that provider exactly, no fallback.
    Exact,
    /// Config/KV pin: a preference — tried first, then fallback (unless off).
    Pinned,
    /// No selection (or `"random"`): the built-in automatic chain.
    Auto,
}

#[derive(Clone)]
struct Cooldown {
    until: f64,
    error: WebSearchError,
}

/// Decides whether a provider id is withheld (the policy plugin's `websearch.transform`, which runs last).
pub type DenyFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// How a query may move between providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackPolicy {
    /// Fallback across providers on failure or empty results. On by default:
    /// web search works keyless with no setup, so one provider being limited,
    /// down, or empty for a query shape must not fail the search. Only an
    /// explicit `research.fallback.enabled = false` turns it off.
    pub enabled: bool,
    /// Actual provider attempts allowed for one logical query, including the
    /// first. `None` = one attempt per eligible provider.
    pub max_attempts: Option<u32>,
    /// Ordered fallback allowlist by provider id. When non-empty, only these
    /// providers may be tried after the first attempt (the pinned provider,
    /// or the head of the automatic chain) — no other visible provider is
    /// appended. This is also the only way a plugin/Console provider joins
    /// fallback. Empty = the built-in automatic chain.
    pub providers: Vec<String>,
}

impl Default for FallbackPolicy {
    fn default() -> Self {
        FallbackPolicy { enabled: true, max_attempts: None, providers: Vec::new() }
    }
}

/// Per-provider in-flight request limiter. Clones share the same permits, so one
/// handle can be given to every service in a process (a [`WebSearch::fork`] shares it).
#[derive(Clone, Default)]
pub struct ProviderConcurrency {
    inner: Arc<ProviderConcurrencyInner>,
}

#[derive(Default)]
struct ProviderConcurrencyInner {
    limit: Mutex<Option<usize>>,
    permits: Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
}

impl ProviderConcurrency {
    pub fn new(limit: usize) -> Self {
        let concurrency = Self::default();
        concurrency.set_limit(Some(limit));
        concurrency
    }

    /// `None` (or zero) disables the limit. Changing it starts a fresh permit set;
    /// requests already holding an old permit finish on it.
    pub fn set_limit(&self, limit: Option<usize>) {
        let limit = limit.filter(|limit| *limit > 0);
        let mut current = self.inner.limit.lock();
        if *current != limit {
            *current = limit;
            self.inner.permits.lock().clear();
        }
    }

    pub fn limit(&self) -> Option<usize> {
        *self.inner.limit.lock()
    }

    fn semaphore(&self, key: &str) -> Option<Arc<tokio::sync::Semaphore>> {
        let limit = self.limit()?;
        let mut permits = self.inner.permits.lock();
        Some(permits.entry(key.to_string()).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(limit))).clone())
    }

    /// Wait for a permit for `key`; `None` when no limit is configured.
    async fn acquire(&self, key: &str) -> Result<Option<tokio::sync::OwnedSemaphorePermit>, ProviderError> {
        let Some(semaphore) = self.semaphore(key) else { return Ok(None) };
        semaphore
            .acquire_owned()
            .await
            .map(Some)
            .map_err(|_| ProviderError::transport("web search concurrency limiter closed"))
    }
}

struct Data {
    /// Insertion-ordered (JS `Map` semantics: re-adding keeps the original position).
    providers: Vec<Arc<dyn SearchProvider>>,
    /// Selection from location config (`websearch`); wins over plugin/KV.
    config_selection: Option<Selection>,
    /// Selection from a plugin `websearch` transform (`default.set`); wins
    /// over KV, loses to config. Kept in its own slot so clearing one source
    /// never leaves (or clobbers) the other's stale selection.
    plugin_selection: Option<Selection>,
    /// Providers this denies are left out of every read, as if removed by the last transform.
    deny: Option<DenyFn>,
}

impl Data {
    fn visible(&self) -> impl Iterator<Item = &Arc<dyn SearchProvider>> {
        self.providers.iter().filter(|p| self.deny.as_ref().is_none_or(|deny| !deny(&p.info().id)))
    }

    fn get(&self, id: &str) -> Option<Arc<dyn SearchProvider>> {
        self.visible().find(|p| p.info().id == id).cloned()
    }
}

/// Exact-query result cache: a repeated search in the same process returns
/// the stored response instead of spending another provider attempt. An entry
/// is only valid for the selection + fallback policy + actual candidate chain
/// (order, built-in/plugin executor, keyed/keyless) identity that produced
/// it, and a hit still passes research admission when a policy is active.
const CACHE_TTL_MS: f64 = 15.0 * 60.0 * 1000.0;
const CACHE_MAX: usize = 128;

struct CacheEntry {
    at: f64,
    identity: String,
    response: Response,
}

pub struct WebSearch {
    cache: Mutex<HashMap<String, CacheEntry>>,
    store: Arc<dyn WebSearchStore>,
    data: RwLock<Data>,
    cooldowns: Mutex<HashMap<String, Cooldown>>,
    user_agent: Arc<RwLock<String>>,
    clock: RwLock<Clock>,
    policy: RwLock<FallbackPolicy>,
    concurrency: RwLock<ProviderConcurrency>,
}

fn system_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

impl WebSearch {
    /// Service with the five built-in providers registered in upstream plugin order
    /// (exa, firecrawl, parallel, tavily, tinyfish).
    pub fn new(store: Arc<dyn WebSearchStore>, client: reqwest::Client) -> Self {
        let service = Self::empty(store.clone());
        let ua = service.user_agent.clone();
        service.add_provider(Arc::new(ExaProvider::new(client.clone(), store.clone())));
        service.add_provider(Arc::new(FirecrawlProvider::new(client.clone(), store.clone(), ua.clone())));
        service.add_provider(Arc::new(ParallelProvider::new(client.clone(), store.clone(), ua.clone())));
        service.add_provider(Arc::new(TavilyProvider::new(client.clone(), store.clone(), ua.clone())));
        service.add_provider(Arc::new(TinyFishProvider::new(client, store, ua)));
        service
    }

    /// Service without any providers.
    pub fn empty(store: Arc<dyn WebSearchStore>) -> Self {
        WebSearch {
            cache: Mutex::new(HashMap::new()),
            store,
            data: RwLock::new(Data { providers: Vec::new(), config_selection: None, plugin_selection: None, deny: None }),
            cooldowns: Mutex::new(HashMap::new()),
            user_agent: Arc::new(RwLock::new(DEFAULT_USER_AGENT.to_string())),
            clock: RwLock::new(Arc::new(system_now)),
            policy: RwLock::new(FallbackPolicy::default()),
            concurrency: RwLock::new(ProviderConcurrency::default()),
        }
    }

    /// `App.useragent(app)` sent by Firecrawl, Parallel, Tavily and TinyFish.
    pub fn set_user_agent(&self, user_agent: impl Into<String>) {
        *self.user_agent.write() = user_agent.into();
    }

    pub fn user_agent_handle(&self) -> Arc<RwLock<String>> {
        self.user_agent.clone()
    }

    /// Replace the millisecond clock (tests).
    pub fn set_clock(&self, clock: impl Fn() -> f64 + Send + Sync + 'static) {
        *self.clock.write() = Arc::new(clock);
    }

    fn now(&self) -> f64 {
        let clock = self.clock.read().clone();
        clock()
    }

    /// `editor.add`: a provider with an existing id replaces it in place.
    pub fn add_provider(&self, provider: Arc<dyn SearchProvider>) {
        let id = provider.info().id;
        let mut data = self.data.write();
        if let Some(slot) = data.providers.iter_mut().find(|p| p.info().id == id) {
            *slot = provider;
        } else {
            data.providers.push(provider);
        }
    }

    /// The registered providers in registration order (without the ones [`WebSearch::set_deny`] withholds).
    pub fn provider_list(&self) -> Vec<Arc<dyn SearchProvider>> {
        self.data.read().visible().cloned().collect()
    }

    /// Withhold the providers `deny` returns true for from every read (`None` withholds nothing). The decision is
    /// made at each read, so a changed policy or account applies without rebuilding the registry.
    pub fn set_deny(&self, deny: Option<DenyFn>) {
        self.data.write().deny = deny;
    }

    /// Replace every provider (a rebuilt registry: built-ins → plugin transforms).
    pub fn set_providers(&self, providers: Vec<Arc<dyn SearchProvider>>) {
        self.data.write().providers = providers;
    }

    /// A new service over the same store, user agent and clock with this one's providers: one
    /// location's registry (upstream `WebSearch` is a location node; its own providers, selection
    /// and cooldowns).
    pub fn fork(&self) -> WebSearch {
        WebSearch {
            cache: Mutex::new(HashMap::new()),
            store: self.store.clone(),
            data: RwLock::new(Data { providers: self.data.read().providers.clone(), config_selection: None, plugin_selection: None, deny: None }),
            cooldowns: Mutex::new(HashMap::new()),
            user_agent: self.user_agent.clone(),
            clock: RwLock::new(self.clock.read().clone()),
            policy: RwLock::new(self.policy.read().clone()),
            concurrency: RwLock::new(self.concurrency.read().clone()),
        }
    }

    /// Replace the cross-provider fallback policy for this service (on by default).
    pub fn set_fallback_policy(&self, policy: FallbackPolicy) {
        *self.policy.write() = policy;
    }

    pub fn fallback_policy(&self) -> FallbackPolicy {
        self.policy.read().clone()
    }

    /// Replace the shared provider concurrency limiter. Its clones share permits.
    pub fn set_concurrency(&self, concurrency: ProviderConcurrency) {
        *self.concurrency.write() = concurrency;
    }

    /// The service's concurrency handle; mutating a clone mutates this service's limiter.
    pub fn concurrency(&self) -> ProviderConcurrency {
        self.concurrency.read().clone()
    }

    /// Convenience for [`ProviderConcurrency::set_limit`] on the shared handle.
    pub fn set_concurrency_limit(&self, limit: Option<usize>) {
        self.concurrency.read().set_limit(limit);
    }

    pub fn remove_provider(&self, id: &str) {
        self.data.write().providers.retain(|p| p.info().id != id);
    }

    /// The location config's `websearch` selection. Writers must call this on
    /// every (re)configuration, including with `None` when the config pin was
    /// removed, so a stale pin/disabled never survives its config. Overrides
    /// the plugin selection and KV.
    pub fn set_config_selection(&self, selection: Option<Selection>) {
        self.data.write().config_selection = selection;
    }

    /// A plugin `websearch` transform's `default.set` selection. Writers must
    /// call this on every registry rebuild, including with `None` when the
    /// transform no longer sets one. Overrides KV; config still wins.
    pub fn set_plugin_selection(&self, selection: Option<Selection>) {
        self.data.write().plugin_selection = selection;
    }

    /// Providers sorted by display name (`localeCompare`).
    pub async fn providers(&self) -> Vec<ProviderInfo> {
        let mut list: Vec<ProviderInfo> = self.data.read().visible().map(|p| p.info()).collect();
        list.sort_by(|a, b| locale_compare(&a.name, &b.name));
        list
    }

    async fn selection(&self) -> Option<Selection> {
        // Config selection wins over plugin/KV outright, even when its pin
        // is not visible: an invisible pin is an error, never a silent
        // fallthrough to a plugin/KV selection (or to automatic). The plugin
        // selection likewise wins over KV.
        {
            let data = self.data.read();
            if let Some(selection) = data.config_selection.clone().or_else(|| data.plugin_selection.clone()) {
                return Some(selection);
            }
        }
        let stored = self.store.kv_get(PROVIDER_KEY).await;
        let decoded = stored.as_ref().and_then(Selection::from_json);
        if stored.is_some() && decoded.is_none() {
            self.store.kv_remove(PROVIDER_KEY).await;
        }
        decoded
    }

    /// The automatic chain: the five built-in providers only. Keyed built-ins
    /// first (registration order; a blank/whitespace key is unkeyed), then the
    /// unkeyed built-ins in [`KEYLESS_ORDER`]. Plugin/Console providers never
    /// join automatically — they are privacy boundaries, reachable only via
    /// an explicit pin/id or the fallback allowlist.
    async fn auto_chain(&self) -> Vec<Arc<dyn SearchProvider>> {
        let mut keyed = Vec::new();
        let mut unkeyed = Vec::new();
        for provider in self.provider_list() {
            let id = provider.info().id;
            // Built-in executor AND built-in id: a plugin executor under a
            // built-in id never joins automatic search.
            if !provider.is_builtin() || !KEYLESS_ORDER.contains(&id.as_str()) {
                continue;
            }
            if self.store.api_key(&id).await.is_some_and(|key| !key.trim().is_empty()) {
                keyed.push(provider);
            } else {
                unkeyed.push(provider);
            }
        }
        let mut chain = keyed;
        for id in KEYLESS_ORDER {
            if let Some(position) = unkeyed.iter().position(|p| p.info().id == id) {
                chain.push(unkeyed.remove(position));
            }
        }
        chain
    }

    /// The ordered candidates for one query plus how the first candidate was
    /// chosen. A non-empty `policy.providers` is an allowlist after the first
    /// attempt: nothing else is appended. With an empty allowlist, fallback
    /// continues over the built-in automatic chain.
    async fn candidate_chain(
        &self,
        mode: Mode,
        initial: Option<Arc<dyn SearchProvider>>,
        policy: &FallbackPolicy,
    ) -> Vec<Arc<dyn SearchProvider>> {
        fn push_unique(chain: &mut Vec<Arc<dyn SearchProvider>>, provider: Arc<dyn SearchProvider>) {
            if !chain.iter().any(|p| p.info().id == provider.info().id) {
                chain.push(provider);
            }
        }
        let mut chain = Vec::new();
        match initial {
            Some(provider) => push_unique(&mut chain, provider),
            None => {
                if let Some(head) = self.auto_chain().await.first() {
                    push_unique(&mut chain, head.clone());
                }
            }
        }
        if mode == Mode::Exact || !policy.enabled {
            // Exact provider id never falls back. With fallback explicitly
            // off, an auto query still needs the chain to report a cooling
            // head, but the loop never moves past the first candidate.
            if mode == Mode::Auto && !policy.enabled {
                for provider in self.auto_chain().await {
                    push_unique(&mut chain, provider);
                }
            }
            return chain;
        }
        if !policy.providers.is_empty() {
            for id in &policy.providers {
                if let Some(provider) = self.data.read().get(id) {
                    push_unique(&mut chain, provider);
                }
            }
            return chain;
        }
        for provider in self.auto_chain().await {
            push_unique(&mut chain, provider);
        }
        chain
    }

    /// `WebSearch.default()`: the pinned provider, or the head of the
    /// automatic chain when nothing (or `"random"`) is selected. An invisible
    /// pin is `ProviderNotFound`, never a silent automatic substitute. `None`
    /// only when no built-in provider is visible for automatic search.
    pub async fn default_provider(&self) -> Result<Option<ProviderInfo>, WebSearchError> {
        match self.selection().await {
            Some(Selection::Disabled) => Err(WebSearchError::Disabled),
            Some(Selection::Provider(id)) => {
                let pinned = self.data.read().get(&id);
                match pinned {
                    Some(provider) => Ok(Some(provider.info())),
                    None => Err(WebSearchError::ProviderNotFound(id)),
                }
            }
            Some(Selection::Random) | None => Ok(self.auto_chain().await.first().map(|p| p.info())),
        }
    }

    /// Persist the selection in KV.
    pub async fn select(&self, selection: Selection) {
        self.store.kv_set(PROVIDER_KEY, selection.to_json()).await;
    }

    /// Kept for API compatibility: selection is deterministic now, so there
    /// is no per-session affinity to drop.
    pub fn forget_session(&self, _session_id: &str) {}

    /// `WebSearch.query`. `on_provider` is called before each provider attempt.
    pub async fn query(
        &self,
        query: &str,
        provider_id: Option<&str>,
        session_id: Option<&str>,
        on_provider: &(dyn Fn(&ProviderInfo) + Send + Sync),
    ) -> Result<Response, WebSearchError> {
        self.query_with_attempts(query, provider_id, session_id, on_provider, None).await
    }

    /// Additive entrypoint: `attempts` admits every actual provider request
    /// (fallbacks included) and the returned permit is held across it. Core scopes
    /// admission to one logical human turn; `query` passes `None`.
    ///
    /// With no explicit provider and no selection (or `"random"`) the query is
    /// automatic over the built-in [`WebSearch::auto_chain`]; a pinned provider
    /// is a preference tried first; an explicit provider id is exact and never
    /// falls back. Failures and empty results fall back to the next candidate
    /// unless fallback was explicitly disabled, no new attempt starts after
    /// the overall deadline, and `ProviderRequired` only means no eligible
    /// provider is visible at all.
    pub async fn query_with_attempts(
        &self,
        query: &str,
        provider_id: Option<&str>,
        _session_id: Option<&str>,
        on_provider: &(dyn Fn(&ProviderInfo) + Send + Sync),
        attempts: Option<Arc<dyn AttemptAdmission>>,
    ) -> Result<Response, WebSearchError> {
        let started = self.now();
        // Disabled blocks every route, including an explicit provider id.
        let selection = self.selection().await;
        if selection == Some(Selection::Disabled) {
            return Err(WebSearchError::Disabled);
        }
        let (mode, initial, identity) = match provider_id {
            Some(id) => {
                let provider =
                    self.data.read().get(id).ok_or_else(|| WebSearchError::ProviderNotFound(id.to_string()))?;
                (Mode::Exact, Some(provider), format!("exact:{id}"))
            }
            None => match selection {
                Some(Selection::Provider(id)) => {
                    let pinned = self.data.read().get(&id);
                    match pinned {
                        Some(provider) => (Mode::Pinned, Some(provider), format!("pin:{id}")),
                        // Missing/invisible pin: an error, never silent auto.
                        None => return Err(WebSearchError::ProviderNotFound(id)),
                    }
                }
                Some(Selection::Random) | None => (Mode::Auto, None, "auto".to_string()),
                Some(Selection::Disabled) => unreachable!("handled above"),
            },
        };
        let policy = self.policy.read().clone();
        let chain = self.candidate_chain(mode, initial, &policy).await;
        let Some(head) = chain.first() else {
            return Err(WebSearchError::ProviderRequired);
        };
        let initial_id = head.info().id;
        // Bind the cache to the actual candidate chain, not just the
        // selection/policy labels: adding/removing an API key (keyed-first
        // order), a provider becoming visible/denied, or an executor swap
        // under the same id must not serve answers produced by a different
        // chain. Key presence only — never the key itself.
        let mut chain_identity = String::new();
        for provider in &chain {
            let id = provider.info().id;
            let keyed = provider.is_builtin()
                && self.store.api_key(&id).await.is_some_and(|key| !key.trim().is_empty());
            chain_identity.push_str(&format!(
                "{id}:{}/{};",
                if provider.is_builtin() { "builtin" } else { "plugin" },
                if keyed { "keyed" } else { "keyless" }
            ));
        }
        let cache_identity = format!(
            "{identity}|fallback={}|providers={}|max={:?}|chain={chain_identity}",
            policy.enabled,
            policy.providers.join(","),
            policy.max_attempts
        );
        let cache_key = query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if mode != Mode::Exact {
            let cached = {
                let now = self.now();
                let mut cache = self.cache.lock();
                cache.retain(|_, entry| now - entry.at < CACHE_TTL_MS);
                cache
                    .get(&cache_key)
                    .filter(|entry| {
                        entry.identity == cache_identity
                            && chain.iter().any(|p| p.info().id == entry.response.provider_id)
                    })
                    .map(|entry| entry.response.clone())
            };
            if let Some(cached) = cached {
                // A cache hit still passes research admission when a policy
                // is active: cached results must not bypass the turn budget.
                if let Some(admission) = attempts.as_ref() {
                    let info = chain
                        .iter()
                        .find(|p| p.info().id == cached.provider_id)
                        .map(|p| p.info())
                        .unwrap_or(ProviderInfo { id: cached.provider_id.clone(), name: cached.provider_id.clone() });
                    let context = AttemptContext {
                        provider_id: info.id.clone(),
                        provider_name: info.name,
                        attempt: 1,
                        fallback: false,
                        previous: None,
                    };
                    if let AttemptDecision::Deny { reason } = admission.admit(context).await {
                        return Err(WebSearchError::Request {
                            provider_id: info.id,
                            error: ProviderError::with_kind(ProviderErrorKind::Admission, reason),
                        });
                    }
                }
                return Ok(cached);
            }
        }
        let concurrency = self.concurrency.read().clone();
        let mut attempt_count: u32 = 0;
        let mut previous: Option<ProviderErrorKind> = None;
        let mut last_failure: Option<WebSearchError> = None;
        let mut last_empty: Option<Response> = None;
        let mut first_cooldown: Option<WebSearchError> = None;
        for provider in chain {
            // Overall deadline: never start a new attempt after it; the
            // first attempt always runs.
            if attempt_count > 0 && self.now() - started >= QUERY_DEADLINE_MS {
                break;
            }
            let info = provider.info();
            let cooldown = {
                let now = self.now();
                let mut cooldowns = self.cooldowns.lock();
                cooldowns.retain(|_, cooldown| cooldown.until > now);
                cooldowns.get(&info.id).cloned()
            };
            if let Some(cooldown) = cooldown {
                // Exact, and pinned with fallback explicitly off, attempt
                // despite cooldown: there is nowhere else to go, and a stale
                // error must not mask a fixed key/config.
                let attempt_despite = mode == Mode::Exact || (mode == Mode::Pinned && !policy.enabled);
                if !attempt_despite {
                    if !policy.enabled {
                        // Auto with fallback off: do not move past the
                        // cooling head.
                        return Err(cooldown.error);
                    }
                    if first_cooldown.is_none() {
                        first_cooldown = Some(cooldown.error);
                    }
                    continue;
                }
            }
            attempt_count += 1;
            // The transport permit bounds in-flight requests per provider; admission
            // bounds actual attempts per turn. Both are held across the request.
            let _permit = match concurrency.acquire(&info.id).await {
                Ok(permit) => permit,
                Err(error) => return Err(WebSearchError::Request { provider_id: info.id.clone(), error }),
            };
            let _admission = match attempts.as_ref() {
                Some(admission) => {
                    let context = AttemptContext {
                        provider_id: info.id.clone(),
                        provider_name: info.name.clone(),
                        attempt: attempt_count,
                        fallback: info.id != initial_id,
                        previous: previous.map(|kind| kind.as_str().to_string()),
                    };
                    match admission.admit(context).await {
                        AttemptDecision::Allow(permit) => Some(permit),
                        AttemptDecision::Deny { reason } => {
                            return Err(WebSearchError::Request {
                                provider_id: info.id.clone(),
                                error: ProviderError::with_kind(ProviderErrorKind::Admission, reason),
                            });
                        }
                    }
                }
                None => None,
            };
            on_provider(&info);
            match provider.execute(query).await {
                Ok(results) if !results.is_empty() => {
                    let response = Response { provider_id: info.id.clone(), results };
                    // Only selection-driven responses seed the cache:
                    // explicit-provider calls never read or write it.
                    if mode != Mode::Exact {
                        let mut cache = self.cache.lock();
                        if cache.len() >= CACHE_MAX && !cache.contains_key(&cache_key) {
                            cache.clear();
                        }
                        cache.insert(
                            cache_key.clone(),
                            CacheEntry { at: self.now(), identity: cache_identity.clone(), response: response.clone() },
                        );
                    }
                    return Ok(response);
                }
                Ok(_) => {
                    // Empty is provider-specific (operators, indexes): in
                    // fallback mode try the next eligible provider. If every
                    // candidate is empty, the empty success is returned.
                    let empty = Response { provider_id: info.id.clone(), results: Vec::new() };
                    if mode == Mode::Exact
                        || !policy.enabled
                        || policy.max_attempts.is_some_and(|max| attempt_count >= max.max(1))
                    {
                        return Ok(empty);
                    }
                    last_empty = Some(empty);
                }
                Err(cause) => {
                    previous = Some(cause.kind());
                    if cools_down(cause.kind()) {
                        let now = self.now();
                        let cooldown = Cooldown {
                            until: now + cooldown_millis(cause.retry_after.as_deref(), now),
                            error: WebSearchError::Request { provider_id: info.id.clone(), error: cause.clone() },
                        };
                        self.cooldowns.lock().insert(info.id.clone(), cooldown);
                    }
                    // Admission is a local budget decision, not a provider
                    // outage: never fall back past it.
                    let admission = cause.kind() == ProviderErrorKind::Admission;
                    let failure = WebSearchError::Request { provider_id: info.id.clone(), error: cause };
                    if admission || mode == Mode::Exact || !policy.enabled {
                        return Err(failure);
                    }
                    if policy.max_attempts.is_some_and(|max| attempt_count >= max.max(1)) {
                        return Err(failure);
                    }
                    last_failure = Some(failure);
                }
            }
        }
        // A genuine empty answer beats later failures: search ran and found
        // nothing, which is more truthful than an outage error.
        if let Some(empty) = last_empty {
            return Ok(empty);
        }
        Err(last_failure.or(first_cooldown).unwrap_or(WebSearchError::ProviderRequired))
    }
}

/// `cooldownMillis(retry-after, now)`, capped at [`MAX_COOLDOWN_MS`] so a
/// provider cannot park itself (or be parked) for hours via Retry-After.
pub fn cooldown_millis(value: Option<&str>, now: f64) -> f64 {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return 60_000.0;
    };
    let millis = if let Some(seconds) = js_number(value)
        && seconds.is_finite()
    {
        if seconds >= 0.0 { seconds * 1000.0 } else { 60_000.0 }
    } else {
        match js_date_parse(value) {
            Some(date) => (date as f64 - now).max(0.0),
            None => 60_000.0,
        }
    };
    millis.min(MAX_COOLDOWN_MS)
}

/// JavaScript `Number(string)` for non-empty input (NaN → None).
fn js_number(value: &str) -> Option<f64> {
    let trimmed = value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            return u128::from_str_radix(digits, radix).ok().map(|v| v as f64);
        }
    }
    match trimmed {
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let valid = trimmed.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if !valid {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

/// Approximation of JavaScript `Date.parse` for the formats providers emit:
/// ISO 8601 (date-only and offset forms as UTC, offset-less date-times as local time),
/// RFC 2822 / HTTP dates and a few long-form dates.
pub fn js_date_parse(value: &str) -> Option<i64> {
    use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
    let value = value.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt.timestamp_millis());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%dT%H:%M%:z", "%Y-%m-%dT%H:%M:%S%.fZ", "%Y-%m-%dT%H:%MZ"] {
        if let Ok(dt) = DateTime::parse_from_str(value, format) {
            return Some(dt.timestamp_millis());
        }
        if format.ends_with('Z')
            && let Ok(naive) = NaiveDateTime::parse_from_str(value, format)
        {
            return Some(Utc.from_utc_datetime(&naive).timestamp_millis());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?).timestamp_millis());
    }
    if value.len() == 7
        && let Ok(date) = NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d")
    {
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?).timestamp_millis());
    }
    if value.len() == 4
        && value.chars().all(|c| c.is_ascii_digit())
        && let Ok(date) = NaiveDate::parse_from_str(&format!("{value}-01-01"), "%Y-%m-%d")
    {
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?).timestamp_millis());
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(value) {
        return Some(dt.timestamp_millis());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(value, format) {
            return Local.from_local_datetime(&naive).earliest().map(|d| d.timestamp_millis());
        }
    }
    for format in ["%B %d, %Y", "%b %d, %Y", "%d %B %Y", "%d %b %Y", "%Y/%m/%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(value, format) {
            return Local.from_local_datetime(&date.and_hms_opt(0, 0, 0)?).earliest().map(|d| d.timestamp_millis());
        }
    }
    None
}

/// Rough ICU root-collation stand-in for `String.prototype.localeCompare`:
/// case-insensitive first, lowercase before uppercase on ties.
pub fn locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    let fold = |s: &str| s.to_lowercase();
    fold(a).cmp(&fold(b)).then_with(|| {
        let swap = |s: &str| {
            s.chars()
                .map(|c| if c.is_uppercase() { c.to_lowercase().next().unwrap_or(c) } else { c.to_uppercase().next().unwrap_or(c) })
                .collect::<String>()
        };
        swap(a).cmp(&swap(b))
    })
}

#[cfg(test)]
mod tests;
