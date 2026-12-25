//! `webfetch` (`core/src/tool/plugin/webfetch.ts`, `core/src/tool/http-body.ts`).
//!
//! Beyond the original URL fetch, this tool retrieves targeted evidence from a
//! source it has already fetched: `section`, `pattern`, `query` and `range`
//! select exact excerpts, and `sourceID` addresses the full retained source for
//! later follow-ups (including after compaction) without any filesystem path.

mod provenance;
mod selection;
pub mod sources;

#[cfg(test)]
mod retrieval_tests;

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use futures::future::BoxFuture;

use crate::host::PermissionError;
use crate::html;
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use selection::{Evidence, LineIndex, SelectError, Span};
use sources::{SourceId, SourceMetadata, SourceStore};

pub const MAX_RESPONSE_BYTES: usize = 5 * 1024 * 1024;
pub const DEFAULT_TIMEOUT_SECONDS: f64 = 30.0;
pub const DESCRIPTION: &str = "Fetch content from an HTTP or HTTPS URL and return it as text, markdown, or HTML. Markdown is the default.\n\nTargeted retrieval: after a fetch, pass section, pattern, query or range to read only the relevant evidence from the stored source, or pass sourceID with range/full/offset/limit to follow up on a source from this session. listSources recovers source handles after compaction. Results keep exact quotations with their byte and line ranges.\n\nUse a more targeted tool when one is available. This tool is read-only.";
const USER_AGENT: &str = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko); compatible; OpenCode-User/1.0; +https://opencode.ai";
/// Ceiling for one targeted retrieval before the shared research budget.
const EVIDENCE_INLINE_BYTES: usize = 12 * 1024;
/// Ceiling for a plain (untargeted) fetch: head + manifest + sourceID recovery
/// instead of dumping up to the generic 50 KB tool cap into context.
const PLAIN_INLINE_BYTES: usize = 16 * 1024;
/// Room kept for the omission/follow-up marker.
const OMISSION_RESERVE: usize = 240;
const MAX_SOURCE_LIST_LINES: usize = 20;
const MIN_INLINE_BUDGET: usize = 256;

pub fn accept_header(format: &str) -> &'static str {
    match format {
        "text" => "text/plain;q=1.0, text/markdown;q=0.9, text/html;q=0.8, */*;q=0.1",
        "html" => "text/html;q=1.0, application/xhtml+xml;q=0.9, text/plain;q=0.8, text/markdown;q=0.7, */*;q=0.1",
        _ => "text/markdown;q=1.0, text/x-markdown;q=0.9, text/plain;q=0.8, text/html;q=0.7, */*;q=0.1",
    }
}

pub fn mime_from(content_type: &str) -> String {
    content_type.split(';').next().unwrap_or("").trim().to_lowercase()
}

pub fn is_image_attachment(mime: &str) -> bool {
    mime.starts_with("image/") && mime != "image/svg+xml" && mime != "image/vnd.fastbidsheet"
}

pub fn is_textual_mime(mime: &str) -> bool {
    crate::mime::is_textual(mime)
}

/// Convert by format when the content type is HTML.
pub fn convert(content: &str, content_type: &str, format: &str) -> String {
    if !content_type.contains("text/html") {
        return content.to_string();
    }
    match format {
        "markdown" => html::convert_html_to_markdown(content),
        "text" => html::extract_text_from_html(content),
        _ => content.to_string(),
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct RangeInput {
    start: usize,
    end: usize,
}

/// The optional retrieval operation of one call. Precedence: range, full,
/// pattern, section, query; with none, a plain page from the start.
#[derive(Debug, Clone, Default)]
struct Retrieval {
    query: Option<String>,
    passages: Option<usize>,
    section: Option<String>,
    pattern: Option<String>,
    range: Option<RangeInput>,
    full: bool,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl Retrieval {
    fn from_input(input: &Input) -> Self {
        Self {
            query: input.query.clone(),
            passages: input.passages,
            section: input.section.clone(),
            pattern: input.pattern.clone(),
            range: input.range,
            full: input.full.unwrap_or(false),
            offset: input.offset,
            limit: input.limit,
        }
    }

    fn targeted(&self) -> bool {
        self.query.is_some()
            || self.section.is_some()
            || self.pattern.is_some()
            || self.range.is_some()
            || self.full
            || self.offset.is_some()
            || self.limit.is_some()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    url: Option<String>,
    #[serde(rename = "sourceID")]
    source_id: Option<String>,
    list_sources: Option<bool>,
    format: Option<String>,
    timeout: Option<f64>,
    query: Option<String>,
    passages: Option<usize>,
    section: Option<String>,
    pattern: Option<String>,
    range: Option<RangeInput>,
    full: Option<bool>,
    offset: Option<usize>,
    limit: Option<usize>,
}

pub struct WebFetchTool {
    http: reqwest::Client,
}

/// `b3`/`traceparent` of a new client span (upstream fetches through Effect's traced HTTP client).
fn trace_headers() -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in rally_util::trace::headers() {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&v) {
            map.insert(k, v);
        }
    }
    map
}

/// Redirects followed before a fetch fails (`MAX_REDIRECTS`).
pub const MAX_REDIRECTS: usize = 10;
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// A fetch failure: a message, a redirect target the permission rules deny, or a
/// transport admission the research policy deferred.
#[derive(Debug)]
enum FetchError {
    Message(String),
    Permission(PermissionError),
    Deferred { limit: crate::research::ResearchLimit, detail: String },
}

impl From<String> for FetchError {
    fn from(message: String) -> Self {
        FetchError::Message(message)
    }
}

/// A completed fetch: body, content type, final URL after redirects, and every
/// redirect target that was deny-checked on the way.
#[derive(Debug)]
struct Fetched {
    body: Vec<u8>,
    content_type: String,
    final_url: String,
    redirects: Vec<String>,
}

/// `assertHttpUrl`: only http(s), and no credentials, since rules match the URL and `https://user@evil.com` would
/// slip past a rule for `https://evil.com/*`.
fn assert_http_url(url: &url::Url) -> Result<(), String> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("URL must use http:// or https://".into());
    }
    if !url.username().is_empty() || url.password().is_some_and(|p| !p.is_empty()) {
        return Err("URL must not include credentials".into());
    }
    Ok(())
}

/// Checks a redirect target against the permission rules (`assertNotDenied`).
type RedirectCheck<'a> = &'a (dyn Fn(String) -> BoxFuture<'static, Result<(), PermissionError>> + Send + Sync);

/// Admits one actual network request at the transport boundary. Local source
/// reads and listings never call it.
type TransportCheck<'a> = &'a (dyn Fn(String) -> BoxFuture<'static, Result<crate::research::ResearchPermit, FetchError>> + Send + Sync);

/// A deny-only check for redirect targets: it never asks, matching the fetch itself.
fn redirect_check(ctx: &ToolContext, metadata: rally_schema::Metadata) -> impl Fn(String) -> BoxFuture<'static, Result<(), PermissionError>> + Send + Sync {
    let ctx = ctx.clone();
    move |url: String| -> BoxFuture<'static, Result<(), PermissionError>> {
        let mut metadata = metadata.clone();
        metadata.insert("url".into(), json!(url));
        let request = ctx.permission("webfetch", vec![url], None, Some(metadata));
        let host = ctx.host.clone();
        Box::pin(async move { host.check_permission(request).await })
    }
}

impl WebFetchTool {
    /// Redirects are followed by the tool, never by the client, so each new URL is checked
    /// against the permission rules first.
    pub fn new() -> Self {
        let http = rally_util::http::client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self { http }
    }

    async fn request(&self, url: &str, format: &str, agent: &str) -> Result<reqwest::Response, String> {
        let response = self
            .http
            .get(url)
            .header("User-Agent", agent)
            .header("Accept", accept_header(format))
            .header("Accept-Language", "en-US,en;q=0.9")
            .headers(trace_headers())
            .send()
            .await
            .map_err(|_| format!("Transport error (GET {url})"))?;
        Ok(response)
    }

    /// `execute`: GET `url`, following up to [`MAX_REDIRECTS`] redirects whose targets the
    /// permission rules don't deny; a non-2xx final response is a status error.
    async fn execute(
        &self,
        check: RedirectCheck<'_>,
        transport: Option<TransportCheck<'_>>,
        url: &str,
        format: &str,
        agent: &str,
    ) -> Result<(reqwest::Response, String, Vec<String>, crate::research::ResearchPermit), (FetchError, bool)> {
        let mut current = url.to_string();
        let mut redirects = 0;
        let mut chain = Vec::new();
        loop {
            // The actual network attempt is admitted here, at the HTTP boundary,
            // never for a cached source read or a listing.
            let permit = match transport {
                Some(transport) => transport(current.clone()).await.map_err(|error| (error, false))?,
                None => crate::research::ResearchPermit::unbounded(),
            };
            let response = self.request(&current, format, agent).await.map_err(|m| (m.into(), false))?;
            let status = response.status().as_u16();
            let location = response.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(location) = location.filter(|_| REDIRECT_STATUSES.contains(&status)) else {
                if !response.status().is_success() {
                    let challenge = status == 403
                        && response.headers().get("cf-mitigated").and_then(|v| v.to_str().ok()) == Some("challenge");
                    let message = format!("StatusCode: non 2xx status code ({status} GET {current})");
                    return Err((message.into(), challenge));
                }
                // The permit is held until the body has been read.
                return Ok((response, current, chain, permit));
            };
            drop(permit);
            if redirects >= MAX_REDIRECTS {
                return Err((format!("Too many redirects (more than {MAX_REDIRECTS})").into(), false));
            }
            let next = match url::Url::parse(&current).and_then(|base| base.join(&location)) {
                Ok(mut next) => {
                    assert_http_url(&next).map_err(|m| (m.into(), false))?;
                    next.set_fragment(None);
                    next.to_string()
                }
                Err(_) => {
                    let message = format!("{} cannot be parsed as a URL.", crate::util::js::quote(&location));
                    return Err((message.into(), false));
                }
            };
            check(next.clone()).await.map_err(|error| (FetchError::Permission(error), false))?;
            chain.push(next.clone());
            current = next;
            redirects += 1;
        }
    }

    async fn fetch(&self, check: RedirectCheck<'_>, transport: Option<TransportCheck<'_>>, url: &str, format: &str) -> Result<Fetched, FetchError> {
        let (response, final_url, redirects, _permit) = match self.execute(check, transport, url, format, USER_AGENT).await {
            Ok(found) => found,
            Err((_, true)) => self.execute(check, transport, url, format, "opencode").await.map_err(|(error, _)| error)?,
            Err((error, false)) => return Err(error),
        };
        let content_type = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mime = mime_from(&content_type);
        if is_image_attachment(&mime) {
            return Err(format!("Unsupported fetched image content type: {mime}").into());
        }
        if !is_textual_mime(&mime) {
            return Err(format!("Unsupported fetched file content type: {mime}").into());
        }
        let too_large = || format!("Response too large (exceeds {MAX_RESPONSE_BYTES} byte limit)");
        if let Some(length) = response.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok()) {
            if length > MAX_RESPONSE_BYTES as u64 {
                return Err(too_large().into());
            }
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| format!("Transport error (GET {url})"))?;
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(too_large().into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Fetched { body, content_type, final_url, redirects })
    }
}

// ---------------------------------------------------------------- selection

/// Selected exact excerpts plus where a bounded page continues.
struct Selected {
    evidences: Vec<Evidence>,
    next: Option<usize>,
}

fn select(text: &str, index: &LineIndex, retrieval: &Retrieval) -> Result<Selected, SelectError> {
    if let Some(range) = retrieval.range {
        let evidence = selection::range(text, index, range.start, range.end)?;
        return Ok(Selected { evidences: vec![evidence], next: None });
    }
    if retrieval.full {
        let page = selection::page(text, index, retrieval.offset.unwrap_or(0), retrieval.limit.unwrap_or(usize::MAX))?;
        return Ok(Selected { evidences: vec![page.evidence], next: page.next });
    }
    if let Some(pattern) = &retrieval.pattern {
        let evidences = selection::pattern(text, index, pattern, retrieval.passages.unwrap_or(selection::MAX_PASSAGES))?;
        return Ok(Selected { evidences, next: None });
    }
    if let Some(section) = &retrieval.section {
        return Ok(Selected { evidences: vec![selection::section(text, index, section)?], next: None });
    }
    if let Some(query) = &retrieval.query {
        let evidences = selection::passages(text, index, query, retrieval.passages.unwrap_or(selection::DEFAULT_PASSAGES))?;
        return Ok(Selected { evidences, next: None });
    }
    let page = selection::page(text, index, retrieval.offset.unwrap_or(0), retrieval.limit.unwrap_or(usize::MAX))?;
    Ok(Selected { evidences: vec![page.evidence], next: page.next })
}

/// What a source looks like to the renderer, whether or not it was persisted.
struct SourceView<'a> {
    id: Option<&'a str>,
    requested_url: &'a str,
    final_url: &'a str,
    source_bytes: usize,
    title: Option<&'a str>,
    edition: Option<&'a str>,
    storage_error: Option<&'a str>,
}

struct Rendered {
    text: String,
    /// Bytes after the mandatory envelope: evidence headers, excerpts and the
    /// trailing continuation notice, charged to the call's evidence share.
    inline_bytes: usize,
    /// Bytes of the mandatory prefix before the first excerpt (source id,
    /// manifest, notices), charged to core's separate envelope bound.
    envelope_bytes: usize,
    omitted_bytes: usize,
    shown: Vec<Span>,
}

/// Core reserves this many mandatory-envelope bytes per call.
const ENVELOPE_LIMIT: usize = 512;
/// Conservative ceiling for one evidence header line.
const EVIDENCE_HEADER_BYTES: usize = 256;

/// End offset that keeps at most `max_lines` lines of `text[start..span_end]`.
fn end_for_lines(text: &str, start: usize, span_end: usize, max_lines: usize) -> usize {
    if max_lines == 0 {
        return start;
    }
    let mut breaks = 0;
    for (index, _) in text[start..span_end].match_indices('\n') {
        breaks += 1;
        if breaks >= max_lines {
            return start + index;
        }
    }
    span_end
}

fn one_line(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn manifest_line(source: &SourceView<'_>) -> String {
    let requested = one_line(source.requested_url, 300);
    let mut line = match source.id {
        Some(id) => format!("[source {id} · {} B · {requested}", source.source_bytes),
        None => format!("[source not stored · {} B · {requested}", source.source_bytes),
    };
    if source.final_url != source.requested_url {
        line.push_str(" -> ");
        line.push_str(&one_line(source.final_url, 300));
    }
    if let Some(title) = source.title {
        line.push_str(&format!(" · \"{}\"", one_line(title, 120)));
    }
    if let Some(edition) = source.edition {
        line.push_str(&format!(" · edition: {}", one_line(edition, 80)));
    }
    if let Some(error) = source.storage_error {
        line.push_str(&format!(" · storage: {}", one_line(error, 160)));
    }
    line.push_str("]\n");
    line
}

/// Render the manifest and as much exact evidence as `budget` allows.
///
/// Invariants: `text.len() == envelope_bytes + inline_bytes`, the envelope is
/// at most [`ENVELOPE_LIMIT`], and the evidence is at most `budget`. The
/// envelope always keeps the source id and the omission/follow-up marker.
fn render(
    text: &str,
    index: &LineIndex,
    source: &SourceView<'_>,
    selected: Option<&Selected>,
    no_match: Option<&str>,
    budget: usize,
    max_lines: usize,
) -> Rendered {
    let mut evidence_text = String::new();
    let mut shown: Vec<Span> = Vec::new();
    let mut next = selected.and_then(|s| s.next);
    if budget > 0 {
        if let Some(selected) = selected {
            for evidence in &selected.evidences {
                let remaining_lines = max_lines.saturating_sub(evidence_text.lines().count() + 1);
                if remaining_lines == 0 {
                    break;
                }
                let reserve = OMISSION_RESERVE.min(budget.saturating_sub(evidence_text.len()));
                if evidence_text.len() + EVIDENCE_HEADER_BYTES + reserve + 64 > budget {
                    break;
                }
                let available = budget - evidence_text.len() - EVIDENCE_HEADER_BYTES - reserve;
                let (start, mut end, mut partial) = window_for(text, evidence, available);
                let line_end = end_for_lines(text, start, end, remaining_lines);
                if line_end < end {
                    end = line_end;
                    partial = true;
                }
                if end <= start {
                    break;
                }
                let header = evidence_header(evidence, start, end, index.lines(Span { start, end }), partial);
                evidence_text.push_str(&header);
                evidence_text.push_str(&text[start..end]);
                if !evidence_text.ends_with('\n') {
                    evidence_text.push('\n');
                }
                shown.push(Span { start, end });
                if partial {
                    next = (end < evidence.span.end).then_some(end);
                    break;
                }
            }
        }
    }
    if shown.is_empty() {
        if let Some(first) = selected.and_then(|s| s.evidences.first()) {
            next = Some(first.focus.start);
        }
    }
    let shown_bytes: usize = shown.iter().map(Span::len).sum();
    let omitted = source.source_bytes.saturating_sub(shown_bytes);

    // Build the envelope last so it can be bounded as a whole: source id
    // first, then the marker, then any no-match notice.
    let manifest = manifest_line(source);
    let notice = no_match.map(|message| format!("[no match: {}]\n", one_line(message, 300))).unwrap_or_default();
    let envelope_marker = (omitted > 0 && shown.is_empty()).then(|| omission_marker(source, omitted, next));
    let marker_room = envelope_marker.as_ref().map(|marker| marker.len().min(OMISSION_RESERVE)).unwrap_or(0);
    let mut envelope = fit(&manifest, ENVELOPE_LIMIT.saturating_sub(marker_room));
    let notice_room = ENVELOPE_LIMIT.saturating_sub(envelope.len() + marker_room);
    if notice_room > 0 {
        envelope.push_str(&fit(&notice, notice_room));
    }
    if let Some(marker) = envelope_marker {
        let room = ENVELOPE_LIMIT.saturating_sub(envelope.len());
        envelope.push_str(&fit(&marker, room));
    }
    if omitted > 0 && !shown.is_empty() {
        let marker = omission_marker(source, omitted, next);
        let room = budget.saturating_sub(evidence_text.len());
        evidence_text.push_str(&fit(&marker, room));
    }
    let envelope_bytes = envelope.len();
    let inline_bytes = evidence_text.len();
    let mut out = envelope;
    out.push_str(&evidence_text);
    Rendered { text: out, inline_bytes, envelope_bytes, omitted_bytes: omitted, shown }
}

/// The explicit continuation line: source id plus the follow-up instruction.
fn omission_marker(source: &SourceView<'_>, omitted: usize, next: Option<usize>) -> String {
    match (source.id, next) {
        (Some(id), Some(next)) => format!(
            "[omitted {omitted} bytes; continue with sourceID {id} range {{\"start\":{next},\"end\":{}}} or full offset {next}]\n",
            source.source_bytes
        ),
        (Some(id), None) => format!("[omitted {omitted} bytes; continue with sourceID {id}]\n"),
        (None, _) => format!("[omitted {omitted} bytes; the full source was not stored, retry with a narrower range]\n"),
    }
}

/// Truncate `text` to at most `budget` bytes on a character boundary.
fn fit(text: &str, budget: usize) -> String {
    if text.len() <= budget {
        return text.to_string();
    }
    if budget == 0 {
        return String::new();
    }
    let ellipsis = '…'.len_utf8();
    if budget <= ellipsis {
        return text[..selection::floor_boundary(text, budget)].to_string();
    }
    let keep = selection::floor_boundary(text, budget - ellipsis);
    format!("{}…", &text[..keep])
}

fn evidence_header(evidence: &Evidence, start: usize, end: usize, lines: selection::Lines, partial: bool) -> String {
    let label = one_line(&evidence.label, 60);
    if partial {
        format!(
            "[{label} · partial bytes {start}-{end} of {}-{} · {lines} · complete evidence not shown]\n",
            evidence.span.start, evidence.span.end
        )
    } else {
        format!("[{label} · bytes {start}-{end} · {lines}]\n")
    }
}

/// A window of at most `available` bytes that always contains the evidence's
/// focus, preferring context on both sides.
fn window_for(text: &str, evidence: &Evidence, available: usize) -> (usize, usize, bool) {
    if evidence.span.len() <= available {
        return (evidence.span.start, evidence.span.end, false);
    }
    let span = evidence.span;
    let focus = Span {
        start: evidence.focus.start.clamp(span.start, span.end),
        end: evidence.focus.end.clamp(span.start, span.end),
    };
    if available < 64 {
        return (focus.start, focus.start, true);
    }
    if focus.len() >= available {
        let start = focus.start;
        let end = selection::floor_boundary(text, start.saturating_add(available));
        return (start, end.max(start), true);
    }
    let mut start = focus.start.saturating_sub(available / 2).max(span.start);
    let mut end = start.saturating_add(available).min(span.end);
    if end < focus.end {
        end = focus.end.min(span.end);
        start = end.saturating_sub(available).max(span.start);
    }
    let start = selection::floor_boundary(text, start);
    let end = selection::floor_boundary(text, end);
    if end <= start { (focus.start, focus.start, true) } else { (start, end, true) }
}

/// Fragment-stripped, de-duplicated URL for a permission check.
fn push_unique(urls: &mut Vec<String>, url: &str) {
    let url = url.split('#').next().unwrap_or_default().to_string();
    if !url.is_empty() && !urls.contains(&url) {
        urls.push(url);
    }
}

fn range_json(span: Span, index: &LineIndex) -> Value {
    let lines = index.lines(span);
    json!({"start": span.start, "end": span.end, "lineStart": lines.start, "lineEnd": lines.end})
}

/// The metadata contract core reads for aggregate evidence budgets and manifests.
fn research_metadata(
    source_id: Option<&str>,
    requested_url: &str,
    final_url: &str,
    redirects: &[String],
    fetched_at: u64,
    title: Option<&str>,
    edition: Option<&str>,
    source_bytes: usize,
    rendered: &Rendered,
    index: &LineIndex,
    format: &str,
    content_type: &str,
) -> Value {
    let ranges: Vec<Value> = rendered.shown.iter().map(|span| range_json(*span, index)).collect();
    let range = ranges.first().cloned().unwrap_or(Value::Null);
    let passages: Vec<Value> = ranges.into_iter().skip(1).collect();
    json!({
        "sourceID": source_id,
        "requestedURL": requested_url,
        "finalURL": final_url,
        "redirects": redirects,
        "fetchedAt": fetched_at,
        "title": title,
        "edition": edition,
        "sourceBytes": source_bytes,
        "inlineBytes": rendered.inline_bytes,
        "envelopeBytes": rendered.envelope_bytes,
        "omittedBytes": rendered.omitted_bytes,
        "format": format,
        "contentType": content_type,
        "range": range,
        "passages": passages,
    })
}

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        "webfetch"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::ReadOnly
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("webfetch", DESCRIPTION, include_str!("../../schemas/webfetch.json"))
    }

    /// A stored-source read or a listing is local recovery: it reserves evidence
    /// but no network round. Only a URL fetch is a network operation.
    fn research_dispatch(&self, _name: &str, input: &Value) -> crate::research::ResearchDispatch {
        use crate::research::{ResearchDispatch, ResearchOperation};
        if input.get("url").and_then(Value::as_str).is_some() {
            ResearchDispatch::Network(ResearchOperation::Fetch)
        } else if input.get("sourceID").is_some() || input.get("listSources").and_then(Value::as_bool).unwrap_or(false) {
            ResearchDispatch::Local(ResearchOperation::Fetch)
        } else {
            ResearchDispatch::None
        }
    }

    async fn execute(&self, raw: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(raw.clone())?;
        if input.list_sources.unwrap_or(false) {
            if input.url.is_some() || input.source_id.is_some() {
                return Err(ToolError::new("listSources cannot be combined with url or sourceID."));
            }
            return self.list_sources(&ctx).await;
        }
        match (input.url.as_deref(), input.source_id.as_deref()) {
            (Some(url), None) => self.fetch_url(&input, url, &ctx).await,
            (None, Some(source_id)) => self.follow_up(&input, source_id, &ctx).await,
            (None, None) => Err(ToolError::new("webfetch needs a url, a sourceID, or listSources.")),
            (Some(_), Some(_)) => Err(ToolError::new("webfetch takes either url or sourceID, not both.")),
        }
    }
}

impl WebFetchTool {
    /// Deterministic inline allowance for this call: the config cap, the tool's
    /// own evidence ceiling, and the share core fixed at admission time.
    async fn inline_budget(&self, ctx: &ToolContext, targeted: bool) -> usize {
        let config_cap = ctx.config.max_bytes();
        let own_cap = if targeted { EVIDENCE_INLINE_BYTES } else { PLAIN_INLINE_BYTES };
        let budget = config_cap.min(own_cap);
        // An explicit share is authoritative, including zero: no payload is
        // rendered when the round grants none. The mandatory envelope is
        // accounted separately by core.
        if let Some(share) = ctx.host.research_inline_budget(&ctx.session_id, &ctx.call_id).await {
            return budget.min(usize::try_from(share).unwrap_or(usize::MAX));
        }
        budget.max(MIN_INLINE_BUDGET)
    }

    async fn fetch_url(&self, input: &Input, raw_url: &str, ctx: &ToolContext) -> Result<ToolResult, ToolError> {
        let format = input.format.clone().unwrap_or_else(|| "markdown".into());
        let leaf = format!("Unable to fetch {raw_url}");
        let fail = |message: String| ToolError::with_cause(leaf.clone(), ErrorCause::Error(message));
        let requested_url = raw_url.to_string();
        // Rules match the URL as written. The fragment is never sent, and would keep a rule for the exact URL from
        // matching.
        let url = raw_url.split('#').next().unwrap_or_default().to_string();
        match url::Url::parse(&url) {
            Ok(parsed) => assert_http_url(&parsed).map_err(fail)?,
            Err(_) => return Err(fail(format!("{} cannot be parsed as a URL.", crate::util::js::quote(&url)))),
        }
        let permission_metadata = meta(vec![("url", json!(requested_url)), ("format", json!(format))]);
        super::assert(ctx, "webfetch", vec![url.clone()], Some(vec!["*".into()]), Some(permission_metadata.clone()))
            .await
            .map_err(super::perm(leaf.clone()))?;
        let check = redirect_check(ctx, permission_metadata);
        // Actual network admission lives at the HTTP boundary; sourceID reads and
        // listings below never build this closure.
        let transport = |target: String| -> BoxFuture<'static, Result<crate::research::ResearchPermit, FetchError>> {
            let host = ctx.host.clone();
            let session_id = ctx.session_id.clone();
            let call_id = ctx.call_id.clone();
            Box::pin(async move {
                let request = crate::research::TransportRequest {
                    session_id,
                    call_id,
                    operation: crate::research::ResearchOperation::Fetch,
                    url: target,
                };
                match host.research_transport(request).await {
                    crate::research::ResearchAdmission::Admitted(permit) => Ok(permit),
                    crate::research::ResearchAdmission::Deferred { limit, detail } => Err(FetchError::Deferred { limit, detail }),
                }
            })
        };
        let transport_check: TransportCheck<'_> = &transport;
        let seconds = input.timeout.unwrap_or(DEFAULT_TIMEOUT_SECONDS);
        let fetched = match tokio::time::timeout(Duration::from_secs_f64(seconds), self.fetch(&check, Some(transport_check), &url, &format)).await {
            Err(_) => return Err(fail("Request timed out".into())),
            Ok(Err(FetchError::Message(message))) => return Err(fail(message)),
            Ok(Err(FetchError::Permission(error))) => return Err(super::perm(leaf.clone())(error)),
            Ok(Err(FetchError::Deferred { limit, detail })) => {
                let mut message = limit.message(crate::research::ResearchOperation::Fetch);
                if !detail.is_empty() {
                    message.push(' ');
                    message.push_str(&detail);
                }
                return Err(ToolError::new(message)
                    .with_metadata(crate::research::not_executed_metadata(limit, Some(crate::research::ResearchOperation::Fetch))));
            }
            Ok(Ok(fetched)) => fetched,
        };
        let raw = String::from_utf8_lossy(&fetched.body);
        let raw = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
        let converted = convert(raw, &fetched.content_type, &format);
        let origin = if fetched.content_type.contains("text/html") { provenance::from_html(raw) } else { provenance::from_text(&converted) };
        let source_id = sources::create_source_id(&ctx.session_id, &requested_url, &fetched.final_url, &format, &converted);
        let source_metadata = SourceMetadata {
            version: sources::METADATA_VERSION,
            source_id: source_id.as_str().into(),
            owner_session_id: ctx.session_id.clone(),
            requested_url: requested_url.clone(),
            final_url: fetched.final_url.clone(),
            redirects: fetched.redirects.clone(),
            content_type: fetched.content_type.clone(),
            format: format.clone(),
            fetched_at: crate::util::now_ms(),
            fetched_bytes: fetched.body.len() as u64,
            source_bytes: converted.len() as u64,
            content_sha256: rally_util::hash::sha256(converted.as_bytes()),
            title: origin.title.clone(),
            edition: origin.edition.clone(),
            author: origin.author.clone(),
            published: origin.published.clone(),
            language: origin.language.clone(),
            canonical_url: origin.canonical_url.clone(),
        };
        let store = SourceStore::open(&ctx.global, &ctx.session_id);
        // Handles the live turn still references are pinned against eviction.
        let pinned: Vec<String> = ctx
            .host
            .research_source_manifest(&ctx.session_id)
            .await
            .map(|manifest| manifest.sources.into_iter().map(|source| source.source_id).collect())
            .unwrap_or_default();
        let storage_error = store.save_pinned(&source_metadata, &converted, &pinned).err().map(|error| error.message());
        if let Some(error) = &storage_error {
            tracing::warn!(%error, "webfetch source was not stored");
        }
        let retrieval = Retrieval::from_input(input);
        let index = LineIndex::new(&converted);
        let budget = self.inline_budget(ctx, retrieval.targeted()).await;
        let (selected, no_match) = match select(&converted, &index, &retrieval) {
            Ok(selected) => (Some(selected), None),
            Err(SelectError::NoMatch(message)) => (None, Some(message)),
            Err(error) => return Err(fail(error.message())),
        };
        let view = SourceView {
            id: storage_error.is_none().then_some(source_id.as_str()),
            requested_url: requested_url.as_str(),
            final_url: fetched.final_url.as_str(),
            source_bytes: converted.len(),
            title: origin.title.as_deref(),
            edition: origin.edition.as_deref(),
            storage_error: storage_error.as_deref(),
        };
        // The original URL-only fetch keeps its exact output when it fits; a
        // bounded result adds the manifest instead of a blind page head.
        let plain = !retrieval.targeted();
        let fits = converted.len() <= budget && converted.lines().count() <= ctx.config.max_lines();
        let rendered = if plain && fits {
            Rendered {
                inline_bytes: converted.len(),
                envelope_bytes: 0,
                omitted_bytes: 0,
                shown: vec![Span { start: 0, end: converted.len() }],
                text: converted.clone(),
            }
        } else {
            render(&converted, &index, &view, selected.as_ref(), no_match.as_deref(), budget, ctx.config.max_lines())
        };
        let research = research_metadata(
            view.id,
            &requested_url,
            &fetched.final_url,
            &source_metadata.redirects,
            source_metadata.fetched_at,
            source_metadata.title.as_deref(),
            source_metadata.edition.as_deref(),
            converted.len(),
            &rendered,
            &index,
            &format,
            &fetched.content_type,
        );
        let mut tool_metadata = meta(vec![("contentType", json!(fetched.content_type)), ("research", research)]);
        if rendered.omitted_bytes > 0 {
            tool_metadata.insert("truncated".into(), json!(true));
        }
        let first_range = rendered.shown.first().map(|span| range_json(*span, &index));
        let output = json!({
            "url": requested_url,
            "finalUrl": fetched.final_url,
            "contentType": fetched.content_type,
            "format": format,
            "sourceID": view.id,
            "range": first_range,
            "output": rendered.text.clone(),
        });
        Ok(ToolResult::text(rendered.text.clone()).with_output(output).with_metadata(tool_metadata))
    }

    async fn follow_up(&self, input: &Input, raw_id: &str, ctx: &ToolContext) -> Result<ToolResult, ToolError> {
        let id = SourceId::parse(raw_id).map_err(|error| ToolError::new(error.message()))?;
        let leaf = format!("Unable to read source {id}");
        let store = SourceStore::open(&ctx.global, &ctx.session_id);
        let stored = store.load(&id).map_err(|error| ToolError::new(error.message()))?;
        // A handle read is still a webfetch: the original URL is asked for, and
        // every stored redirect target is re-checked (deny-only) so a handle can
        // never bypass the URL policy of the fetch it came from.
        let permission_metadata = meta(vec![("url", json!(stored.metadata.requested_url)), ("sourceID", json!(id.as_str()))]);
        // The fetch asked for the URL without its fragment; a handle read must use the
        // same resource so saved rules still match.
        let resource = stored.metadata.requested_url.split('#').next().unwrap_or_default().to_string();
        super::assert(ctx, "webfetch", vec![resource], Some(vec!["*".into()]), Some(permission_metadata.clone()))
            .await
            .map_err(super::perm(leaf.clone()))?;
        for target in &stored.metadata.redirects {
            let mut metadata = permission_metadata.clone();
            metadata.insert("url".into(), json!(target));
            let request = ctx.permission("webfetch", vec![target.clone()], None, Some(metadata));
            ctx.host.check_permission(request).await.map_err(super::perm(leaf.clone()))?;
        }
        let retrieval = Retrieval::from_input(input);
        let index = LineIndex::new(&stored.text);
        let budget = self.inline_budget(ctx, true).await;
        let (selected, no_match) = match select(&stored.text, &index, &retrieval) {
            Ok(selected) => (Some(selected), None),
            Err(SelectError::NoMatch(message)) => (None, Some(message)),
            Err(error) => return Err(ToolError::new(error.message())),
        };
        let view = SourceView {
            id: Some(id.as_str()),
            requested_url: stored.metadata.requested_url.as_str(),
            final_url: stored.metadata.final_url.as_str(),
            source_bytes: stored.text.len(),
            title: stored.metadata.title.as_deref(),
            edition: stored.metadata.edition.as_deref(),
            storage_error: None,
        };
        let rendered = render(&stored.text, &index, &view, selected.as_ref(), no_match.as_deref(), budget, ctx.config.max_lines());
        let research = research_metadata(
            view.id,
            &stored.metadata.requested_url,
            &stored.metadata.final_url,
            &stored.metadata.redirects,
            stored.metadata.fetched_at,
            stored.metadata.title.as_deref(),
            stored.metadata.edition.as_deref(),
            stored.text.len(),
            &rendered,
            &index,
            &stored.metadata.format,
            &stored.metadata.content_type,
        );
        let mut tool_metadata = meta(vec![("contentType", json!(stored.metadata.content_type)), ("research", research)]);
        if rendered.omitted_bytes > 0 {
            tool_metadata.insert("truncated".into(), json!(true));
        }
        let first_range = rendered.shown.first().map(|span| range_json(*span, &index));
        let output = json!({
            "url": stored.metadata.requested_url,
            "finalUrl": stored.metadata.final_url,
            "contentType": stored.metadata.content_type,
            "format": stored.metadata.format,
            "sourceID": id.as_str(),
            "range": first_range,
            "output": rendered.text.clone(),
        });
        Ok(ToolResult::text(rendered.text.clone()).with_output(output).with_metadata(tool_metadata))
    }

    async fn list_sources(&self, ctx: &ToolContext) -> Result<ToolResult, ToolError> {
        let store = SourceStore::open(&ctx.global, &ctx.session_id);
        let sources = store.list().map_err(|error| ToolError::new(error.message()))?;
        let mut visible = Vec::new();
        let mut hidden = 0usize;
        for source in sources {
            if self.source_allowed(ctx, &source).await {
                visible.push(source);
            } else {
                hidden += 1;
            }
        }
        let mut text = if visible.is_empty() {
            "[session sources: none retained]".to_string()
        } else {
            let mut lines = vec![format!("[session sources: {} retained]", visible.len())];
            for source in visible.iter().take(MAX_SOURCE_LIST_LINES) {
                lines.push(source.manifest_line());
            }
            if visible.len() > MAX_SOURCE_LIST_LINES {
                lines.push(format!("[{} more not shown; narrow with a smaller limit]", visible.len() - MAX_SOURCE_LIST_LINES));
            }
            lines.join("\n")
        };
        if hidden > 0 {
            text.push_str(&format!("\n[{hidden} source(s) hidden by the current webfetch URL policy]"));
        }
        if !visible.is_empty() {
            text.push_str("\nRead one with {\"sourceID\":\"<id>\",\"range\":{\"start\":0,\"end\":4000}} or {\"sourceID\":\"<id>\",\"full\":true,\"offset\":0,\"limit\":4000}.");
        }
        let entries: Vec<Value> = visible
            .iter()
            .map(|source| {
                json!({
                    "sourceID": source.source_id,
                    "requestedURL": source.requested_url,
                    "finalURL": source.final_url,
                    "title": source.title,
                    "edition": source.edition,
                    "format": source.format,
                    "sourceBytes": source.source_bytes,
                    "fetchedAt": source.fetched_at,
                })
            })
            .collect();
        let count = entries.len();
        Ok(ToolResult::text(text.clone())
            .with_output(json!({"sources": entries, "output": text}))
            .with_metadata(meta(vec![("sourceCount", json!(count)), ("hiddenSources", json!(hidden))])))
    }

    /// Current `webfetch` rules for a listed source: its original URL, final URL and every
    /// redirect target. Denied entries are hidden, and a listing never asks.
    async fn source_allowed(&self, ctx: &ToolContext, source: &sources::SourceSummary) -> bool {
        let mut urls = Vec::new();
        push_unique(&mut urls, &source.requested_url);
        push_unique(&mut urls, &source.final_url);
        for target in &source.redirects {
            push_unique(&mut urls, target);
        }
        for url in urls {
            let metadata = meta(vec![("url", json!(url)), ("sourceID", json!(source.source_id))]);
            let request = ctx.permission("webfetch", vec![url], None, Some(metadata));
            if ctx.host.check_permission(request).await.is_err() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_rules() {
        assert_eq!(mime_from("Text/HTML; charset=utf-8"), "text/html");
        assert!(is_image_attachment("image/png"));
        assert!(!is_image_attachment("image/svg+xml"));
        assert!(is_textual_mime(""));
        assert!(is_textual_mime("application/ld+json"));
        assert!(!is_textual_mime("application/pdf"));
        assert_eq!(convert("<p>hi</p>", "text/plain", "markdown"), "<p>hi</p>");
        assert_eq!(convert("<p>hi <b>x</b></p>", "text/html", "markdown"), "hi **x**");
        assert_eq!(convert("<p>hi<script>x</script></p>", "text/html", "text"), "hi");
    }

    #[tokio::test]
    async fn fetches_from_local_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let response = if request.starts_with("GET /html") {
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 17\r\nconnection: close\r\n\r\n<h1>Title</h1>   "
                } else if request.starts_with("GET /img") {
                    "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                };
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let tool = WebFetchTool::new();
        let allow = |_: String| -> BoxFuture<'static, Result<(), PermissionError>> { Box::pin(async { Ok(()) }) };
        let html = tool.fetch(&allow, None, &format!("http://{addr}/html"), "markdown").await.unwrap();
        assert_eq!(convert(&String::from_utf8_lossy(&html.body), &html.content_type, "markdown"), "# Title");
        let image = tool.fetch(&allow, None, &format!("http://{addr}/img"), "markdown").await.unwrap_err();
        assert_eq!(message(image), "Unsupported fetched image content type: image/png");
        let url = format!("http://{addr}/missing");
        let missing = tool.fetch(&allow, None, &url, "markdown").await.unwrap_err();
        assert_eq!(message(missing), format!("StatusCode: non 2xx status code (404 GET {url})"));
    }

    fn message(error: FetchError) -> String {
        match error {
            FetchError::Message(message) => message,
            FetchError::Permission(error) => format!("{error:?}"),
            FetchError::Deferred { limit, detail } => format!("{} {detail}", limit.message(crate::research::ResearchOperation::Fetch)),
        }
    }

    /// A local server answering each request with `respond(path)`; returns its address and the
    /// paths it was asked for.
    async fn serve(
        respond: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> (std::net::SocketAddr, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let paths = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split(' ').nth(1).unwrap_or("").to_string();
                paths.lock().unwrap().push(path.clone());
                let _ = socket.write_all(respond(&path).as_bytes()).await;
            }
        });
        (addr, seen)
    }

    fn redirect(status: u16, location: &str) -> String {
        format!("HTTP/1.1 {status} Moved\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
    }

    // tool-webfetch.test.ts "follows redirects, checking each target against the rules without asking"
    #[tokio::test]
    async fn follows_redirects_checking_each_target() {
        let (addr, seen) = serve(|path| {
            if path == "/start" {
                redirect(302, "/target")
            } else {
                "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".into()
            }
        })
        .await;
        let checks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = checks.clone();
        let check = move |url: String| -> BoxFuture<'static, Result<(), PermissionError>> {
            recorded.lock().unwrap().push(url);
            Box::pin(async { Ok(()) })
        };
        let tool = WebFetchTool::new();
        let fetched = tool.fetch(&check, None, &format!("http://{addr}/start"), "text").await.unwrap();
        assert_eq!(fetched.body, b"ok");
        assert_eq!(fetched.final_url, format!("http://{addr}/target"));
        assert_eq!(fetched.redirects, vec![format!("http://{addr}/target")]);
        assert_eq!(*checks.lock().unwrap(), vec![format!("http://{addr}/target")]);
        assert_eq!(*seen.lock().unwrap(), vec!["/start", "/target"]);
    }

    // tool-webfetch.test.ts "stops at a redirect target the rules deny"
    #[tokio::test]
    async fn stops_at_a_redirect_target_the_rules_deny() {
        let target = "http://169.254.169.254/latest/meta-data";
        let (addr, seen) = serve(move |_| redirect(302, target)).await;
        let deny = |_: String| -> BoxFuture<'static, Result<(), PermissionError>> {
            Box::pin(async { Err(PermissionError::Blocked { message: "Permission denied: webfetch".into() }) })
        };
        let error = WebFetchTool::new().fetch(&deny, None, &format!("http://{addr}/start"), "text").await.unwrap_err();
        assert!(matches!(error, FetchError::Permission(PermissionError::Blocked { ref message }) if message == "Permission denied: webfetch"));
        assert_eq!(*seen.lock().unwrap(), vec!["/start"]);
    }

    // tool-webfetch.test.ts "rejects redirects to non-HTTP schemes and endless redirect chains"
    #[tokio::test]
    async fn rejects_non_http_redirects_and_endless_chains() {
        let checks = std::sync::Arc::new(std::sync::Mutex::new(0));
        let counted = checks.clone();
        let check = move |_: String| -> BoxFuture<'static, Result<(), PermissionError>> {
            *counted.lock().unwrap() += 1;
            Box::pin(async { Ok(()) })
        };
        let (addr, _) = serve(|_| redirect(301, "file:///etc/passwd")).await;
        let error = WebFetchTool::new().fetch(&check, None, &format!("http://{addr}/a"), "text").await.unwrap_err();
        assert_eq!(message(error), "URL must use http:// or https://");
        assert_eq!(*checks.lock().unwrap(), 0);

        let (addr, seen) = serve(|path| redirect(307, &format!("{path}x"))).await;
        let error = WebFetchTool::new().fetch(&check, None, &format!("http://{addr}/a"), "text").await.unwrap_err();
        assert_eq!(message(error), format!("Too many redirects (more than {MAX_REDIRECTS})"));
        assert_eq!(seen.lock().unwrap().len(), MAX_REDIRECTS + 1);
    }
}
