//! `websearch` (`core/src/tool/plugin/websearch.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::tool::{DefinitionContext, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use crate::websearch::{ProviderError, ProviderErrorKind, SearchResult, WebSearch, WebSearchError};

pub const NO_RESULTS: &str = "No search results found. Please try a different query.";

/// Fail-fast guidance appended to websearch failure messages the model can
/// see. Search is automatic and keyless; without this guidance a generic
/// failure invites the model to retry the same search or paper over the gap
/// with invented results.
const FAIL_FAST: &str = "Do not retry or invent results/citations; an optional API key in Settings may help, or proceed from known information and say so.";

fn fail_fast(reason: &str) -> String {
    format!("{}. {FAIL_FAST}", reason.trim().trim_end_matches('.'))
}

/// Model-visible message for a service error that means no search can run
/// (explicitly disabled, or no provider visible at all). `None` for a
/// provider request failure, which `request_failure` renders instead.
fn unavailable_message(error: &WebSearchError) -> Option<String> {
    match error {
        WebSearchError::Disabled => Some(
            "Web search is disabled. Do not retry or invent results/citations; tell the user web search is disabled in Settings, or proceed from known information and say so."
                .into(),
        ),
        WebSearchError::ProviderNotFound(id) => {
            Some(fail_fast(&format!("Web search provider '{id}' is not visible")))
        }
        WebSearchError::ProviderRequired => {
            Some(fail_fast("Web search unavailable: no search providers are visible"))
        }
        WebSearchError::Request { .. } => None,
    }
}

/// Description (year computed at call time; upstream computes it at module load).
pub fn description() -> String {
    use chrono::Datelike;
    format!(
        "Search the web via the built-in providers (Parallel, Exa, Tavily, TinyFish, Firecrawl). It works automatically with no setup: they need no API key, a configured key is used first when present, and a failed or empty provider falls back to the next one. A pinned provider is a preference tried first, not a guarantee. Use this for current information beyond knowledge cutoff. The current year is {}; use it for recent information.\n\nSearch efficiently: start with ONE precise query (exact names/terms, site: for a known source). Run parallel searches only for distinct sub-questions, never synonym repeats. Results are deduped, reranked and snippet-trimmed; fetch only the best 1-2 with webfetch (pass query= for exact passages, not the full page). Stop when an official source or two independent sources agree. If results are off-topic, reformulate once with a distinguishing term instead of repeating near-identical queries. If web search is disabled or fails, fail fast: do not retry, do not invent results or citations, and say so (an optional API key in Settings may help, or proceed from known information, saying so).",
        chrono::Local::now().year()
    )
}

/// Model content for results: deduped, reranked, snippet-trimmed (see `shape`).
pub fn to_model_content(query: &str, results: &[SearchResult], limit: usize) -> String {
    render_shaped(&shape(query, results, limit))
}

pub fn render_shaped(shaped: &Shaped) -> String {
    if shaped.results.is_empty() {
        return NO_RESULTS.into();
    }
    let mut out = format!(
        "[{} results{}; snippets trimmed to the query. Fetch the best 1-2 with webfetch query= for exact evidence; stop when an official source or two independent sources agree.]",
        shaped.results.len(),
        if shaped.removed > 0 { format!(", {} duplicates removed", shaped.removed) } else { String::new() }
    );
    for r in &shaped.results {
        let title = r.title.clone().unwrap_or_else(|| r.url.clone());
        let published = r
            .published
            .filter(|p| *p != 0)
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|d| format!("\nPublished: {}", d.format("%Y-%m-%d")))
            .unwrap_or_default();
        let content = r.content.as_ref().filter(|c| !c.is_empty()).map(|c| format!("\n\n{c}")).unwrap_or_default();
        out.push_str(&format!("\n\n## [{title}]({}){published}{content}", r.url));
    }
    out
}

/// Default results shown to the model (providers still return up to 8).
pub const DEFAULT_LIMIT: usize = 6;
const SNIPPET_CHARS: usize = 500;
const DOMAIN_CAP: usize = 2;

pub struct Shaped {
    pub results: Vec<SearchResult>,
    pub removed: usize,
}

fn terms(query: &str) -> Vec<String> {
    let stop = ["the","a","an","of","to","in","on","for","and","or","is","are","how","what","why","when","with"];
    let mut out: Vec<String> = Vec::new();
    for raw in query.to_lowercase().split_whitespace() {
        // Operators (site:docs.rs) and exclusions (-async) are instructions to
        // the provider, not positive relevance terms.
        if raw.starts_with('-') || raw.contains(':') {
            continue;
        }
        for w in raw.split(|c: char| !c.is_alphanumeric()) {
            if w.len() >= 3 && !stop.contains(&w) && !out.iter().any(|t| t == w) {
                out.push(w.to_string());
            }
        }
    }
    out
}

fn excluded_terms(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .filter_map(|raw| raw.strip_prefix('-'))
        .flat_map(|raw| raw.split(|c: char| !c.is_alphanumeric()).map(str::to_string).collect::<Vec<_>>())
        .filter(|w| w.len() >= 3)
        .collect()
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("").to_lowercase();
    host.strip_prefix("www.").unwrap_or(&host).to_string()
}

/// Canonical URL for dedupe: lowercase host, no www/fragment/tracking params/trailing slash.
fn canonical(url: &str) -> String {
    let (base, _) = url.split_once('#').unwrap_or((url, ""));
    let (path, query) = base.split_once('?').unwrap_or((base, ""));
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| {
            let k = kv.split('=').next().unwrap_or("").to_lowercase();
            !k.starts_with("utm_") && !matches!(k.as_str(), "fbclid" | "gclid" | "ref" | "mc_cid" | "mc_eid")
        })
        .filter(|kv| !kv.is_empty())
        .collect();
    let scheme_host_path = {
        let mut parts = path.splitn(2, "://");
        match (parts.next(), parts.next()) {
            (Some(scheme), Some(rest)) => {
                let (host, tail) = rest.split_once('/').unwrap_or((rest, ""));
                format!("{}://{}/{}", scheme.to_lowercase(), host_of(&format!("x://{host}")), tail.trim_end_matches('/'))
            }
            _ => path.trim_end_matches('/').to_lowercase(),
        }
    };
    if kept.is_empty() { scheme_host_path } else { format!("{}?{}", scheme_host_path, kept.join("&")) }
}

fn score(query: &str, terms: &[String], rank: usize, r: &SearchResult) -> f64 {
    let mut s = (8usize.saturating_sub(rank)) as f64 * 2.0;
    let title = r.title.clone().unwrap_or_default().to_lowercase();
    let content = r.content.clone().unwrap_or_default().to_lowercase();
    for t in terms {
        if title.contains(t.as_str()) { s += 6.0; }
        s += (content.matches(t.as_str()).count().min(3)) as f64;
    }
    for t in excluded_terms(query) {
        if title.contains(&t) { s -= 8.0; }
        if content.contains(&t) { s -= 3.0; }
    }
    let phrase = query.trim().to_lowercase();
    if phrase.len() >= 8 {
        if title.contains(&phrase) { s += 10.0; }
        if content.contains(&phrase) { s += 4.0; }
    }
    let host = host_of(&r.url);
    if host.starts_with("docs.") || host.starts_with("developer.") || host.starts_with("learn.")
        || host.ends_with(".gov") || host.ends_with(".edu") || host.ends_with(".readthedocs.io")
        || matches!(host.as_str(), "github.com" | "arxiv.org" | "en.wikipedia.org") {
        s += 5.0;
    }
    if (host.contains("medium.com") || host.contains("substack.com") || host.contains("pinterest.")
        || host.contains("quora.com")) && !terms.iter().any(|t| host.contains(t.as_str())) {
        s -= 3.0;
    }
    let q = query.to_lowercase();
    if ["latest", "current", "news", "today", "2026", "2025"].iter().any(|w| q.contains(w)) {
        if let Some(p) = r.published.filter(|p| *p != 0) {
            let age_days = (chrono::Utc::now().timestamp_millis() - p) / 86_400_000;
            if age_days <= 365 { s += 4.0; } else if age_days > 3 * 365 { s -= 4.0; }
        }
    }
    s
}

/// Keep the sentences most relevant to the query, in original order, capped.
fn trim_snippet(content: &str, terms: &[String]) -> String {
    if content.chars().count() <= SNIPPET_CHARS {
        return content.trim().to_string();
    }
    let joined = content.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentences: Vec<&str> = joined
        .split_inclusive(['.', '!', '?', '。', '！', '？', '؛'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect();
    if sentences.is_empty() {
        return joined.chars().take(SNIPPET_CHARS).collect::<String>().trim_end().to_string() + "…";
    }
    let hits: Vec<usize> = sentences
        .iter()
        .map(|sent| {
            let low = sent.to_lowercase();
            terms.iter().filter(|t| low.contains(t.as_str())).count()
        })
        .collect();
    // Relevant sentences first, then neighbours, then the rest in order:
    // always fill the budget instead of collapsing to one short sentence.
    let mut order: Vec<usize> = (0..sentences.len()).collect();
    order.sort_by(|a, b| hits[*b].cmp(&hits[*a]).then(a.cmp(b)));
    let mut picked: Vec<usize> = Vec::new();
    let mut used = 0usize;
    for i in order {
        let len = sentences[i].chars().count() + 1;
        if used + len > SNIPPET_CHARS && !picked.is_empty() {
            continue;
        }
        picked.push(i);
        used += len;
        if used >= SNIPPET_CHARS {
            break;
        }
    }
    picked.sort_unstable();
    let mut out = picked.iter().map(|i| sentences[*i]).collect::<Vec<_>>().join(" ");
    if out.chars().count() > SNIPPET_CHARS {
        out = out.chars().take(SNIPPET_CHARS).collect::<String>().trim_end().to_string() + "…";
    } else {
        out.push('…');
    }
    out
}

/// Dedupe (canonical URL / same title / same content head), rerank by query
/// relevance + source authority, cap per domain, trim snippets to the query.
pub fn shape(query: &str, results: &[SearchResult], limit: usize) -> Shaped {
    let terms = terms(query);
    let mut kept: Vec<(f64, usize, SearchResult)> = Vec::new();
    let mut removed = 0usize;
    for (rank, r) in results.iter().enumerate() {
        let canon = canonical(&r.url);
        let host = host_of(&r.url);
        let title_key = r.title.clone().unwrap_or_default().to_lowercase();
        let head: String = r.content.clone().unwrap_or_default().chars().take(200).collect::<String>().to_lowercase();
        // Canonical-URL duplicates collapse everywhere (keep the richer copy);
        // title/head duplicates only within one host, so independent sources
        // with the same headline still corroborate each other.
        if let Some(existing) = kept.iter_mut().find(|(_, _, k)| canonical(&k.url) == canon) {
            removed += 1;
            let richer = r.content.as_ref().map_or(0, |c| c.len())
                > existing.2.content.as_ref().map_or(0, |c| c.len());
            if richer {
                existing.2 = r.clone();
            }
            continue;
        }
        let same_host_dupe = kept.iter().any(|(_, _, k)| {
            host_of(&k.url) == host
                && ((!title_key.is_empty() && k.title.clone().unwrap_or_default().to_lowercase() == title_key)
                    || (head.len() >= 80
                        && k.content.clone().unwrap_or_default().chars().take(200).collect::<String>().to_lowercase() == head))
        });
        if same_host_dupe {
            removed += 1;
            continue;
        }
        kept.push((score(query, &terms, rank, r), rank, r.clone()));
    }
    for (_, _, item) in kept.iter_mut() {
        if let Some(c) = &item.content.clone() {
            item.content = Some(trim_snippet(c, &terms)).filter(|c| !c.is_empty());
        }
    }
    kept.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let limit = limit.clamp(1, 8);
    let mut out: Vec<SearchResult> = Vec::new();
    let mut deferred: Vec<SearchResult> = Vec::new();
    for (_, _, item) in kept {
        let host = host_of(&item.url);
        if out.iter().filter(|r| host_of(&r.url) == host).count() >= DOMAIN_CAP {
            deferred.push(item);
        } else if out.len() < limit {
            out.push(item);
        }
    }
    for item in deferred {
        if out.len() >= limit { break; }
        out.push(item);
    }
    Shaped { results: out, removed }
}

#[derive(Deserialize)]
struct Input {
    query: String,
    #[serde(default)]
    limit: Option<usize>,
}

pub struct WebSearchTool {
    websearch: Arc<WebSearch>,
}

impl WebSearchTool {
    pub fn new(websearch: Arc<WebSearch>) -> Self {
        Self { websearch }
    }

}

#[async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "websearch"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::ReadOnly }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("websearch", description(), include_str!("../../schemas/websearch.json"))
    }

    fn advertised(&self, ctx: &DefinitionContext) -> bool {
        // Runtime rejection stays in place; this only hides the tool once the turn's rounds are spent.
        !ctx.websearch_disabled && !ctx.research_disabled
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let fallback = format!("Unable to search the web for {}", input.query);
        super::assert(&ctx, "websearch", vec![input.query.clone()], Some(vec!["*".into()]), Some(meta(vec![("query", json!(input.query))])))
            .await
            .map_err(super::perm(fallback.clone()))?;
        let progress = ctx.progress.clone();
        // Disclosure: every provider actually attempted, in order.
        let attempted = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let attempted_sink = attempted.clone();
        let on_provider = move |p: &crate::websearch::ProviderInfo| {
            attempted_sink.lock().unwrap().push(p.id.clone());
            progress(meta(vec![("provider", json!(p.id))]));
        };
        let websearch = ctx.host.websearch().unwrap_or_else(|| self.websearch.clone());
        // Every actual provider attempt (fallbacks included) is admitted by the host's research
        // policy; its default implementation allows everything when no policy is active.
        let attempts: Arc<dyn crate::research::AttemptAdmission> = Arc::new(crate::research::HostAttemptAdmission::new(
            ctx.host.clone(),
            ctx.session_id.clone(),
            ctx.call_id.clone(),
        ));
        // No consent/selection step: unconfigured search is automatic and
        // keyless, with fallback across providers inside the service.
        let result = websearch
            .query_with_attempts(&input.query, None, Some(&ctx.session_id), &on_provider, Some(attempts))
            .await;
        let response = match result {
            Ok(response) => response,
            Err(WebSearchError::Request { provider_id, error }) => {
                let attempted = attempted.lock().unwrap().clone();
                let (message, metadata) = request_failure(&provider_id, &error, &fallback, &attempted);
                return Err(ToolError::caused_by(message.clone(), message).with_metadata(metadata));
            }
            // Disabled, or ProviderRequired when no provider is visible
            // (none registered, or deny-all withheld every one): explicit
            // fail-fast, no generic fallback arm.
            Err(error) => {
                let message = unavailable_message(&error).expect("non-request error");
                return Err(ToolError::caused_by(message.clone(), message));
            }
        };
        let limit = input.limit.unwrap_or(DEFAULT_LIMIT);
        let shaped = shape(&input.query, &response.results, limit);
        let attempted = attempted.lock().unwrap().clone();
        Ok(ToolResult::text(render_shaped(&shaped))
            .with_output(structured(&shaped.results))
            .with_metadata(meta(vec![("provider", json!(response.provider_id)), ("attempted", json!(attempted))])))
    }
}

/// Model-facing message and metadata for a provider request failure. The provider's
/// diagnostic is summarized by its typed kind; only provider id, attempted ids,
/// kind and status are published. The wording stays generic ("Web search
/// failed"): the tool cannot prove the whole chain was exhausted — fallback
/// may be disabled, attempts capped, or providers cooling down.
fn request_failure(
    provider_id: &str,
    error: &ProviderError,
    fallback: &str,
    attempted: &[String],
) -> (String, rally_schema::Metadata) {
    let message = match (error.kind, error.status) {
        (ProviderErrorKind::RateLimited, _) => "Web search rate limited".to_string(),
        (ProviderErrorKind::Authentication, Some(status)) => {
            format!("Web search authentication failed (HTTP {status})")
        }
        (ProviderErrorKind::Authentication, None) => "Web search authentication failed".to_string(),
        (ProviderErrorKind::AnonymousUnavailable, _) => "Web search is unavailable without an API key".to_string(),
        (ProviderErrorKind::QuotaExceeded, _) => "Web search quota exceeded".to_string(),
        (ProviderErrorKind::Admission, _) => format!("Web search attempt limit reached: {}", error.message),
        (ProviderErrorKind::Transport | ProviderErrorKind::Timeout, _) => {
            "Web search request failed (transport)".to_string()
        }
        (_, Some(429)) => "Web search rate limited (HTTP 429)".to_string(),
        (_, Some(401)) => "Web search authentication failed (HTTP 401)".to_string(),
        (_, Some(status)) => format!("Web search request failed (HTTP {status})"),
        _ => fallback.to_string(),
    };
    let message = if error.kind == ProviderErrorKind::Admission {
        fail_fast(&message)
    } else {
        fail_fast(&format!("Web search failed ({message})"))
    };
    let mut metadata = meta(vec![
        ("provider", json!(provider_id)),
        ("attempted", json!(attempted)),
        ("kind", json!(error.kind.as_str())),
    ]);
    if let Some(status) = error.status {
        metadata.insert("status".into(), json!(status));
    }
    (message, metadata)
}

/// The structured output (2.3.1, #64471): the results, flat; the provider stays in the metadata.
fn structured(results: &[SearchResult]) -> Value {
    Value::Array(
        results
            .iter()
            .map(|hit| {
                let mut item = serde_json::Map::new();
                item.insert("url".into(), json!(hit.url));
                if let Some(title) = &hit.title {
                    item.insert("title".into(), json!(title));
                }
                if let Some(content) = &hit.content {
                    item.insert("content".into(), json!(content));
                }
                if let Some(published) = hit.published {
                    item.insert("published".into(), json!(published));
                }
                Value::Object(item)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tool-websearch.test.ts "returns flat results and keeps the provider in metadata" (2.3.1, #64471).
    #[test]
    fn flat_structured_output() {
        assert_eq!(structured(&[]), json!([]));
        let results = vec![
            SearchResult { url: "https://effect.website".into(), title: Some("Effect".into()), content: Some("parallel results".into()), published: Some(1_784_937_600_000) },
            SearchResult { url: "https://b".into(), title: None, content: None, published: None },
        ];
        assert_eq!(
            serde_json::to_string(&structured(&results)).unwrap(),
            r#"[{"url":"https://effect.website","title":"Effect","content":"parallel results","published":1784937600000},{"url":"https://b"}]"#
        );
    }

    #[test]
    fn request_failure_hides_provider_diagnostics_from_message_and_metadata() {
        let error =
            ProviderError::with_kind(ProviderErrorKind::Authentication, "Invalid API key fc-private-value");
        let (message, metadata) = request_failure("exa", &error, "Unable to search the web for q", &["exa".into()]);
        assert!(
            message.starts_with("Web search failed (Web search authentication failed). Do not retry"),
            "{message}"
        );
        assert!(!message.contains("all available"), "must not claim chain exhausted: {message}");
        assert!(message.contains("optional API key in Settings") && message.contains("known information"), "{message}");
        assert!(!message.contains("fc-private-value"), "{message}");
        let rendered = serde_json::to_string(&metadata).unwrap();
        assert!(rendered.contains("\"kind\":\"authentication\""), "{rendered}");
        assert!(rendered.contains("\"provider\":\"exa\""), "{rendered}");
        assert!(!rendered.contains("fc-private-value"), "{rendered}");
    }

    #[test]
    fn description_says_search_is_automatic_keyless_with_fail_fast() {
        let d = description();
        assert!(d.contains("automatically with no setup"), "{d}");
        for name in ["Parallel", "Exa", "Tavily", "TinyFish", "Firecrawl"] {
            assert!(d.contains(name), "description must name {name}: {d}");
        }
        assert!(d.contains("pinned provider is a preference"), "{d}");
        assert!(d.contains("do not invent results"), "{d}");
        assert!(!d.contains("configure a search integration"), "{d}");
    }

    // ---- Behavioural tests: real `execute()` calls. Unconfigured search
    // is automatic/keyless (no consent form); failures assert the
    // model-visible session error, not just the tool description. ----

    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::host::{FormRequest, FormResponse, PermissionError, PermissionRequest, ToolHost};
    use crate::tool::{ToolConfig, ToolContext};
    use crate::websearch::{ProviderInfo, SearchProvider, Selection, WebSearchStore};

    #[derive(Default)]
    struct FakeStore {
        kv: Mutex<HashMap<String, Value>>,
    }

    #[async_trait]
    impl WebSearchStore for FakeStore {
        async fn kv_get(&self, key: &str) -> Option<Value> {
            self.kv.lock().unwrap().get(key).cloned()
        }
        async fn kv_set(&self, key: &str, value: Value) {
            self.kv.lock().unwrap().insert(key.into(), value);
        }
        async fn kv_remove(&self, key: &str) {
            self.kv.lock().unwrap().remove(key);
        }
        async fn api_key(&self, _integration_id: &str) -> Option<String> {
            None
        }
    }

    struct FakeProvider {
        id: &'static str,
        failure: Option<ProviderErrorKind>,
        calls: AtomicUsize,
    }

    impl FakeProvider {
        fn ok(id: &'static str) -> Arc<Self> {
            Arc::new(Self { id, failure: None, calls: AtomicUsize::new(0) })
        }
        fn failing(id: &'static str, kind: ProviderErrorKind) -> Arc<Self> {
            Arc::new(Self { id, failure: Some(kind), calls: AtomicUsize::new(0) })
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl SearchProvider for FakeProvider {
        fn info(&self) -> ProviderInfo {
            ProviderInfo { id: self.id.into(), name: self.id.into() }
        }
        fn is_builtin(&self) -> bool {
            matches!(self.id, "parallel" | "exa" | "tavily" | "tinyfish" | "firecrawl")
        }
        async fn execute(&self, _query: &str) -> Result<Vec<SearchResult>, ProviderError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(kind) = self.failure {
                return Err(ProviderError::with_kind(kind, "provider failed"));
            }
            Ok(vec![SearchResult {
                url: format!("https://{}.example.com", self.id),
                title: Some("hit".into()),
                content: Some("nara test result".into()),
                published: None,
            }])
        }
    }

    #[derive(Default)]
    struct FakeHost {
        form_calls: AtomicUsize,
    }

    #[async_trait]
    impl ToolHost for FakeHost {
        async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
            Ok(())
        }
        async fn ask_form(&self, _request: FormRequest) -> Result<FormResponse, String> {
            self.form_calls.fetch_add(1, Ordering::SeqCst);
            Ok(FormResponse::Cancelled { message: None })
        }
    }

    fn service_with_provider() -> (Arc<WebSearch>, Arc<FakeProvider>) {
        let service = Arc::new(WebSearch::empty(Arc::new(FakeStore::default())));
        let provider = FakeProvider::ok("exa");
        service.add_provider(provider.clone());
        (service, provider)
    }

    async fn run(service: Arc<WebSearch>, host: Arc<FakeHost>) -> Result<ToolResult, ToolError> {
        let dir = std::env::temp_dir();
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global.bin = dir.join(".bin");
        global.home = dir.join(".home");
        let ctx = ToolContext {
            session_id: "ses_test".into(),
            message_id: "msg_test".into(),
            call_id: "call_1".into(),
            agent: "build".into(),
            directory: dir.clone(),
            worktree: dir,
            project_id: "prj".into(),
            workspace_id: None,
            global: Arc::new(global),
            cancel: tokio_util::sync::CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: Arc::new(ToolConfig::default()),
            host,
        };
        WebSearchTool::new(service).execute(json!({"query": "nara test"}), ctx).await
    }

    async fn run_err(service: Arc<WebSearch>, host: Arc<FakeHost>) -> ToolError {
        run(service, host).await.unwrap_err()
    }

    fn assert_fail_fast(error: &ToolError, needle: &str) {
        let session = error.to_session_error().message;
        for text in [&error.message, &session] {
            assert!(text.contains(needle), "{text}");
            assert!(text.contains("Do not retry"), "{text}");
            assert!(text.contains("invent"), "{text}");
            assert!(text.contains("Settings"), "{text}");
            assert!(text.contains("known information"), "{text}");
            assert!(!text.contains("Unable to search"), "generic fallback leaked: {text}");
        }
    }

    #[tokio::test]
    async fn unconfigured_search_runs_automatically_without_asking() {
        // No config/KV selection and no API key: the query just runs.
        let (service, provider) = service_with_provider();
        let host = Arc::new(FakeHost::default());
        let result = run(service, host.clone()).await.unwrap();
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0, "auto search must not ask for consent");
        assert_eq!(provider.calls(), 1);
        assert!(format!("{:?}", result.content).contains("exa.example.com"), "{:?}", result.content);
    }

    #[tokio::test]
    async fn unconfigured_search_falls_back_without_asking() {
        // Keyless order tries Parallel before Exa; a rate limit there must
        // fall back instead of failing or asking.
        let service = Arc::new(WebSearch::empty(Arc::new(FakeStore::default())));
        let exa = FakeProvider::ok("exa");
        let parallel = FakeProvider::failing("parallel", ProviderErrorKind::RateLimited);
        service.add_provider(exa.clone());
        service.add_provider(parallel.clone());
        let host = Arc::new(FakeHost::default());
        let result = run(service, host.clone()).await.unwrap();
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0);
        assert_eq!((parallel.calls(), exa.calls()), (1, 1));
        let metadata = format!("{:?}", result.metadata);
        assert!(metadata.contains("exa"), "{metadata}");
        assert!(metadata.contains("attempted") && metadata.contains("parallel"), "{metadata}");
    }

    #[tokio::test]
    async fn providers_failing_fails_fast_without_asking() {
        let service = Arc::new(WebSearch::empty(Arc::new(FakeStore::default())));
        service.add_provider(FakeProvider::failing("exa", ProviderErrorKind::Timeout));
        service.add_provider(FakeProvider::failing("parallel", ProviderErrorKind::RateLimited));
        let host = Arc::new(FakeHost::default());
        let error = run_err(service, host.clone()).await;
        assert_fail_fast(&error, "Web search failed");
        assert!(!error.message.contains("all available"), "{}", error.message);
        assert!(error.message.contains("optional API key in Settings"), "{}", error.message);
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn disabled_selection_fails_fast() {
        let (service, provider) = service_with_provider();
        service.set_config_selection(Some(Selection::Disabled));
        let host = Arc::new(FakeHost::default());
        let error = run_err(service, host.clone()).await;
        assert_fail_fast(&error, "Web search is disabled");
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0);
        assert_eq!(provider.calls(), 0);
    }

    #[tokio::test]
    async fn empty_registry_fails_fast_without_asking() {
        let service = Arc::new(WebSearch::empty(Arc::new(FakeStore::default())));
        let host = Arc::new(FakeHost::default());
        let error = run_err(service, host.clone()).await;
        assert_fail_fast(&error, "no search providers are visible");
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0, "nothing visible: must not ask");
    }

    #[tokio::test]
    async fn deny_all_fails_fast_without_asking() {
        let (service, provider) = service_with_provider();
        service.set_deny(Some(Arc::new(|_: &str| true)));
        let host = Arc::new(FakeHost::default());
        let error = run_err(service, host.clone()).await;
        assert_fail_fast(&error, "no search providers are visible");
        assert_eq!(host.form_calls.load(Ordering::SeqCst), 0, "deny-all: must not ask");
        assert_eq!(provider.calls(), 0);
    }

    #[test]
    fn content_format() {
        assert_eq!(to_model_content("q", &[], DEFAULT_LIMIT), NO_RESULTS);
        let results = vec![
            SearchResult { url: "https://a".into(), title: Some("A".into()), content: Some("body".into()), published: Some(0) },
            SearchResult { url: "https://b".into(), title: None, content: None, published: Some(1_700_000_000_000) },
        ];
        let text = to_model_content("body", &results, DEFAULT_LIMIT);
        assert!(text.contains("## [A](https://a)"), "{text}");
        assert!(text.contains("body"), "{text}");
        assert!(text.contains("Published: 2023-11-14"), "{text}");
        assert!(description().contains("The current year is "));
    }
    #[test]
    fn shape_dedupes_caps_domain_and_trims() {
        let long = "Filler sentence about cooking. ".repeat(40)
            + "The rust borrow checker prevents data races at compile time. "
            + &"More filler about gardening. ".repeat(40);
        let mk = |url: &str, title: &str, content: &str| SearchResult {
            url: url.into(), title: Some(title.into()), content: Some(content.into()), published: None,
        };
        let results = vec![
            mk("https://blog.example.com/rust?utm_source=x", "Rust tips", &long),
            mk("https://www.blog.example.com/rust/", "Rust tips copy", "other"),
            mk("https://docs.rust-lang.org/book", "The Rust Book borrow checker", "borrow checker ownership"),
            mk("https://blog.example.com/other", "Another", "borrow checker"),
            mk("https://blog.example.com/third", "Third", "borrow checker"),
        ];
        let shaped = shape("rust borrow checker", &results, 6);
        assert_eq!(shaped.removed, 1);
        assert_eq!(shaped.results[0].url, "https://docs.rust-lang.org/book");
        assert!(shaped.results.iter().filter(|r| r.url.contains("blog.example.com")).count() <= 3);
        let first_blog = shaped.results.iter().find(|r| r.url.contains("blog.example.com/rust")).unwrap();
        let snippet = first_blog.content.clone().unwrap();
        assert!(snippet.chars().count() <= SNIPPET_CHARS + 1, "{}", snippet.len());
        assert!(snippet.contains("borrow checker prevents data races"), "{snippet}");
    }
    #[test]
    fn shape_keeps_independent_same_title_and_handles_operators() {
        let mk = |url: &str, title: &str, content: &str| SearchResult {
            url: url.into(), title: Some(title.into()), content: Some(content.into()), published: None,
        };
        let results = vec![
            mk("https://a.example.com/x", "Introduction", "tokio runtime basics"),
            mk("https://b.example.com/y", "Introduction", "tokio runtime basics"),
            mk("https://c.example.com/z", "Async guide", "async tokio deep dive"),
        ];
        let shaped = shape("site:docs.rs tokio -async", &results, 6);
        assert_eq!(shaped.results.len(), 3, "cross-domain same title must survive");
        assert_eq!(shaped.results[2].url, "https://c.example.com/z", "excluded term must demote");
        // No-match snippet fills the budget instead of collapsing to one sentence.
        let long = "Short intro. ".to_string() + &"A longer unrelated sentence with useful numbers 42 and context. ".repeat(20);
        let trimmed = trim_snippet(&long, &terms("quantum chromodynamics"));
        assert!(trimmed.chars().count() > 400, "{}", trimmed.len());
    }
}
