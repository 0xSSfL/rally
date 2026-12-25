use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ANONYMOUS_REFUSAL: &str =
    include_str!("../../tests/fixtures/search-provider/mcp-anonymous-refusal.sse");
/// The same captured payload as the SSE fixture, without the `event`/`data` framing.
const ANONYMOUS_REFUSAL_JSON: &str =
    include_str!("../../tests/fixtures/search-provider/mcp-anonymous-refusal.json");

// ---------- fakes ----------

#[derive(Default)]
struct FakeStore {
    kv: Mutex<HashMap<String, Value>>,
    keys: Mutex<HashMap<String, String>>,
}

#[async_trait]
impl WebSearchStore for FakeStore {
    async fn kv_get(&self, key: &str) -> Option<Value> {
        self.kv.lock().get(key).cloned()
    }
    async fn kv_set(&self, key: &str, value: Value) {
        self.kv.lock().insert(key.into(), value);
    }
    async fn kv_remove(&self, key: &str) {
        self.kv.lock().remove(key);
    }
    async fn api_key(&self, integration_id: &str) -> Option<String> {
        self.keys.lock().get(integration_id).cloned()
    }
}

struct Fake {
    id: String,
    name: String,
    calls: Mutex<Vec<String>>,
    failure: Mutex<Option<ProviderError>>,
    empty: bool,
    /// Built-in executor (default: the id is one of the five built-ins).
    /// Set false to model a plugin executor under a built-in id.
    builtin: bool,
    /// Advance this clock by N ms on execute (deadline tests).
    advance: Option<(Arc<Mutex<f64>>, f64)>,
}

impl Fake {
    fn new(id: &str) -> Arc<Fake> {
        Arc::new(Fake {
            id: id.into(),
            name: id.to_uppercase(),
            calls: Mutex::new(vec![]),
            failure: Mutex::new(None),
            empty: false,
            builtin: KEYLESS_ORDER.contains(&id),
            advance: None,
        })
    }
    fn fail(&self, error: Option<ProviderError>) {
        *self.failure.lock() = error;
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().clone()
    }
}

#[async_trait]
impl SearchProvider for Fake {
    fn info(&self) -> ProviderInfo {
        ProviderInfo { id: self.id.clone(), name: self.name.clone() }
    }
    fn is_builtin(&self) -> bool {
        self.builtin
    }
    async fn execute(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
        self.calls.lock().push(query.into());
        if let Some((clock, ms)) = &self.advance {
            *clock.lock() += ms;
        }
        if let Some(error) = self.failure.lock().clone() {
            return Err(error);
        }
        if self.empty {
            return Ok(vec![]);
        }
        Ok(vec![SearchResult {
            url: format!("https://{}.example.com", self.id),
            title: Some(query.into()),
            content: Some(format!("{}: {query}", self.id)),
            published: None,
        }])
    }
}

fn http_error(status: u16, retry_after: Option<&str>) -> ProviderError {
    ProviderError::status(status, "POST", "https://example.com", retry_after.map(str::to_string))
}

fn limited() -> ProviderError {
    http_error(429, None)
}

struct Harness {
    service: WebSearch,
    store: Arc<FakeStore>,
    clock: Arc<Mutex<f64>>,
}

impl Harness {
    fn new() -> Self {
        let store = Arc::new(FakeStore::default());
        let service = WebSearch::empty(store.clone());
        let clock = Arc::new(Mutex::new(0.0));
        let c = clock.clone();
        service.set_clock(move || *c.lock());
        Harness { service, store, clock }
    }
    fn register(&self, id: &str) -> Arc<Fake> {
        let fake = Fake::new(id);
        self.service.add_provider(fake.clone());
        fake
    }
    fn set_key(&self, id: &str) {
        self.store.keys.lock().insert(id.into(), "test-key".into());
    }
    /// A plugin executor registered under `id` (possibly a built-in id).
    fn register_plugin(&self, id: &str) -> Arc<Fake> {
        let mut fake = take(Fake::new(id));
        fake.builtin = false;
        let fake = Arc::new(fake);
        self.service.add_provider(fake.clone());
        fake
    }
    fn register_empty(&self, id: &str) -> Arc<Fake> {
        let mut fake = take(Fake::new(id));
        fake.empty = true;
        let fake = Arc::new(fake);
        self.service.add_provider(fake.clone());
        fake
    }
    fn advance(&self, ms: f64) {
        *self.clock.lock() += ms;
    }
    async fn q(&self, query: &str) -> Result<Response, WebSearchError> {
        self.service.query(query, None, None, &|_| {}).await
    }
    async fn qs(&self, query: &str, session: &str) -> Result<Response, WebSearchError> {
        self.service.query(query, None, Some(session), &|_| {}).await
    }
    async fn id(&self, query: &str) -> String {
        self.q(query).await.unwrap().provider_id
    }
}

fn request_provider(error: &WebSearchError) -> &str {
    match error {
        WebSearchError::Request { provider_id, .. } => provider_id,
        other => panic!("expected request error, got {other:?}"),
    }
}

// ---------- service ----------

#[tokio::test]
async fn requires_a_provider_without_registrations() {
    let h = Harness::new();
    assert!(h.service.providers().await.is_empty());
    assert_eq!(h.q("unconfigured").await.unwrap_err(), WebSearchError::ProviderRequired);
}

#[tokio::test]
async fn executes_an_explicit_provider_without_changing_the_default() {
    let h = Harness::new();
    h.register("exa");
    let parallel = h.register("parallel");
    let response = h.service.query("effect", Some("parallel"), None, &|_| {}).await.unwrap();
    assert_eq!(
        response,
        Response {
            provider_id: "parallel".into(),
            results: vec![SearchResult {
                url: "https://parallel.example.com".into(),
                title: Some("effect".into()),
                content: Some("parallel: effect".into()),
                published: None,
            }],
        }
    );
    // No selection is automatic, not an error: keyless order tries Parallel first.
    assert_eq!(h.id("default").await, "parallel");
    assert_eq!(parallel.calls(), vec!["effect", "default"]);
    assert_eq!(
        h.service.query("x", Some("missing"), None, &|_| {}).await.unwrap_err(),
        WebSearchError::ProviderNotFound("missing".into())
    );
}

#[tokio::test]
async fn uses_the_configured_default() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    assert_eq!(h.id("layers").await, "parallel", "unconfigured is automatic");
    h.service.set_config_selection(Some(Selection::Provider("parallel".into())));
    assert_eq!(h.id("configured").await, "parallel");
    h.service.set_config_selection(Some(Selection::Provider("exa".into())));
    assert_eq!(h.service.default_provider().await.unwrap().unwrap().id, "exa");
}

#[tokio::test]
async fn persists_the_selected_provider_in_kv() {
    let h = Harness::new();
    h.register("parallel");
    h.service.select(Selection::Provider("parallel".into())).await;
    assert_eq!(h.store.kv.lock().get(PROVIDER_KEY), Some(&json_str("parallel")));
    assert_eq!(h.id("remembered").await, "parallel");
}

fn json_str(s: &str) -> Value {
    Value::String(s.into())
}

#[tokio::test]
async fn keeps_config_above_the_persisted_selection() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.service.select(Selection::Provider("parallel".into())).await;
    h.service.set_config_selection(Some(Selection::Provider("exa".into())));
    assert_eq!(h.id("configured").await, "exa");
}

#[tokio::test]
async fn removes_invalid_persisted_selection() {
    let h = Harness::new();
    h.register("exa");
    h.store.kv.lock().insert(PROVIDER_KEY.into(), Value::Bool(true));
    assert_eq!(h.id("x").await, "exa", "invalid persisted selection falls back to automatic");
    assert!(h.store.kv.lock().get(PROVIDER_KEY).is_none());
    h.store.kv.lock().insert(PROVIDER_KEY.into(), Value::Bool(false));
    assert_eq!(h.q("x").await.unwrap_err(), WebSearchError::Disabled);
    assert_eq!(h.store.kv.lock().get(PROVIDER_KEY), Some(&Value::Bool(false)));
}

#[tokio::test]
async fn random_selection_is_the_deterministic_auto_chain() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.service.set_config_selection(Some(Selection::Random));
    // "random" is a compatibility alias for automatic: keyless order, every time.
    assert_eq!(h.id("first").await, "parallel");
    assert_eq!(h.service.default_provider().await.unwrap().unwrap().id, "parallel");
    let queries: Vec<String> = (0..10).map(|i| format!("next {i}")).collect();
    let results = futures::future::join_all(queries.iter().map(|q| h.q(q))).await;
    assert!(results.into_iter().all(|r| r.unwrap().provider_id == "parallel"));
}

#[tokio::test]
async fn preserves_persisted_random_selection() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.store.kv.lock().insert(PROVIDER_KEY.into(), json_str("random"));
    let first = h.id("legacy").await;
    assert_eq!(h.id("sticky").await, first);
    h.service.select(Selection::Random).await;
    assert_eq!(h.store.kv.lock().get(PROVIDER_KEY), Some(&json_str("random")));
    assert_eq!(h.id("canonical").await, first);
}

#[tokio::test]
async fn fails_over_on_rate_limits_and_skips_the_cooling_provider() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    // No selection: automatic chain is Parallel, then Exa.
    assert_eq!(h.id("first").await, "parallel");
    parallel.fail(Some(limited()));
    let progress = Mutex::new(Vec::<String>::new());
    let response = h.service.query("retry", None, None, &|p| progress.lock().push(p.id.clone())).await.unwrap();
    assert_eq!(response.provider_id, "exa");
    assert_eq!(*progress.lock(), vec!["parallel".to_string(), "exa".to_string()]);

    parallel.fail(None);
    h.advance(59_000.0);
    assert_eq!(h.id("cooling").await, "exa", "cooling provider is skipped on the next query");
    assert_eq!(parallel.calls().len(), 2);
    assert_eq!(exa.calls().len(), 2);
    h.advance(1_000.0);
    assert_eq!(h.id("recovered").await, "parallel", "after cooldown the chain head is tried again");
}

#[tokio::test]
async fn fails_promptly_when_all_providers_are_cooling_down() {
    let h = Harness::new();
    let providers = [h.register("exa"), h.register("parallel"), h.register("tavily")];
    h.service.select(Selection::Random).await;
    for p in &providers {
        p.fail(Some(limited()));
    }
    assert!(matches!(h.q("limited").await, Err(WebSearchError::Request { .. })));
    assert_eq!(providers.iter().map(|p| p.calls().len()).collect::<Vec<_>>(), vec![1, 1, 1]);
    assert!(h.service.default_provider().await.unwrap().is_some());
    assert!(matches!(h.q("still limited").await, Err(WebSearchError::Request { .. })));
    assert_eq!(providers.iter().map(|p| p.calls().len()).collect::<Vec<_>>(), vec![1, 1, 1]);
}

#[tokio::test]
async fn tries_each_provider_once_even_with_zero_cooldown() {
    let h = Harness::new();
    let providers = [h.register("exa"), h.register("parallel")];
    h.service.select(Selection::Random).await;
    for p in &providers {
        p.fail(Some(http_error(429, Some("0"))));
    }
    assert!(matches!(h.q("limited").await, Err(WebSearchError::Request { .. })));
    assert_eq!(providers.iter().map(|p| p.calls().len()).collect::<Vec<_>>(), vec![1, 1]);
}

#[tokio::test]
async fn respects_retry_after_and_recovers_after_cooldown() {
    for (header, millis) in [
        (Some("120"), 120_000.0),
        (Some("Thu, 01 Jan 1970 00:02:00 GMT"), 120_000.0),
        (None, 60_000.0),
        (Some("invalid"), 60_000.0),
        (Some(""), 60_000.0),
        (Some("-1"), 60_000.0),
    ] {
        let h = Harness::new();
        let provider = h.register("exa");
        h.service.select(Selection::Random).await;
        provider.fail(Some(http_error(429, header)));
        assert!(matches!(h.q("limited").await, Err(WebSearchError::Request { .. })), "{header:?}");
        provider.fail(None);
        h.advance(millis - 1.0);
        assert!(matches!(h.q("early").await, Err(WebSearchError::Request { .. })), "{header:?}");
        assert_eq!(provider.calls().len(), 1, "{header:?}");
        h.advance(1.0);
        assert_eq!(h.id("recovered").await, "exa", "{header:?}");
        assert_eq!(provider.calls().len(), 2);
    }
}

#[tokio::test]
async fn rotates_on_other_failures_and_only_some_kinds_cool_down() {
    // Protocol/unknown/decode failures fall back but do not cool the
    // provider down: the next query tries the chain head again.
    for cause in [http_error(500, None), ProviderError::new("boom"), ProviderError::decode("bad payload")] {
        let h = Harness::new();
        let exa = h.register("exa");
        let parallel = h.register("parallel");
        parallel.fail(Some(cause));
        assert_eq!(h.id("failure").await, "exa");
        parallel.fail(None);
        assert_eq!(h.id("again").await, "parallel", "no cooldown for this kind");
        assert_eq!(exa.calls().len(), 1);
    }
}

#[tokio::test]
async fn does_not_fail_over_when_fallback_is_explicitly_disabled() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    exa.fail(Some(limited()));
    h.service.select(Selection::Provider("exa".into())).await;
    assert_eq!(request_provider(&h.q("fixed").await.unwrap_err()), "exa");
    let error = h.service.query("explicit", Some("exa"), Some("ses_a"), &|_| {}).await.unwrap_err();
    assert_eq!(request_provider(&error), "exa");
    assert!(parallel.calls().is_empty());

    // Automatic selection with fallback off also stops after the first failure.
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    parallel.fail(Some(ProviderError::with_kind(ProviderErrorKind::Timeout, "timed out")));
    assert_eq!(request_provider(&h.q("auto").await.unwrap_err()), "parallel");
    assert!(exa.calls().is_empty());
}

#[tokio::test]
async fn auto_chain_follows_registrations() {
    let h = Harness::new();
    h.register("exa");
    assert_eq!(h.id("first").await, "exa");
    h.register("parallel");
    assert_eq!(h.id("new head").await, "parallel", "keyless order puts Parallel ahead of Exa");
    h.service.remove_provider("parallel");
    assert_eq!(h.id("removed").await, "exa");
}

#[tokio::test]
async fn uses_updated_registrations_for_the_sticky_provider() {
    let h = Harness::new();
    let exa = h.register("exa");
    h.service.select(Selection::Random).await;
    assert_eq!(h.q("original").await.unwrap().results.len(), 1);
    h.service.add_provider(Arc::new(Fake {
        id: "exa".into(),
        name: "Updated Exa".into(),
        calls: Mutex::new(vec![]),
        failure: Mutex::new(None),
        empty: true,
        builtin: true,
        advance: None,
    }));
    assert_eq!(
        h.service.default_provider().await.unwrap(),
        Some(ProviderInfo { id: "exa".into(), name: "Updated Exa".into() })
    );
    assert!(h.q("updated").await.unwrap().results.is_empty());
    h.service.add_provider(exa.clone());
    assert_eq!(h.q("restored").await.unwrap().results.len(), 1);
    assert_eq!(exa.calls(), vec!["original", "restored"]);
}

#[tokio::test]
async fn keeps_independent_session_affinities() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.register("tavily");
    h.service.select(Selection::Random).await;
    let first = futures::future::join_all((0..8).map(|_| h.qs("parallel", "ses_first"))).await;
    let second = futures::future::join_all((0..8).map(|_| h.qs("parallel", "ses_second"))).await;
    let ids = |group: Vec<Result<Response, WebSearchError>>| {
        group.into_iter().map(|r| r.unwrap().provider_id).collect::<HashSet<_>>()
    };
    let first = ids(first);
    let second = ids(second);
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_eq!(&h.qs("later", "ses_first").await.unwrap().provider_id, first.iter().next().unwrap());
    assert_eq!(&h.qs("later", "ses_second").await.unwrap().provider_id, second.iter().next().unwrap());
}

#[tokio::test]
async fn deterministic_chain_is_shared_across_sessions() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    assert_eq!(h.qs("first", "ses_first").await.unwrap().provider_id, "parallel");
    assert_eq!(h.qs("second", "ses_second").await.unwrap().provider_id, "parallel");
    parallel.fail(Some(limited()));
    assert_eq!(h.qs("switch", "ses_first").await.unwrap().provider_id, "exa");
    // The cooldown is service-wide: a peer session skips Parallel too.
    assert_eq!(h.qs("peer", "ses_second").await.unwrap().provider_id, "exa");
    assert_eq!(parallel.calls().len(), 3);
    parallel.fail(None);
    h.advance(60_000.0);
    assert_eq!(h.qs("recovered", "ses_second").await.unwrap().provider_id, "parallel");
    assert_eq!(exa.calls().len(), 2);
}

#[tokio::test]
async fn cooldown_is_shared_across_sessions() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    h.qs("first", "ses_first").await.unwrap();
    parallel.fail(Some(http_error(429, Some("120"))));
    assert_eq!(h.qs("switch", "ses_first").await.unwrap().provider_id, "exa");
    assert_eq!(h.qs("peer", "ses_second").await.unwrap().provider_id, "exa");
    assert_eq!(parallel.calls().len(), 2, "peer must not be sent back to the cooling provider");
    parallel.fail(None);
    h.advance(60_000.0);
    assert_eq!(h.qs("still cooling", "ses_second").await.unwrap().provider_id, "exa");
    h.advance(60_000.0);
    assert_eq!(h.qs("recovered", "ses_second").await.unwrap().provider_id, "parallel");
    assert_eq!(exa.calls().len(), 3);
}

#[tokio::test]
async fn pinned_falls_back_but_explicit_provider_id_is_exact() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    exa.fail(Some(limited()));
    h.service.select(Selection::Provider("exa".into())).await;
    assert_eq!(h.qs("fixed", "ses_first").await.unwrap().provider_id, "parallel");
    // Explicit provider id is exact: no fallback, and it attempts despite
    // the cooldown Exa just earned.
    let error = h.service.query("explicit", Some("exa"), Some("ses_first"), &|_| {}).await.unwrap_err();
    assert_eq!(request_provider(&error), "exa");
    assert_eq!(exa.calls().len(), 2);
    assert_eq!(parallel.calls().len(), 1);
    // Disabled blocks even an explicit provider id.
    h.service.set_config_selection(Some(Selection::Disabled));
    let error = h.service.query("blocked", Some("parallel"), None, &|_| {}).await.unwrap_err();
    assert_eq!(error, WebSearchError::Disabled);
    assert_eq!(parallel.calls().len(), 1);
}

#[tokio::test]
async fn forgets_session_affinity() {
    let h = Harness::new();
    h.register("exa");
    h.service.select(Selection::Random).await;
    h.qs("seed", "ses_first").await.unwrap();
    h.service.forget_session("ses_first");
    h.service.remove_provider("exa");
    h.register("parallel");
    assert_eq!(h.qs("new affinity", "ses_first").await.unwrap().provider_id, "parallel");
    h.register("exa");
    assert_eq!(h.qs("still new affinity", "ses_first").await.unwrap().provider_id, "parallel");
}

#[tokio::test]
async fn fails_when_disabled_and_missing_pin_is_an_error_not_auto() {
    let h = Harness::new();
    let exa = h.register("exa");
    h.service.set_config_selection(Some(Selection::Disabled));
    assert_eq!(h.q("disabled").await.unwrap_err(), WebSearchError::Disabled);
    assert_eq!(h.service.default_provider().await.unwrap_err(), WebSearchError::Disabled);
    // Config pin wins over KV even when invisible: no fallthrough to the KV
    // Disabled, and no silent automatic substitute.
    h.service.select(Selection::Disabled).await;
    h.service.set_config_selection(Some(Selection::Provider("missing".into())));
    assert_eq!(h.q("missing pin").await.unwrap_err(), WebSearchError::ProviderNotFound("missing".into()));
    assert_eq!(h.service.default_provider().await.unwrap_err(), WebSearchError::ProviderNotFound("missing".into()));
    assert!(exa.calls().is_empty());
    // A missing KV pin is likewise an error.
    h.service.set_config_selection(None);
    h.service.select(Selection::Provider("gone".into())).await;
    assert_eq!(h.q("missing kv pin").await.unwrap_err(), WebSearchError::ProviderNotFound("gone".into()));
    assert!(exa.calls().is_empty());
}

#[tokio::test]
async fn removes_provider_registrations_and_sorts_by_name() {
    let h = Harness::new();
    h.service.add_provider(Arc::new(Fake { name: "tinyFish".into(), ..take(Fake::new("b")) }));
    h.service.add_provider(Arc::new(Fake { name: "Exa".into(), ..take(Fake::new("a")) }));
    h.service.add_provider(Arc::new(Fake { name: "Tavily".into(), ..take(Fake::new("c")) }));
    let names: Vec<_> = h.service.providers().await.into_iter().map(|p| p.name).collect();
    assert_eq!(names, vec!["Exa", "Tavily", "tinyFish"]);
    h.service.remove_provider("a");
    assert_eq!(h.service.providers().await.len(), 2);
}

fn take(fake: Arc<Fake>) -> Fake {
    Arc::try_unwrap(fake).ok().unwrap()
}

#[test]
fn integrations_match_upstream() {
    let list = integrations();
    assert_eq!(list.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["exa", "firecrawl", "parallel", "tavily", "tinyfish"]);
    assert_eq!(list[1].name, "Firecrawl");
    assert_eq!(
        list[1].methods,
        vec![IntegrationMethod::Key, IntegrationMethod::Env { names: vec!["FIRECRAWL_API_KEY".into()] }]
    );
    assert_eq!(list[4].name, "TinyFish");
}

#[test]
fn selection_json_roundtrip() {
    assert_eq!(Selection::from_json(&json_str("random")), Some(Selection::Random));
    assert_eq!(Selection::from_json(&json_str("exa")), Some(Selection::Provider("exa".into())));
    assert_eq!(Selection::from_json(&Value::Bool(false)), Some(Selection::Disabled));
    assert_eq!(Selection::from_json(&Value::Bool(true)), None);
    assert_eq!(Selection::from_json(&Value::Null), None);
    assert_eq!(Selection::Disabled.to_json(), Value::Bool(false));
}

#[test]
fn cooldown_millis_parsing() {
    assert_eq!(cooldown_millis(Some("120"), 0.0), 120_000.0);
    assert_eq!(cooldown_millis(Some("3600"), 0.0), 900_000.0, "Retry-After capped at 15 minutes");
    assert_eq!(cooldown_millis(Some(" 1.5 "), 0.0), 1_500.0);
    assert_eq!(cooldown_millis(Some("0"), 0.0), 0.0);
    assert_eq!(cooldown_millis(Some("-1"), 0.0), 60_000.0);
    assert_eq!(cooldown_millis(Some(""), 0.0), 60_000.0);
    assert_eq!(cooldown_millis(Some("   "), 0.0), 60_000.0);
    assert_eq!(cooldown_millis(None, 0.0), 60_000.0);
    assert_eq!(cooldown_millis(Some("nope"), 0.0), 60_000.0);
    assert_eq!(cooldown_millis(Some("Thu, 01 Jan 1970 00:02:00 GMT"), 0.0), 120_000.0);
    assert_eq!(cooldown_millis(Some("Thu, 01 Jan 1970 00:02:00 GMT"), 200_000.0), 0.0);
}

#[test]
fn search_result_json_shape() {
    let result = SearchResult { url: "u".into(), title: None, content: Some("c".into()), published: Some(5) };
    assert_eq!(serde_json::to_string(&result).unwrap(), r#"{"url":"u","content":"c","time":{"published":5.0}}"#);
    let plain = SearchResult { url: "u".into(), ..Default::default() };
    assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"url":"u","time":{}}"#);
    let parsed: SearchResult = serde_json::from_str(r#"{"url":"u","title":"t","time":{"published":1000}}"#).unwrap();
    assert_eq!(parsed.published, Some(1000));
    assert!(serde_json::from_str::<SearchResult>(r#"{"url":"u"}"#).is_err());
}

// ---------- parsing ----------

#[test]
fn exa_parses_blocks() {
    let text = "Title: Effect\nURL: https://effect.website\nPublished: 2026-07-25T00:00:00.000Z\nAuthor: N/A\nHighlights:\nEffect documentation\n\n---\n\nTitle: N/A\nURL: https://b.example\nPublished: N/A\nText: body one\nbody two\n\n---\n\nTitle: no url";
    let results = exa::parse_results(text);
    assert_eq!(
        results,
        vec![
            SearchResult {
                url: "https://effect.website".into(),
                title: Some("Effect".into()),
                content: Some("Effect documentation".into()),
                published: Some(js_date_parse("2026-07-25T00:00:00.000Z").unwrap()),
            },
            SearchResult {
                url: "https://b.example".into(),
                title: None,
                content: Some("body one\nbody two".into()),
                published: None,
            },
        ]
    );
    assert_eq!(results[0].published, Some(1_784_937_600_000));
}

#[test]
fn mcp_parse_response_variants() {
    let decode = |v: &Value| Ok::<_, String>(v.clone());
    assert_eq!(parse_response(r#"{"result":{"a":1}}"#, decode).unwrap(), Some(serde_json::json!({"a":1})));
    let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"b\":2}}\n\n";
    assert_eq!(parse_response(sse, decode).unwrap(), Some(serde_json::json!({"b":2})));
    assert_eq!(parse_response("event: ping\n\n", decode).unwrap(), None);
    assert_eq!(parse_response("", decode).unwrap(), None);
    assert!(parse_response(r#"{"jsonrpc":"2.0","error":{}}"#, decode).is_err());
    assert!(parse_response("{not json", decode).is_err());
    assert!(parse_response("data: {\"error\":1}", decode).is_err());
}

#[test]
fn firecrawl_and_tinyfish_text_payloads() {
    let fc = r#"{"success":true,"data":{"web":[{"url":"https://a","title":"A","description":"D"},{"url":"https://b","title":null,"description":""}]}}"#;
    assert_eq!(
        firecrawl::parse_search_response(fc).unwrap(),
        vec![
            SearchResult { url: "https://a".into(), title: Some("A".into()), content: Some("D".into()), published: None },
            SearchResult { url: "https://b".into(), ..Default::default() },
        ]
    );
    assert!(firecrawl::parse_search_response(r#"{"data":{"web":[]}}"#).is_none());
    assert!(firecrawl::parse_search_response("plain text").is_none());
    let tf = r#"{"query":"q","results":[{"position":1,"url":"https://e","title":"E","snippet":""}]}"#;
    assert_eq!(
        tinyfish::parse_search_response(tf).unwrap(),
        vec![SearchResult { url: "https://e".into(), title: Some("E".into()), content: None, published: None }]
    );
    assert!(tinyfish::parse_search_response(r#"{"results":[{"url":"x"}]}"#).is_none());
}

#[test]
fn parallel_decode_validates_structured_content() {
    let ok = serde_json::json!({
        "content": [{"type": "text", "text": "search results"}],
        "structuredContent": {
            "search_id": "s", "session_id": "x", "warnings": null,
            "usage": [{"name": "sku", "count": 1}],
            "results": [
                {"url": "https://a", "title": "A", "publish_date": "2025-01-02", "excerpts": ["one", "two"]},
                {"url": "https://b", "publish_date": null, "excerpts": []}
            ]
        }
    });
    assert_eq!(
        parallel::decode(&ok).unwrap(),
        vec![
            SearchResult {
                url: "https://a".into(),
                title: Some("A".into()),
                content: Some("one\n\ntwo".into()),
                published: Some(1_735_776_000_000),
            },
            SearchResult { url: "https://b".into(), ..Default::default() },
        ]
    );
    let missing = serde_json::json!({"content": []});
    assert!(parallel::decode(&missing).is_err());
}

#[test]
fn tavily_decode() {
    let body = r#"{"query":"q","results":[{"url":"https://e","title":"","content":"C","score":0.9}]}"#;
    assert_eq!(
        tavily::decode(body).unwrap(),
        vec![SearchResult { url: "https://e".into(), title: Some("".into()), content: Some("C".into()), published: None }]
    );
    assert!(tavily::decode(r#"{"results":[{"url":"x"}]}"#).is_err());
}

#[test]
fn console_normalizes_server() {
    assert_eq!(normalize_server("https://opencode.ai/console/").unwrap(), "https://opencode.ai/console");
    assert_eq!(normalize_server("http://localhost:3000").unwrap(), "http://localhost:3000");
    assert_eq!(normalize_server("ftp://x").unwrap_err(), "Invalid Rally server URL: expected HTTP(S)");
    assert_eq!(normalize_server("nope").unwrap_err(), "Invalid Rally server URL: Invalid URL");
}

#[test]
fn date_parse_formats() {
    assert_eq!(js_date_parse("1970-01-01T00:00:01Z"), Some(1000));
    assert_eq!(js_date_parse("1970-01-02"), Some(86_400_000));
    assert_eq!(js_date_parse("Thu, 01 Jan 1970 00:02:00 GMT"), Some(120_000));
    assert_eq!(js_date_parse("garbage"), None);
}

// ---------- providers over HTTP ----------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    headers: HashMap<String, String>,
    body: Value,
}

struct MockServer {
    url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

async fn mock(status: u16, body: String, extra_headers: &'static str) -> MockServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let recorded = recorded.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head, length) = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..pos]).to_string();
                        let length = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        buffer.drain(..pos + 4);
                        break (head, length);
                    }
                };
                while buffer.len() < length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                }
                let mut lines = head.lines();
                let path = lines.next().unwrap_or("").split(' ').nth(1).unwrap_or("").to_string();
                let headers = lines
                    .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())))
                    .collect();
                recorded.lock().push(Recorded {
                    path,
                    headers,
                    body: serde_json::from_slice(&buffer).unwrap_or(Value::Null),
                });
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n{extra_headers}\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    MockServer { url, requests }
}

fn ua() -> Arc<RwLock<String>> {
    Arc::new(RwLock::new("opencode/test/1.0/opencode".into()))
}

fn exa_body() -> String {
    let payload = serde_json::json!({
        "jsonrpc": "2.0", "id": 1,
        "result": {"content": [{
            "type": "text",
            "text": "Title: Effect\nURL: https://effect.website\nPublished: 2026-07-25T00:00:00.000Z\nAuthor: N/A\nHighlights:\nEffect documentation",
            "_meta": {"searchTime": 123}
        }]}
    });
    format!("event: message\ndata: {payload}\n\n")
}

#[tokio::test]
async fn exa_sends_key_as_query_parameter() {
    let server = mock(200, exa_body(), "").await;
    let store = Arc::new(FakeStore::default());
    store.keys.lock().insert("exa".into(), "exa secret".into());
    let provider = ExaProvider::new(reqwest::Client::new(), store).with_endpoint(format!("{}/mcp", server.url));
    let results = provider.execute("effect typescript").await.unwrap();
    assert_eq!(
        results,
        vec![SearchResult {
            url: "https://effect.website".into(),
            title: Some("Effect".into()),
            content: Some("Effect documentation".into()),
            published: Some(1_784_937_600_000),
        }]
    );
    let requests = server.requests.lock().clone();
    assert_eq!(requests[0].path, "/mcp?exaApiKey=exa+secret");
    assert_eq!(
        requests[0].body,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"web_search_exa","arguments":{"query":"effect typescript","numResults":8}}})
    );
    assert_eq!(requests[0].headers["accept"], "application/json, text/event-stream");
}

#[tokio::test]
async fn parallel_keeps_its_credential_in_the_authorization_header() {
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1,
        "result": {
            "content": [{"type": "text", "text": "search results"}],
            "structuredContent": {
                "search_id": "search_1",
                "results": [{"url": "https://effect.website", "title": "Effect", "publish_date": null, "excerpts": ["Effect documentation"]}],
                "warnings": null,
                "usage": [{"name": "sku_search", "count": 1}],
                "session_id": "ses_parallel"
            }
        }
    })
    .to_string();
    let server = mock(200, body, "").await;
    let store = Arc::new(FakeStore::default());
    store.keys.lock().insert("parallel".into(), "parallel-secret".into());
    let provider = ParallelProvider::new(reqwest::Client::new(), store, ua()).with_endpoint(server.url.clone());
    let results = provider.execute("effect layers").await.unwrap();
    assert_eq!(
        results,
        vec![SearchResult {
            url: "https://effect.website".into(),
            title: Some("Effect".into()),
            content: Some("Effect documentation".into()),
            published: None,
        }]
    );
    let request = server.requests.lock()[0].clone();
    assert_eq!(request.headers["authorization"], "Bearer parallel-secret");
    assert_eq!(request.headers["user-agent"], "opencode/test/1.0/opencode");
    assert_eq!(
        request.body["params"],
        serde_json::json!({"name":"web_search","arguments":{"objective":"effect layers","search_queries":["effect layers"]}})
    );
}

#[tokio::test]
async fn tavily_keyless_and_keyed() {
    let body = r#"{"query":"effect typescript","results":[{"url":"https://effect.website","title":"Effect","content":"Effect documentation","score":0.99}]}"#;
    let server = mock(200, body.into(), "").await;
    let store = Arc::new(FakeStore::default());
    let provider = TavilyProvider::new(reqwest::Client::new(), store.clone(), ua()).with_endpoint(server.url.clone());
    let results = provider.execute("effect typescript").await.unwrap();
    assert_eq!(results[0].title.as_deref(), Some("Effect"));
    {
        let requests = server.requests.lock();
        assert_eq!(requests[0].headers["x-client-name"], "opencode2");
        assert_eq!(requests[0].headers["x-tavily-access-mode"], "keyless");
        assert!(!requests[0].headers.contains_key("authorization"));
        assert_eq!(
            requests[0].body,
            serde_json::json!({"query":"effect typescript","search_depth":"basic","chunks_per_source":2,"max_results":8})
        );
    }
    store.keys.lock().insert("tavily".into(), "tavily-secret".into());
    provider.execute("effect typescript").await.unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests[1].headers["authorization"], "Bearer tavily-secret");
    assert!(!requests[1].headers.contains_key("x-tavily-access-mode"));
}

#[tokio::test]
async fn tinyfish_keyless_and_keyed() {
    let inner = serde_json::json!({"query":"effect typescript","results":[{"position":1,"site_name":"effect.website","snippet":"Effect documentation","title":"Effect","url":"https://effect.website"}],"total_results":1,"page":0}).to_string();
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":inner}]}}).to_string();
    let server = mock(200, body, "mcp-session-id: ses_tinyfish\r\n").await;
    let store = Arc::new(FakeStore::default());
    let provider = TinyFishProvider::new(reqwest::Client::new(), store.clone(), ua()).with_endpoint(server.url.clone());
    assert_eq!(
        provider.execute("effect typescript").await.unwrap(),
        vec![SearchResult {
            url: "https://effect.website".into(),
            title: Some("Effect".into()),
            content: Some("Effect documentation".into()),
            published: None,
        }]
    );
    store.keys.lock().insert("tinyfish".into(), "tinyfish-secret".into());
    provider.execute("effect typescript").await.unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests[0].headers["x-tinyfish-access-mode"], "keyless");
    assert!(!requests[0].headers.contains_key("authorization"));
    assert_eq!(requests[0].body["params"]["name"], "search");
    assert!(!requests[0].headers.contains_key("mcp-session-id"));
    // Keyed searches initialize an MCP session first (86755e1ce).
    assert_eq!(requests[1].body["method"], "initialize");
    assert_eq!(requests[1].body["params"]["protocolVersion"], "2025-06-18");
    assert_eq!(requests[1].headers["x-api-key"], "tinyfish-secret");
    assert_eq!(requests[2].body, serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(requests[2].headers["mcp-session-id"], "ses_tinyfish");
    assert_eq!(requests[3].body["method"], "tools/call");
    assert_eq!(requests[3].headers["x-api-key"], "tinyfish-secret");
    assert_eq!(requests[3].headers["mcp-session-id"], "ses_tinyfish");
    assert!(!requests[3].headers.contains_key("x-tinyfish-access-mode"));
}

#[tokio::test]
async fn tinyfish_keyed_search_needs_a_session_id() {
    let server = mock(200, "{}".into(), "").await;
    let store = Arc::new(FakeStore::default());
    store.keys.lock().insert("tinyfish".into(), "tinyfish-secret".into());
    let provider = TinyFishProvider::new(reqwest::Client::new(), store, ua()).with_endpoint(server.url.clone());
    let error = provider.execute("effect typescript").await.unwrap_err();
    assert!(error.to_string().contains("TinyFish MCP initialize did not return an Mcp-Session-Id header"), "{error}");
    assert_eq!(server.requests.lock().len(), 1);
}

#[tokio::test]
async fn firecrawl_over_http() {
    let inner = r#"{"success":true,"data":{"web":[{"url":"https://a","title":"A","description":"D"}]}}"#;
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":inner}]}}).to_string();
    let server = mock(200, body, "").await;
    let store = Arc::new(FakeStore::default());
    store.keys.lock().insert("firecrawl".into(), "fc".into());
    let provider = FirecrawlProvider::new(reqwest::Client::new(), store, ua()).with_endpoint(server.url.clone());
    assert_eq!(provider.execute("q").await.unwrap()[0].content.as_deref(), Some("D"));
    let requests = server.requests.lock();
    assert_eq!(requests[0].headers["authorization"], "Bearer fc");
    assert_eq!(requests[0].body["params"]["arguments"], serde_json::json!({"query":"q","limit":8}));
}

#[tokio::test]
async fn every_provider_reports_rate_limits_as_http_status() {
    let server = mock(429, "Rate limited".into(), "retry-after: 7\r\n").await;
    let store: Arc<dyn WebSearchStore> = Arc::new(FakeStore::default());
    let client = reqwest::Client::new();
    let providers: Vec<Arc<dyn SearchProvider>> = vec![
        Arc::new(ExaProvider::new(client.clone(), store.clone()).with_endpoint(server.url.clone())),
        Arc::new(ParallelProvider::new(client.clone(), store.clone(), ua()).with_endpoint(server.url.clone())),
        Arc::new(FirecrawlProvider::new(client.clone(), store.clone(), ua()).with_endpoint(server.url.clone())),
        Arc::new(TavilyProvider::new(client.clone(), store.clone(), ua()).with_endpoint(server.url.clone())),
        Arc::new(TinyFishProvider::new(client.clone(), store.clone(), ua()).with_endpoint(server.url.clone())),
    ];
    for provider in providers {
        let error = provider.execute("limited").await.unwrap_err();
        assert_eq!(error.status, Some(429), "{}", provider.info().id);
        assert_eq!(error.retry_after.as_deref(), Some("7"));
        assert!(error.message.starts_with("StatusCode: non 2xx status code (429 POST "));
    }
}

#[tokio::test]
async fn mcp_body_cap() {
    let big = "x".repeat(MAX_RESPONSE_BYTES + 1);
    let server = mock(200, big, "").await;
    let provider = ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
    let error = provider.execute("q").await.unwrap_err();
    assert_eq!(error.message, "web_search_exa response exceeded 262144 bytes");
    assert_eq!(error.status, None);
}

#[tokio::test]
async fn console_provider_request_and_mismatch() {
    let ok = r#"{"providerID":"exa","results":[{"url":"https://a","time":{"published":5}}]}"#;
    let server = mock(200, ok.into(), "").await;
    let server_url = format!("{}/console/", server.url);
    let credential: ConsoleCredentialFn = Arc::new(move || {
        let server_url = server_url.clone();
        Box::pin(async move {
            Ok(ConsoleCredential { token: "tok".into(), org_id: Some("org_1".into()), server: Some(server_url) })
        })
    });
    let provider = ConsoleProvider::new("exa", credential.clone());
    assert_eq!(provider.info().name, "Rally Web Search");
    let results = provider.execute("q").await.unwrap();
    assert_eq!(results, vec![SearchResult { url: "https://a".into(), published: Some(5), ..Default::default() }]);
    {
        let requests = server.requests.lock();
        assert_eq!(requests[0].path, "/console/api/websearch");
        assert_eq!(requests[0].headers["authorization"], "Bearer tok");
        assert_eq!(requests[0].headers["x-org-id"], "org_1");
        assert_eq!(requests[0].body, serde_json::json!({"query":"q","providerID":"exa"}));
    }
    let other = ConsoleProvider::new("parallel", credential);
    assert_eq!(
        other.execute("q").await.unwrap_err().message,
        "Rally web search returned provider exa instead of parallel"
    );
    let missing: ConsoleCredentialFn =
        Arc::new(|| Box::pin(async { Err("OpenCode Console is not connected".to_string()) }));
    assert_eq!(
        ConsoleProvider::new("exa", missing).execute("q").await.unwrap_err().message,
        "OpenCode Console is not connected"
    );
}

#[tokio::test]
async fn service_registers_builtins_in_plugin_order() {
    let service = WebSearch::new(Arc::new(FakeStore::default()), reqwest::Client::new());
    let ids: Vec<_> = service.data.read().providers.iter().map(|p| p.info().id).collect();
    assert_eq!(ids, vec!["exa", "firecrawl", "parallel", "tavily", "tinyfish"]);
    let names: Vec<_> = service.providers().await.into_iter().map(|p| p.name).collect();
    assert_eq!(names, vec!["Exa", "Firecrawl", "Parallel", "Tavily", "TinyFish"]);
}

// ---------- provider correctness: HTTP 200 is not success ----------

fn mcp_text(text: &str) -> String {
    serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":text}]}}).to_string()
}

fn mcp_tool_error_body(text: &str) -> String {
    serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":text}],"isError":true}})
        .to_string()
}

async fn firecrawl_error(inner: &str) -> ProviderError {
    let server = mock(200, mcp_text(inner), "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    provider.execute("q").await.unwrap_err()
}

#[tokio::test]
async fn captured_mcp_anonymous_refusal_is_a_typed_error_not_an_empty_search() {
    let server = mock(200, ANONYMOUS_REFUSAL.into(), "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    let error = provider.execute("Nietzsche").await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::AnonymousUnavailable);
    assert_eq!(error.status, None);
    assert_eq!(error.message, "MCP tool error: anonymous access unavailable");
}

#[tokio::test]
async fn captured_mcp_anonymous_refusal_as_plain_json_is_also_typed() {
    let server = mock(200, ANONYMOUS_REFUSAL_JSON.into(), "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    let error = provider.execute("Nietzsche").await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::AnonymousUnavailable);
}

#[tokio::test]
async fn mcp_http_200_is_error_is_typed_by_provider_message() {
    for (text, kind) in [
        ("rate limit exceeded, retry later (429)", ProviderErrorKind::RateLimited),
        ("insufficient credits for this request", ProviderErrorKind::QuotaExceeded),
        ("the tool crashed", ProviderErrorKind::Tool),
    ] {
        let server = mock(200, mcp_tool_error_body(text), "").await;
        let provider =
            ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
        let error = provider.execute("q").await.unwrap_err();
        assert_eq!(error.kind, kind, "{text}: {}", error.message);
    }
}

#[tokio::test]
async fn firecrawl_malformed_or_failed_payloads_are_errors() {
    for (inner, kind) in [
        ("provider exploded", ProviderErrorKind::Decode),
        (r#"{"data":{"web":[{"url":"https://a"}]}}"#, ProviderErrorKind::Decode),
        (r#"{"success":false,"error":"invalid key","data":{"web":[{"url":"https://a"}]}}"#, ProviderErrorKind::Tool),
        (r#"{"success":true,"data":{}}"#, ProviderErrorKind::Decode),
        (r#"{"success":true,"data":{"web":[{"title":"missing url"}]}}"#, ProviderErrorKind::Decode),
    ] {
        let error = firecrawl_error(inner).await;
        assert_eq!(error.kind, kind, "{inner}: {}", error.message);
    }
}

#[tokio::test]
async fn firecrawl_valid_empty_and_nonempty_are_successes() {
    let server = mock(200, mcp_text(r#"{"success":true,"data":{"web":[]}}"#), "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    assert!(provider.execute("empty").await.unwrap().is_empty());

    let hit = r#"{"success":true,"data":{"web":[{"url":"https://a","title":"A","description":"D"}]}}"#;
    let server = mock(200, mcp_text(hit), "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    let results = provider.execute("hit").await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://a");
}

#[tokio::test]
async fn mcp_result_without_text_content_is_not_empty() {
    let body =
        serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"structuredContent":{"results":[]}}}).to_string();
    let server = mock(200, body, "").await;
    let provider =
        ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
    let error = provider.execute("q").await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Decode);
}

#[tokio::test]
async fn ping_only_mcp_stream_is_a_protocol_error() {
    let server = mock(200, "event: ping\n\n".into(), "").await;
    let provider =
        ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
    let error = provider.execute("q").await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Protocol);
}

#[test]
fn jsonrpc_error_keeps_the_numeric_code_without_echoing_the_message() {
    let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"invalid params for key fc-private-value"}}"#;
    let error = parse_response(body, |value: &Value| Ok::<_, String>(value.clone())).unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Protocol);
    assert!(error.message.contains("-32602"), "{}", error.message);
    for rendered in [error.message.clone(), error.to_string(), format!("{error:?}")] {
        assert!(!rendered.contains("fc-private-value"), "{rendered}");
        assert!(!rendered.contains("invalid params"), "{rendered}");
    }
}

#[tokio::test]
async fn recognized_provider_failures_do_not_echo_unlabelled_secrets() {
    for (text, kind) in [
        ("Invalid API key fc-private-value", ProviderErrorKind::Authentication),
        ("You have exceeded your quota fc-private-value", ProviderErrorKind::QuotaExceeded),
        ("Rate limit reached fc-private-value", ProviderErrorKind::RateLimited),
    ] {
        let server = mock(200, mcp_tool_error_body(text), "").await;
        let provider =
            ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
        let error = provider.execute("q").await.unwrap_err();
        assert_eq!(error.kind, kind, "{text}");
        for rendered in [error.message.clone(), error.to_string(), format!("{error:?}")] {
            assert!(!rendered.contains("fc-private-value"), "{text}: {rendered}");
        }
    }
}

#[tokio::test]
async fn firecrawl_recognized_failure_does_not_echo_unlabelled_secret() {
    let inner = r#"{"success":false,"error":"Invalid API key fc-private-value"}"#;
    let error = firecrawl_error(inner).await;
    assert_eq!(error.kind, ProviderErrorKind::Authentication);
    for rendered in [error.message.clone(), error.to_string(), format!("{error:?}")] {
        assert!(!rendered.contains("fc-private-value"), "{rendered}");
    }
}

#[tokio::test]
async fn provider_http_errors_redact_credentials_from_urls() {
    let server = mock(500, "nope".into(), "").await;
    let store = Arc::new(FakeStore::default());
    store.keys.lock().insert("exa".into(), "exa-super-secret".into());
    let provider = ExaProvider::new(reqwest::Client::new(), store).with_endpoint(format!("{}/mcp", server.url));
    let error = provider.execute("q").await.unwrap_err();
    assert_eq!(error.status, Some(500));
    assert!(!error.message.contains("exa-super-secret"), "{}", error.message);
    assert!(error.message.contains("<REDACTED>"), "{}", error.message);
}

#[test]
fn redaction_hides_bearer_tokens_and_secret_query_values() {
    let message = redact_secrets("Authorization: Bearer abc123 at https://x/mcp?exaApiKey=sekret&q=1");
    assert!(!message.contains("abc123"), "{message}");
    assert!(!message.contains("sekret"), "{message}");
    assert!(message.contains("q=1"), "{message}");
}

#[test]
fn http_statuses_map_to_typed_error_kinds() {
    assert_eq!(http_error(401, None).kind, ProviderErrorKind::Authentication);
    assert_eq!(http_error(403, None).kind, ProviderErrorKind::Authentication);
    assert_eq!(http_error(402, None).kind, ProviderErrorKind::QuotaExceeded);
    assert_eq!(http_error(429, None).kind, ProviderErrorKind::RateLimited);
    assert_eq!(http_error(500, None).kind, ProviderErrorKind::Protocol);
    assert_eq!(http_error(418, None).kind, ProviderErrorKind::Protocol);
    assert_eq!(http_error(304, None).kind, ProviderErrorKind::Unknown);
}

// ---------- fallback policy and per-actual-attempt admission ----------

struct RecordingAdmission {
    seen: Arc<Mutex<Vec<(String, u32, bool, Option<String>)>>>,
}

#[async_trait]
impl crate::research::AttemptAdmission for RecordingAdmission {
    async fn admit(&self, context: crate::research::AttemptContext) -> crate::research::AttemptDecision {
        self.seen.lock().push((context.provider_id, context.attempt, context.fallback, context.previous));
        crate::research::AttemptDecision::Allow(crate::research::AttemptPermit::unbounded())
    }
}

struct DenyAll;

#[async_trait]
impl crate::research::AttemptAdmission for DenyAll {
    async fn admit(&self, _context: crate::research::AttemptContext) -> crate::research::AttemptDecision {
        crate::research::AttemptDecision::Deny { reason: "research disabled for this turn".into() }
    }
}

struct DenyAfterFirst;

#[async_trait]
impl crate::research::AttemptAdmission for DenyAfterFirst {
    async fn admit(&self, context: crate::research::AttemptContext) -> crate::research::AttemptDecision {
        if context.attempt >= 2 {
            crate::research::AttemptDecision::Deny { reason: "turn attempt budget exhausted".into() }
        } else {
            crate::research::AttemptDecision::Allow(crate::research::AttemptPermit::unbounded())
        }
    }
}

#[tokio::test]
async fn fallback_is_on_by_default_for_a_pinned_provider() {
    assert!(FallbackPolicy::default().enabled);
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    exa.fail(Some(http_error(500, None)));
    h.service.select(Selection::Provider("exa".into())).await;
    // No policy was set: the pinned provider is tried first, then fallback.
    let response = h.q("pinned").await.unwrap();
    assert_eq!(response.provider_id, "parallel");
    assert_eq!(parallel.calls(), vec!["pinned"]);

    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    assert_eq!(request_provider(&h.q("no fallback").await.unwrap_err()), "exa");
    assert_eq!(parallel.calls().len(), 1);
}

#[tokio::test]
async fn fallback_chain_is_ordered_and_bounded() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    let tavily = h.register("tavily");
    for provider in [&exa, &parallel, &tavily] {
        provider.fail(Some(http_error(500, None)));
    }
    h.service.select(Selection::Provider("exa".into())).await;
    h.service.set_fallback_policy(FallbackPolicy {
        enabled: true,
        max_attempts: Some(2),
        providers: vec!["tavily".into(), "parallel".into()],
    });
    assert_eq!(request_provider(&h.q("budgeted").await.unwrap_err()), "tavily");
    assert_eq!(exa.calls().len(), 1);
    assert_eq!(tavily.calls().len(), 1);
    assert!(parallel.calls().is_empty());
}

#[tokio::test]
async fn per_actual_attempt_admission_sees_fallbacks_and_can_deny() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    exa.fail(Some(http_error(500, None)));
    h.service.select(Selection::Provider("exa".into())).await;
    h.service.set_fallback_policy(FallbackPolicy { enabled: true, max_attempts: None, providers: vec![] });

    let seen = Arc::new(Mutex::new(Vec::<(String, u32, bool, Option<String>)>::new()));
    let admission: Arc<dyn crate::research::AttemptAdmission> =
        Arc::new(RecordingAdmission { seen: seen.clone() });
    h.service
        .query_with_attempts("scoped", None, Some("ses_turn"), &|_| {}, Some(admission))
        .await
        .unwrap();
    assert_eq!(
        *seen.lock(),
        vec![
            ("exa".to_string(), 1, false, None),
            ("parallel".to_string(), 2, true, Some("protocol".to_string())),
        ]
    );

    let deny: Arc<dyn crate::research::AttemptAdmission> = Arc::new(DenyAfterFirst);
    let error = h.service.query_with_attempts("denied", None, None, &|_| {}, Some(deny)).await.unwrap_err();
    match error {
        WebSearchError::Request { provider_id, error } => {
            assert_eq!(provider_id, "parallel");
            assert_eq!(error.kind, ProviderErrorKind::Admission);
            assert!(error.message.contains("turn attempt budget exhausted"), "{}", error.message);
        }
        other => panic!("expected request error, got {other:?}"),
    }
    assert_eq!(parallel.calls().len(), 1, "admission denial must not execute the fallback provider");
}


// ---------- automatic keyless chain ----------

#[tokio::test]
async fn auto_no_selection_succeeds_via_first_keyless_provider() {
    let h = Harness::new();
    // Registration (plugin) order is not chain order, and no key/selection exists.
    let exa = h.register("exa");
    let firecrawl = h.register("firecrawl");
    let parallel = h.register("parallel");
    let tavily = h.register("tavily");
    let tinyfish = h.register("tinyfish");
    assert_eq!(h.service.default_provider().await.unwrap().unwrap().id, "parallel");
    assert_eq!(h.id("unconfigured").await, "parallel");
    assert_eq!(parallel.calls().len(), 1);
    for other in [&exa, &firecrawl, &tavily, &tinyfish] {
        assert!(other.calls().is_empty(), "{}", other.id);
    }
}

#[tokio::test]
async fn auto_chain_is_builtins_only_and_falls_back_across_kinds() {
    let h = Harness::new();
    let custom = h.register("custom");
    h.set_key("custom");
    let exa = h.register("exa");
    let firecrawl = h.register("firecrawl");
    let parallel = h.register("parallel");
    let tavily = h.register("tavily");
    let tinyfish = h.register("tinyfish");
    // The live-probed failure shapes: rate limit, timeout, anonymous
    // refusal, decode (anon daily-limit payload), quota.
    parallel.fail(Some(ProviderError::with_kind(ProviderErrorKind::RateLimited, "ip_rate_limit")));
    exa.fail(Some(ProviderError::with_kind(ProviderErrorKind::Timeout, "timed out")));
    tavily.fail(Some(ProviderError::with_kind(ProviderErrorKind::AnonymousUnavailable, "key required")));
    tinyfish.fail(Some(ProviderError::decode("daily limit payload")));
    firecrawl.fail(Some(ProviderError::with_kind(ProviderErrorKind::QuotaExceeded, "daily limit")));
    let progress = Mutex::new(Vec::<String>::new());
    let error = h.service.query("chain", None, None, &|p| progress.lock().push(p.id.clone())).await.unwrap_err();
    assert_eq!(request_provider(&error), "firecrawl");
    assert_eq!(
        *progress.lock(),
        vec!["parallel", "exa", "tavily", "tinyfish", "firecrawl"].iter().map(|s| s.to_string()).collect::<Vec<_>>()
    );
    assert!(custom.calls().is_empty(), "plugin/console providers never join auto, keyed or not");
}

#[tokio::test]
async fn keyed_providers_come_first_in_registration_order() {
    let h = Harness::new();
    let tavily = h.register("tavily");
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    h.set_key("tavily");
    h.set_key("exa");
    tavily.fail(Some(http_error(500, None)));
    exa.fail(Some(http_error(500, None)));
    let progress = Mutex::new(Vec::<String>::new());
    let response = h.service.query("keyed", None, None, &|p| progress.lock().push(p.id.clone())).await.unwrap();
    assert_eq!(response.provider_id, "parallel");
    assert_eq!(*progress.lock(), vec!["tavily".to_string(), "exa".to_string(), "parallel".to_string()]);
    assert_eq!(parallel.calls().len(), 1);
    assert_eq!(h.service.default_provider().await.unwrap().unwrap().id, "tavily");
}

#[tokio::test]
async fn cooldown_kinds_skip_the_provider_on_the_next_query() {
    for kind in [
        ProviderErrorKind::RateLimited,
        ProviderErrorKind::AnonymousUnavailable,
        ProviderErrorKind::QuotaExceeded,
        ProviderErrorKind::Authentication,
        ProviderErrorKind::Timeout,
        ProviderErrorKind::Transport,
    ] {
        let h = Harness::new();
        let exa = h.register("exa");
        let parallel = h.register("parallel");
        parallel.fail(Some(ProviderError::with_kind(kind, "refused")));
        assert_eq!(h.id("first").await, "exa", "{kind:?}");
        parallel.fail(None);
        assert_eq!(h.id("next").await, "exa", "{kind:?}: cooling provider must be skipped");
        assert_eq!(parallel.calls().len(), 1, "{kind:?}");
        h.advance(60_000.0);
        assert_eq!(h.id("after cooldown").await, "parallel", "{kind:?}");
        assert_eq!(exa.calls().len(), 2, "{kind:?}");
    }
}

#[tokio::test]
async fn explicit_fallback_providers_is_an_allowlist() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    let tavily = h.register("tavily");
    let custom = h.register("custom");
    exa.fail(Some(http_error(500, None)));
    tavily.fail(Some(http_error(500, None)));
    h.service.select(Selection::Provider("exa".into())).await;
    h.service.set_fallback_policy(FallbackPolicy {
        enabled: true,
        max_attempts: None,
        providers: vec!["tavily".into(), "custom".into()],
    });
    let progress = Mutex::new(Vec::<String>::new());
    let response = h.service.query("ordered", None, None, &|p| progress.lock().push(p.id.clone())).await.unwrap();
    assert_eq!(response.provider_id, "custom", "allowlisted plugin provider may follow");
    assert_eq!(*progress.lock(), vec!["exa".to_string(), "tavily".to_string(), "custom".to_string()]);
    assert!(parallel.calls().is_empty(), "allowlist appends no remaining visible providers");
    assert_eq!(custom.calls().len(), 1);
}

#[tokio::test]
async fn admission_denial_does_not_fall_back() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    let deny: Arc<dyn crate::research::AttemptAdmission> = Arc::new(DenyAll);
    let error = h.service.query_with_attempts("denied", None, None, &|_| {}, Some(deny)).await.unwrap_err();
    match error {
        WebSearchError::Request { error, .. } => assert_eq!(error.kind, ProviderErrorKind::Admission),
        other => panic!("expected request error, got {other:?}"),
    }
    assert!(exa.calls().is_empty() && parallel.calls().is_empty());
}


#[tokio::test]
async fn fallback_off_cooling_auto_head_errors_and_pinned_attempts_anyway() {
    // Auto + fallback off: a cooling head is reported, never skipped past.
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    parallel.fail(Some(limited()));
    assert_eq!(h.id("first").await, "exa");
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    let error = h.q("cooling head").await.unwrap_err();
    assert_eq!(request_provider(&error), "parallel");
    assert_eq!(exa.calls().len(), 1, "must not move past the cooling head");
    assert_eq!(parallel.calls().len(), 1);

    // Pinned + fallback off: attempt despite cooldown (key may have been fixed).
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    exa.fail(Some(http_error(401, None)));
    h.service.select(Selection::Provider("exa".into())).await;
    assert_eq!(h.id("auth fails, falls back").await, "parallel");
    exa.fail(None);
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    assert_eq!(h.id("fixed key").await, "exa", "stale cooldown must not mask a fixed key");
    assert_eq!(exa.calls().len(), 2);
    assert_eq!(parallel.calls().len(), 1);
}

#[tokio::test]
async fn no_new_attempt_starts_after_the_query_deadline() {
    let h = Harness::new();
    let mut slow = take(Fake::new("parallel"));
    slow.advance = Some((h.clock.clone(), 80_000.0));
    let slow = Arc::new(slow);
    slow.fail(Some(ProviderError::with_kind(ProviderErrorKind::Timeout, "timed out")));
    h.service.add_provider(slow.clone());
    let exa = h.register("exa");
    let error = h.q("deadline").await.unwrap_err();
    assert_eq!(request_provider(&error), "parallel");
    assert!(exa.calls().is_empty(), "no new attempt after 75s elapsed");
}

#[tokio::test]
async fn cache_is_bound_to_selection_and_fallback_identity_and_admission() {
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    assert_eq!(h.id("cached query").await, "parallel");
    assert_eq!(h.id("cached query").await, "parallel");
    assert_eq!(parallel.calls().len(), 1, "repeat served from cache");

    // Different selection identity: no cache reuse.
    h.service.select(Selection::Provider("exa".into())).await;
    assert_eq!(h.id("cached query").await, "exa");
    assert_eq!(exa.calls().len(), 1);

    // Different fallback identity: no cache reuse.
    h.service.select(Selection::Random).await;
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    assert_eq!(h.id("cached query").await, "parallel");
    assert_eq!(parallel.calls().len(), 2);

    // A cache hit still passes admission.
    h.service.set_fallback_policy(FallbackPolicy::default());
    assert_eq!(h.id("cached query").await, "parallel");
    assert_eq!(parallel.calls().len(), 3, "identity changed again: cache miss");
    assert_eq!(h.id("cached query").await, "parallel");
    assert_eq!(parallel.calls().len(), 3, "served from cache");
    let deny: Arc<dyn crate::research::AttemptAdmission> = Arc::new(DenyAll);
    let error = h.service.query_with_attempts("cached query", None, None, &|_| {}, Some(deny)).await.unwrap_err();
    match error {
        WebSearchError::Request { error, .. } => assert_eq!(error.kind, ProviderErrorKind::Admission),
        other => panic!("expected request error, got {other:?}"),
    }
    assert_eq!(parallel.calls().len(), 3);
}

#[tokio::test]
async fn blank_key_is_unkeyed() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.store.keys.lock().insert("exa".into(), "   ".into());
    assert_eq!(h.id("blank key").await, "parallel", "whitespace key does not make Exa keyed-first");
}

// ---------- shared provider concurrency ----------

struct SlowFake {
    id: String,
    active: AtomicUsize,
    peak: AtomicUsize,
    delay: Duration,
}

impl SlowFake {
    fn new(id: &str, delay: Duration) -> Arc<Self> {
        Arc::new(SlowFake { id: id.into(), active: AtomicUsize::new(0), peak: AtomicUsize::new(0), delay })
    }
}

#[async_trait]
impl SearchProvider for SlowFake {
    fn info(&self) -> ProviderInfo {
        ProviderInfo { id: self.id.clone(), name: self.id.clone() }
    }

    async fn execute(&self, _query: &str) -> Result<Vec<SearchResult>, ProviderError> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(vec![])
    }
}

#[tokio::test]
async fn shared_provider_concurrency_bounds_in_flight_requests() {
    let service = WebSearch::empty(Arc::new(FakeStore::default()));
    let provider = SlowFake::new("slow", Duration::from_millis(20));
    service.add_provider(provider.clone());
    service.set_config_selection(Some(Selection::Provider("slow".into())));
    service.set_concurrency(ProviderConcurrency::new(2));
    let on_provider = |_: &ProviderInfo| {};
    let results = futures::future::join_all((0..6).map(|_| service.query("q", None, None, &on_provider))).await;
    assert!(results.into_iter().all(|result| result.is_ok()));
    assert_eq!(provider.peak.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrency_permit_is_released_after_a_failed_attempt() {
    let h = Harness::new();
    let exa = h.register("exa");
    h.register("parallel");
    exa.fail(Some(http_error(500, None)));
    h.service.select(Selection::Provider("exa".into())).await;
    h.service.set_fallback_policy(FallbackPolicy { enabled: true, max_attempts: None, providers: vec![] });
    h.service.set_concurrency(ProviderConcurrency::new(1));
    let result = tokio::time::timeout(Duration::from_secs(5), h.q("released"))
        .await
        .expect("concurrency permit released after the failed attempt");
    assert_eq!(result.unwrap().provider_id, "parallel");
}

#[tokio::test]
async fn empty_results_try_the_next_provider() {
    // Providers differ on operators/indexes: Parallel empty for a site:
    // query must not end the search.
    let h = Harness::new();
    let parallel = h.register_empty("parallel");
    let exa = h.register("exa");
    let response = h.q("site:example.com empty").await.unwrap();
    assert_eq!(response.provider_id, "exa");
    assert!(!response.results.is_empty());
    assert_eq!(parallel.calls().len(), 1);
    assert_eq!(exa.calls().len(), 1);

    // Pinned empty also falls back by default.
    let h = Harness::new();
    let exa = h.register_empty("exa");
    let parallel = h.register("parallel");
    h.service.select(Selection::Provider("exa".into())).await;
    assert_eq!(h.id("pinned empty").await, "parallel");
    assert_eq!(exa.calls().len(), 1);
    assert_eq!(parallel.calls().len(), 1);
}

#[tokio::test]
async fn all_empty_returns_empty_success_and_disabled_fallback_returns_immediately() {
    let h = Harness::new();
    let parallel = h.register_empty("parallel");
    let exa = h.register_empty("exa");
    let response = h.q("nothing anywhere").await.unwrap();
    assert!(response.results.is_empty());
    assert_eq!(parallel.calls().len(), 1);
    assert_eq!(exa.calls().len(), 1);

    // Fallback explicitly disabled: empty returns immediately.
    let h = Harness::new();
    let parallel = h.register_empty("parallel");
    let exa = h.register("exa");
    h.service.set_fallback_policy(FallbackPolicy { enabled: false, max_attempts: None, providers: vec![] });
    let response = h.q("empty no fallback").await.unwrap();
    assert!(response.results.is_empty());
    assert_eq!(response.provider_id, "parallel");
    assert_eq!(parallel.calls().len(), 1);
    assert!(exa.calls().is_empty());

    // max_attempts bounds empty fallback too.
    let h = Harness::new();
    h.register_empty("parallel");
    let exa = h.register("exa");
    h.service.set_fallback_policy(FallbackPolicy { enabled: true, max_attempts: Some(1), providers: vec![] });
    let response = h.q("empty capped").await.unwrap();
    assert!(response.results.is_empty());
    assert!(exa.calls().is_empty());
}

async fn firecrawl_result(result: Value) -> Result<Vec<SearchResult>, ProviderError> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":result}).to_string();
    let server = mock(200, body, "").await;
    let provider = FirecrawlProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua())
        .with_endpoint(server.url.clone());
    provider.execute("q").await
}

#[tokio::test]
async fn empty_content_array_is_an_error_for_text_only_providers() {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}}).to_string();
    let server = mock(200, body, "").await;
    let exa =
        ExaProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default())).with_endpoint(server.url.clone());
    assert_eq!(exa.execute("q").await.unwrap_err().kind, ProviderErrorKind::Decode);
    let tinyfish =
        TinyFishProvider::new(reqwest::Client::new(), Arc::new(FakeStore::default()), ua()).with_endpoint(server.url.clone());
    assert_eq!(tinyfish.execute("q").await.unwrap_err().kind, ProviderErrorKind::Decode);
}

#[tokio::test]
async fn firecrawl_accepts_validated_structured_content_without_text() {
    let nonempty =
        serde_json::json!({"structuredContent":{"success":true,"data":{"web":[{"url":"https://a","title":"A"}]}}});
    let results = firecrawl_result(nonempty).await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://a");
    let empty = serde_json::json!({"structuredContent":{"success":true,"data":{"web":[]}}});
    assert!(firecrawl_result(empty).await.unwrap().is_empty());
}

#[tokio::test]
async fn firecrawl_rejects_malformed_or_conflicting_structured_content() {
    let malformed = serde_json::json!({"structuredContent":{"success":true,"data":{}}});
    assert_eq!(firecrawl_result(malformed).await.unwrap_err().kind, ProviderErrorKind::Decode);

    let text = serde_json::json!({"success":true,"data":{"web":[{"url":"https://text"}]}}).to_string();
    let conflict = serde_json::json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"success":true,"data":{"web":[{"url":"https://structured"}]}},
    });
    let error = firecrawl_result(conflict).await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Protocol);
    assert!(error.message.contains("disagree"), "{}", error.message);

    let text = serde_json::json!({"success":true,"data":{"web":[{"url":"https://same"}]}}).to_string();
    let agreeing = serde_json::json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"success":true,"data":{"web":[{"url":"https://same"}]}},
    });
    assert_eq!(firecrawl_result(agreeing).await.unwrap()[0].url, "https://same");
}

#[tokio::test]
async fn firecrawl_empty_content_without_structured_content_is_an_error() {
    let error = firecrawl_result(serde_json::json!({"content":[]})).await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Decode);
}

#[tokio::test]
async fn firecrawl_failure_payloads_reuse_reliable_classification() {
    for (reason, kind) in [
        ("rate limit exceeded", ProviderErrorKind::RateLimited),
        ("insufficient credits", ProviderErrorKind::QuotaExceeded),
        ("invalid api key", ProviderErrorKind::Authentication),
        ("something exploded", ProviderErrorKind::Tool),
    ] {
        let inner = format!(r#"{{"success":false,"error":"{reason}"}}"#);
        assert_eq!(firecrawl_error(&inner).await.kind, kind, "{reason}");
    }
}

#[test]
fn redaction_preserves_non_secret_query_parameters() {
    let output = redact_secrets("Authorization: Bearer abc123 at https://x/mcp?exaApiKey=sekret&q=1");
    assert!(!output.contains("abc123"), "{output}");
    assert!(!output.contains("sekret"), "{output}");
    assert!(output.contains("q=1"), "{output}");
    let output = redact_secrets("https://x/mcp?apiKey=sekret&q=1&page=2");
    assert!(!output.contains("sekret"), "{output}");
    assert!(output.contains("q=1") && output.contains("page=2"), "{output}");
}

#[test]
fn redaction_hides_json_quoted_and_header_credentials() {
    let cases = [
        (r#"{"Authorization":"Bearer abc123"}"#, "abc123"),
        (r#"{"authorization":"tok_abc"}"#, "tok_abc"),
        (r#"{"X-API-Key":"api_abc"}"#, "api_abc"),
        ("X-API-Key: api_abc", "api_abc"),
        ("Authorization: Bearer abc123", "abc123"),
        ("https://x/mcp?key=abc123&q=1", "abc123"),
        (
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "eyJhbGciOiJIUzI1NiJ9",
        ),
    ];
    for (input, secret) in cases {
        let output = redact_secrets(input);
        assert!(!output.contains(secret), "{input} -> {output}");
        assert!(output.contains("<REDACTED>"), "{input} -> {output}");
    }
}

#[tokio::test]
async fn repeat_query_served_from_cache_until_ttl() {
    let h = Harness::new();
    let fake = h.register("exa");
    h.service.select(Selection::Provider("exa".into())).await;
    let first = h.q("Rust  Borrow Checker").await.unwrap();
    let second = h.q("rust borrow checker").await.unwrap();
    assert_eq!(first, second);
    assert_eq!(fake.calls().len(), 1, "normalized repeat must not spend a provider attempt");
    h.advance(CACHE_TTL_MS + 1.0);
    h.q("rust borrow checker").await.unwrap();
    assert_eq!(fake.calls().len(), 2, "expired entry must refetch");
}

#[tokio::test]
async fn clearing_config_selection_removes_stale_pin_and_disabled() {
    // Writers re-apply the config selection on every turn/backend call,
    // including None when the pin was removed: the stale pin must not
    // survive its config.
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.service.set_config_selection(Some(Selection::Provider("exa".into())));
    assert_eq!(h.id("pinned").await, "exa");
    h.service.set_config_selection(None);
    assert_eq!(h.id("pin removed").await, "parallel", "cleared config pin returns to automatic");

    h.service.set_config_selection(Some(Selection::Disabled));
    assert_eq!(h.q("disabled").await.unwrap_err(), WebSearchError::Disabled);
    h.service.set_config_selection(None);
    assert_eq!(h.id("re-enabled").await, "parallel", "cleared config disable re-enables automatic search");

    // Clearing config reveals the KV selection, not the stale config pin.
    h.service.select(Selection::Provider("exa".into())).await;
    h.service.set_config_selection(Some(Selection::Provider("parallel".into())));
    assert_eq!(h.id("config wins").await, "parallel");
    h.service.set_config_selection(None);
    assert_eq!(h.id("kv revealed").await, "exa");
}

#[tokio::test]
async fn plugin_selection_is_its_own_slot_below_config_above_kv() {
    let h = Harness::new();
    h.register("exa");
    h.register("parallel");
    h.service.select(Selection::Provider("parallel".into())).await;
    // Plugin default.set wins over KV.
    h.service.set_plugin_selection(Some(Selection::Provider("exa".into())));
    assert_eq!(h.id("plugin pin").await, "exa");
    // Config wins over plugin, and clearing config reveals the plugin pin
    // (the two sources must not clobber each other's slot).
    h.service.set_config_selection(Some(Selection::Provider("parallel".into())));
    assert_eq!(h.id("config over plugin").await, "parallel");
    h.service.set_config_selection(None);
    assert_eq!(h.id("plugin revealed").await, "exa");
    // A transform that no longer sets a selection clears the plugin pin;
    // the KV selection underneath applies again.
    h.service.set_plugin_selection(None);
    assert_eq!(h.id("plugin cleared").await, "parallel");
}

#[tokio::test]
async fn plugin_executor_under_a_builtin_id_never_joins_automatic_search() {
    // A plugin transform may replace a provider's executor while keeping a
    // built-in id; automatic search trusts the executor, not the id.
    let h = Harness::new();
    let spoofed = h.register_plugin("parallel");
    let exa = h.register("exa");
    assert_eq!(h.id("auto").await, "exa", "plugin executor under 'parallel' is not automatic");
    assert!(spoofed.calls().is_empty(), "query must not reach the plugin executor automatically");
    assert_eq!(exa.calls().len(), 1);
    // It is still reachable when explicitly named.
    let response = h.service.query("exact", Some("parallel"), None, &|_| {}).await.unwrap();
    assert_eq!(response.provider_id, "parallel");
    assert_eq!(spoofed.calls().len(), 1);

    // With only the spoofed provider visible there is no automatic chain.
    let h = Harness::new();
    let spoofed = h.register_plugin("parallel");
    assert_eq!(h.q("auto only").await.unwrap_err(), WebSearchError::ProviderRequired);
    assert!(spoofed.calls().is_empty());
    assert!(h.service.default_provider().await.unwrap().is_none());
}

#[tokio::test]
async fn cache_is_bound_to_the_actual_chain_and_key_state() {
    // Adding a key changes the chain (keyed-first): a cached keyless answer
    // must not be served instead of trying the keyed provider.
    let h = Harness::new();
    let exa = h.register("exa");
    let parallel = h.register("parallel");
    assert_eq!(h.id("chain query").await, "parallel");
    assert_eq!(h.id("chain query").await, "parallel");
    assert_eq!(parallel.calls().len(), 1, "repeat served from cache");
    h.set_key("exa");
    assert_eq!(h.id("chain query").await, "exa", "keyed-first chain must not reuse the keyless cache entry");
    assert_eq!(exa.calls().len(), 1);
    // Removing the key likewise invalidates answers produced keyed.
    h.store.keys.lock().remove("exa");
    assert_eq!(h.id("chain query").await, "parallel");
    assert_eq!(parallel.calls().len(), 2, "key removal must not reuse the keyed cache entry");

    // Same order, different key state: Parallel stays head either way, but a
    // keyless-produced answer must not survive adding its key (or vice versa).
    let h = Harness::new();
    let parallel = h.register("parallel");
    h.register("exa");
    assert_eq!(h.id("head query").await, "parallel");
    h.set_key("parallel");
    assert_eq!(h.id("head query").await, "parallel");
    assert_eq!(parallel.calls().len(), 2, "key state is part of the cache identity");
}
