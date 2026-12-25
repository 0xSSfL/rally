//! Shared research admission and evidence contracts for web search and fetch.
//!
//! A research operation is the *actual* operation a call performs, resolved after plugin
//! aliases and nested Code Mode dispatch, not the surface name a model emitted. Core owns the
//! durable admission journal and implements [`ToolHost`](crate::host::ToolHost)'s research
//! methods; the web search service charges every provider attempt through
//! [`AttemptAdmission`]; the fetch tool consults [`ToolHost::research_inline_budget`] and
//! attaches [`ResearchMetadata`] to its result.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// The actual research operation behind a resolved tool name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchOperation {
    Search,
    Fetch,
}

impl ResearchOperation {
    /// Classify a *resolved* tool name: callers pass the name after `tool.execute.before`
    /// rewrites and after nested Code Mode dispatch, so an alias counts as the operation it runs.
    pub fn from_tool_name(name: &str) -> Option<Self> {
        match name {
            "websearch" => Some(Self::Search),
            "webfetch" => Some(Self::Fetch),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Fetch => "fetch",
        }
    }
}

/// What a resolved call does for research accounting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResearchDispatch {
    /// Not research: no admission and no evidence ledger.
    None,
    /// A local read of stored research evidence (a source follow-up or a listing). Its inline
    /// evidence is bounded by the round budget, but it consumes no network attempt or round.
    Local(ResearchOperation),
    /// An actual network research operation.
    Network(ResearchOperation),
}

impl ResearchDispatch {
    /// The default classification of a resolved name.
    pub fn from_tool_name(name: &str) -> Self {
        match ResearchOperation::from_tool_name(name) {
            Some(operation) => Self::Network(operation),
            None => Self::None,
        }
    }

    /// The operation this dispatch belongs to, local or network.
    pub fn operation(self) -> Option<ResearchOperation> {
        match self {
            Self::None => None,
            Self::Local(operation) | Self::Network(operation) => Some(operation),
        }
    }

    pub fn is_research(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn is_network(self) -> bool {
        matches!(self, Self::Network(_))
    }
}

/// Stable reason codes for a call that was not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchLimit {
    /// The response's search allowance is spent.
    RoundSearches,
    /// The response's fetch allowance is spent.
    RoundFetches,
    /// The logical human turn's feedback-round allowance is spent.
    TurnRounds,
    /// The logical human turn's actual provider-attempt allowance is spent.
    TurnAttempts,
    /// The logical human turn's in-flight ceiling is spent and the wait was cancelled.
    Concurrency,
    /// The call was cancelled before it started.
    Cancelled,
    /// The call ID was already delivered (a retry or replay): its recorded outcome stands.
    Replayed,
    /// The provider is known unavailable (authentication or keyless refusal).
    Unavailable,
    /// The durable research journal could not be read or written: admission fails closed.
    JournalUnavailable,
}

impl ResearchLimit {
    pub fn code(self) -> &'static str {
        match self {
            Self::RoundSearches => "research.round_searches",
            Self::RoundFetches => "research.round_fetches",
            Self::TurnRounds => "research.turn_rounds",
            Self::TurnAttempts => "research.turn_attempts",
            Self::Concurrency => "research.concurrency",
            Self::Cancelled => "research.cancelled",
            Self::Replayed => "research.replayed",
            Self::Unavailable => "research.provider_unavailable",
            Self::JournalUnavailable => "research.journal_unavailable",
        }
    }

    /// The terminal session-error kind: a per-response limit is `research.round_limit`, while a
    /// turn-wide or call-identity reason keeps its own kind.
    pub fn error_kind(self) -> &'static str {
        match self {
            Self::TurnRounds | Self::TurnAttempts | Self::Replayed => "research.turn_limit",
            Self::Cancelled => "research.cancelled",
            Self::Unavailable => "research.provider_unavailable",
            Self::JournalUnavailable => "research.unavailable",
            Self::RoundSearches | Self::RoundFetches | Self::Concurrency => "research.round_limit",
        }
    }

    /// The model-visible terminal outcome. It states that nothing ran and what to do instead; it
    /// is never an empty success.
    pub fn message(self, operation: ResearchOperation) -> String {
        format!(
            "The {} was not executed ({}). Assess the completed research results already returned before reissuing it.",
            operation.as_str(),
            self.code()
        )
    }
}

/// Outcome metadata attached to a non-admitted call: an explicit disposition, never an empty
/// success and never an omitted ID.
pub fn not_executed_metadata(limit: ResearchLimit, operation: Option<ResearchOperation>) -> rally_schema::Metadata {
    let mut metadata = rally_schema::Metadata::new();
    metadata.insert(
        ResearchMetadata::KEY.into(),
        serde_json::json!({
            "disposition": "not_executed",
            "limit": limit.code(),
            "operation": operation.map(ResearchOperation::as_str),
        }),
    );
    metadata
}

/// Releases a reserved research slot when dropped, on success, error, cancellation or panic.
#[must_use]
pub struct ResearchPermit {
    release: Option<Box<dyn FnOnce() + Send + 'static>>,
}

impl ResearchPermit {
    /// A permit that reserves nothing (no policy is active).
    pub fn unbounded() -> Self {
        Self { release: None }
    }

    /// A permit whose drop runs `release` (for example dropping a semaphore permit).
    pub fn on_release(release: impl FnOnce() + Send + 'static) -> Self {
        Self { release: Some(Box::new(release)) }
    }
}

impl Drop for ResearchPermit {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl std::fmt::Debug for ResearchPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResearchPermit").field("reserved", &self.release.is_some()).finish()
    }
}

/// The provider-attempt permit name task1's web search service consumes.
pub type AttemptPermit = ResearchPermit;

/// One actual provider request about to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttemptContext {
    pub provider_id: String,
    pub provider_name: String,
    /// 1-based across the logical query, fallbacks included.
    pub attempt: u32,
    /// This provider is not the one initially selected.
    pub fallback: bool,
    /// Kind name of the previous failure, when this attempt follows one.
    pub previous: Option<String>,
}

/// One actual provider request in a call's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAttempt {
    pub session_id: String,
    pub call_id: String,
    pub context: AttemptContext,
}

/// Admission of one actual provider request.
#[async_trait]
pub trait AttemptAdmission: Send + Sync {
    async fn admit(&self, context: AttemptContext) -> AttemptDecision;
}

/// The decision for one provider attempt.
pub enum AttemptDecision {
    /// Run it, holding the permit until the request settles.
    Allow(AttemptPermit),
    /// Send no request.
    Deny { reason: String },
}

impl AttemptDecision {
    /// Admit without a bound.
    pub fn allow_unbounded() -> Self {
        Self::Allow(ResearchPermit::unbounded())
    }
}

impl std::fmt::Debug for AttemptDecision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Allow(_) => f.write_str("Allow(..)"),
            Self::Deny { reason } => f.debug_struct("Deny").field("reason", reason).finish(),
        }
    }
}

/// One research call proposed by a model response, in provider call order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchCall {
    pub session_id: String,
    /// The assistant message (response) that proposed the call.
    pub message_id: String,
    pub call_id: String,
    pub operation: ResearchOperation,
}

/// Per-feedback-round admission, applied in provider call order before execution is scheduled.
#[async_trait]
pub trait ResearchCallGate: Send + Sync {
    async fn admit(&self, call: ResearchCall) -> ResearchCallDecision;
}

/// The outcome of round admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResearchCallDecision {
    Admitted,
    Deferred { limit: ResearchLimit, detail: String },
}

impl ResearchCallDecision {
    pub fn deferred(limit: ResearchLimit, detail: impl Into<String>) -> Self {
        Self::Deferred { limit, detail: detail.into() }
    }
}

/// One actual search/fetch operation asking for admission, after aliases and nesting resolved it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchRequest {
    pub session_id: String,
    pub message_id: String,
    pub call_id: String,
    pub operation: ResearchOperation,
    /// A local evidence read: reserve the round's inline share, but no network attempt or round.
    pub local: bool,
}

/// One actual network request at the transport boundary: a URL fetch performed by `webfetch` or
/// by Code Mode's `fetch` extension. Local source/list reads never reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportRequest {
    pub session_id: String,
    pub call_id: String,
    pub operation: ResearchOperation,
    /// The URL the request is for (fragment stripped).
    pub url: String,
}

/// One outermost, model-visible publication asking for aggregate evidence budget. Code Mode's
/// `execute` result is the publication point for everything a program derived from nested
/// research, including plugin rewrites of that result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchPublication {
    pub session_id: String,
    pub message_id: String,
    pub call_id: String,
    pub inline_bytes: usize,
}

/// The explicit notice that replaces an over-budget publication: it names the loss, states that
/// nothing partial was published, and gives the recovery routes. It is never an empty success,
/// an empty JSON array, or a truncated JSON document.
pub fn publication_omission(omitted: usize) -> String {
    format!(
        "[research evidence omitted: {omitted} bytes over this turn's aggregate inline budget; no partial evidence was published. Recover exact evidence with listSources and webfetch by sourceID and range, or reissue a narrower request with a new call ID.]"
    )
}

/// Actual-operation admission: the permit bounds this operation until it settles.
#[derive(Debug)]
pub enum ResearchAdmission {
    Admitted(ResearchPermit),
    Deferred { limit: ResearchLimit, detail: String },
}

impl ResearchAdmission {
    pub fn admitted() -> Self {
        Self::Admitted(ResearchPermit::unbounded())
    }

    pub fn deferred(limit: ResearchLimit, detail: impl Into<String>) -> Self {
        Self::Deferred { limit, detail: detail.into() }
    }
}

/// A research result asking for inline evidence budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRequest {
    pub session_id: String,
    pub call_id: String,
    pub operation: ResearchOperation,
    /// Bytes the tool wants to publish inline.
    pub inline_bytes: usize,
    /// Compact source provenance from the result metadata, when it has one.
    pub source: Option<ResearchSource>,
}

/// How many inline bytes the round grants this result. `envelope` is the separate, bounded
/// allowance for mandatory text (source ID, header, omission notice) that must never be counted
/// as evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvidenceGrant {
    pub granted: usize,
    /// Mandatory envelope bytes granted beyond the evidence share.
    pub envelope: usize,
    /// No research policy is active: keep everything.
    pub unbounded: bool,
}

impl EvidenceGrant {
    pub fn unbounded() -> Self {
        Self { granted: usize::MAX, envelope: 0, unbounded: true }
    }

    pub fn bounded(granted: usize) -> Self {
        Self { granted, envelope: 0, unbounded: false }
    }

    pub fn bounded_with_envelope(granted: usize, envelope: usize) -> Self {
        Self { granted, envelope, unbounded: false }
    }
}

/// Mandatory per-call envelope (header, source ID, omission notice) allowed beyond the round's
/// evidence share. B bounds evidence; the envelope has this separate fixed bound.
pub const ENVELOPE_BYTES_PER_CALL: usize = 512;

/// How an admitted call ended, recorded exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchOutcome {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

/// The terminal settlement of one admitted call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchSettlement {
    pub session_id: String,
    pub call_id: String,
    pub outcome: ResearchOutcome,
}

/// Compact source provenance carried by a research tool result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchSource {
    #[serde(rename = "sourceID")]
    pub source_id: String,
    #[serde(rename = "requestedURL", default)]
    pub requested_url: String,
    #[serde(rename = "finalURL", default)]
    pub final_url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub edition: Option<String>,
    #[serde(rename = "sourceBytes", default)]
    pub source_bytes: u64,
    #[serde(rename = "fetchedAt", default)]
    pub fetched_at: u64,
    /// The redirect targets that were followed, in order: the original URL is `requested_url`
    /// and is not repeated here; the final URL is included when it redirected. Empty when the
    /// request was not redirected.
    #[serde(default)]
    pub redirects: Vec<String>,
}

/// A source range: byte offsets and, when known, line numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRange {
    pub start: u64,
    pub end: u64,
    #[serde(rename = "lineStart", default)]
    pub line_start: Option<u64>,
    #[serde(rename = "lineEnd", default)]
    pub line_end: Option<u64>,
}

/// The compact research metadata a search/fetch result attaches under [`ResearchMetadata::KEY`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchMetadata {
    #[serde(rename = "sourceID", default)]
    pub source_id: Option<String>,
    #[serde(rename = "requestedURL", default)]
    pub requested_url: Option<String>,
    #[serde(rename = "finalURL", default)]
    pub final_url: Option<String>,
    #[serde(rename = "sourceBytes", default)]
    pub source_bytes: Option<u64>,
    #[serde(rename = "inlineBytes", default)]
    pub inline_bytes: Option<u64>,
    #[serde(rename = "omittedBytes", default)]
    pub omitted_bytes: Option<u64>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(rename = "contentType", default)]
    pub content_type: Option<String>,
    #[serde(rename = "fetchedAt", default)]
    pub fetched_at: Option<u64>,
    /// Bytes of the result's mandatory prefix (header, source ID) before evidence begins.
    #[serde(rename = "envelopeBytes", default)]
    pub envelope_bytes: Option<u64>,
    /// The redirect targets that were followed, in order (the requested URL excluded, the final
    /// URL included when redirected).
    #[serde(default)]
    pub redirects: Option<Vec<String>>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub edition: Option<String>,
    #[serde(default)]
    pub range: Option<ResearchRange>,
    #[serde(default)]
    pub passages: Option<Vec<ResearchRange>>,
}

impl ResearchMetadata {
    /// Metadata key carrying this record.
    pub const KEY: &'static str = "research";

    /// Decode the record from a tool result's metadata. Unknown fields are ignored so a newer
    /// tool can add provenance without a core change.
    pub fn from_metadata(metadata: &rally_schema::Metadata) -> Option<Self> {
        serde_json::from_value(metadata.get(Self::KEY)?.clone()).ok()
    }

    /// The compact source this result refers to, when it names one.
    pub fn source(&self) -> Option<ResearchSource> {
        Some(ResearchSource {
            source_id: self.source_id.clone()?,
            requested_url: self.requested_url.clone().unwrap_or_default(),
            final_url: self.final_url.clone(),
            title: self.title.clone(),
            edition: self.edition.clone(),
            source_bytes: self.source_bytes.unwrap_or(0),
            fetched_at: self.fetched_at.unwrap_or(0),
            redirects: self.redirects.clone().unwrap_or_default(),
        })
    }
}

/// The compact source manifest re-rendered into context after a compaction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchManifest {
    pub turn_id: String,
    pub sources: Vec<ResearchSource>,
    pub omitted_bytes: u64,
}

impl ResearchManifest {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Drop entries whose original or final URL the *current* rules deny. Callers re-run this on
    /// every render: a handle stored earlier is not authority after a policy change.
    pub fn retain_allowed(&mut self, allowed: impl Fn(&ResearchSource) -> bool) {
        self.sources.retain(allowed);
    }

    /// Render at most `max` sources as a checkpoint block the model can act on: exact IDs, URLs
    /// and sizes, plus how to read a range instead of re-fetching.
    pub fn render(&self, max: usize) -> Option<String> {
        if self.sources.is_empty() {
            return None;
        }
        let mut lines = vec![
            "<research-sources>".to_string(),
            "Sources retained from earlier in this turn. The full text is stored; read a range with webfetch by sourceID instead of re-fetching.".to_string(),
        ];
        for source in self.sources.iter().rev().take(max).rev() {
            let edition = source.edition.as_deref().map(|e| format!(" edition={e}")).unwrap_or_default();
            let final_url = source
                .final_url
                .as_deref()
                .filter(|f| *f != source.requested_url.as_str())
                .map(|f| format!(" final={f}"))
                .unwrap_or_default();
            lines.push(format!(
                "- {} {} ({} bytes{}){}",
                source.source_id, source.requested_url, source.source_bytes, edition, final_url
            ));
        }
        if self.sources.len() > max {
            lines.push(format!(
                "- {} older sources omitted from this manifest; use listSources.",
                self.sources.len() - max
            ));
        }
        if self.omitted_bytes > 0 {
            lines.push(format!(
                "Inline evidence omitted: {} bytes. Read exact ranges with webfetch.",
                self.omitted_bytes
            ));
        }
        lines.push("</research-sources>".to_string());
        Some(lines.join("\n"))
    }
}

/// Append the explicit omission marker to a result trimmed by the aggregate inline budget.
pub fn omission_marker(kept: usize, omitted: usize, source: Option<&ResearchSource>) -> String {
    let recovery = match source {
        Some(source) => format!(
            "source {} is stored in full; read it with webfetch ({{\"sourceID\": \"{}\"}}).",
            source.source_id, source.source_id
        ),
        None => "reissue a narrower websearch or webfetch request.".to_string(),
    };
    format!("\n\n[evidence omitted: {omitted} bytes over the round inline budget (inline kept {kept}); {recovery}]")
}

/// Bridges the web search service's attempt hook to a [`ToolHost`](crate::host::ToolHost).
pub struct HostAttemptAdmission {
    host: std::sync::Arc<dyn crate::host::ToolHost>,
    session_id: String,
    call_id: String,
}

impl HostAttemptAdmission {
    pub fn new(host: std::sync::Arc<dyn crate::host::ToolHost>, session_id: impl Into<String>, call_id: impl Into<String>) -> Self {
        Self { host, session_id: session_id.into(), call_id: call_id.into() }
    }
}

#[async_trait]
impl AttemptAdmission for HostAttemptAdmission {
    async fn admit(&self, context: AttemptContext) -> AttemptDecision {
        self.host
            .research_provider_attempt(ProviderAttempt {
                session_id: self.session_id.clone(),
                call_id: self.call_id.clone(),
                context,
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_resolved_names_only() {
        assert_eq!(ResearchOperation::from_tool_name("websearch"), Some(ResearchOperation::Search));
        assert_eq!(ResearchOperation::from_tool_name("webfetch"), Some(ResearchOperation::Fetch));
        assert_eq!(ResearchOperation::from_tool_name("search"), None);
        assert_eq!(ResearchOperation::from_tool_name("execute"), None);
        assert_eq!(ResearchOperation::from_tool_name("bash"), None);
    }

    #[test]
    fn limits_have_distinct_terminal_kinds() {
        assert_eq!(ResearchLimit::RoundSearches.error_kind(), "research.round_limit");
        assert_eq!(ResearchLimit::TurnRounds.error_kind(), "research.turn_limit");
        assert!(ResearchLimit::TurnAttempts.message(ResearchOperation::Search).contains("not executed"));
        assert!(!ResearchLimit::TurnAttempts.message(ResearchOperation::Search).contains("No search results"));
    }

    #[test]
    fn metadata_round_trips_compact_source() {
        let metadata = rally_tools_metadata(json!({
            "sourceID": "src_abc",
            "requestedURL": "https://example.com/a",
            "finalURL": "https://example.com/b",
            "sourceBytes": 12_000,
            "inlineBytes": 900,
            "redirects": ["https://example.com/b"],
            "title": "A title",
            "edition": "1910 Common",
            "range": {"start": 0, "end": 900, "lineStart": 1, "lineEnd": 20}
        }));
        let research = ResearchMetadata::from_metadata(&metadata).unwrap();
        assert_eq!(research.inline_bytes, Some(900));
        let source = research.source().unwrap();
        assert_eq!(source.source_id, "src_abc");
        assert_eq!(source.source_bytes, 12_000);
        assert_eq!(source.redirects, vec!["https://example.com/b".to_string()]);
        assert_eq!(source.edition.as_deref(), Some("1910 Common"));
        assert_eq!(research.range.unwrap().line_end, Some(20));
    }

    fn rally_tools_metadata(value: serde_json::Value) -> rally_schema::Metadata {
        let mut metadata = rally_schema::Metadata::new();
        metadata.insert(ResearchMetadata::KEY.into(), value);
        metadata
    }

    #[test]
    fn manifest_renders_ids_and_recovery() {
        let manifest = ResearchManifest {
            turn_id: "turn_1".into(),
            sources: vec![
                ResearchSource { source_id: "src_a".into(), requested_url: "https://a".into(), source_bytes: 10, ..Default::default() },
                ResearchSource { source_id: "src_b".into(), requested_url: "https://b".into(), source_bytes: 20, ..Default::default() },
            ],
            omitted_bytes: 7,
        };
        let text = manifest.render(1).unwrap();
        assert!(text.contains("src_b"));
        assert!(!text.contains("src_a"));
        assert!(text.contains("listSources"));
        assert!(text.contains("7 bytes"));
        assert!(ResearchManifest::default().render(1).is_none());
    }
}
