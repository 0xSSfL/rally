//! End-to-end retrieval tests for `webfetch`: a real tool call over loopback
//! HTTP, exact late evidence, handles, ACLs and failure dispositions.
//!
//! These are written to run with `cargo test -p rally-tools webfetch`. They are
//! unrun in the writing team session (shell is denied there).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::host::{PermissionError, PermissionRequest, ToolHost};
use crate::registry::{NoHooks, execute_tool};
use crate::research::{ResearchAdmission, ResearchLimit, ResearchManifest, ResearchPermit, ResearchSource, TransportRequest};
use crate::tool::{DefinitionContext, Tool, ToolConfig, ToolContext, ToolError, ToolResult};
use crate::tools::webfetch::WebFetchTool;
use crate::tools::webfetch::sources::{self, SourceStore};

const SECTION_335: &str = include_str!("../../../tests/fixtures/evidence/joyful-wisdom-335.txt");

#[derive(Default)]
struct TestHost {
    requests: Mutex<Vec<PermissionRequest>>,
    denied: Mutex<Option<String>>,
    /// The per-call inline share core fixes at admission time.
    share: Mutex<Option<u64>>,
    /// The turn's source manifest, which pins handles against eviction.
    manifest: Mutex<Option<ResearchManifest>>,
    /// Simulates an exhausted network-attempt budget at the transport boundary.
    transport_denied: Mutex<bool>,
    transport_calls: Mutex<usize>,
    /// Set when a transport permit is released (drop or cancellation).
    released: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl ToolHost for TestHost {
    async fn ask_permission(&self, request: PermissionRequest) -> Result<(), PermissionError> {
        let denied = self.denied.lock().unwrap().clone();
        let blocked = request.resources.iter().any(|resource| Some(resource) == denied.as_ref());
        self.requests.lock().unwrap().push(request);
        if blocked {
            Err(PermissionError::Blocked { message: "Permission denied: webfetch".into() })
        } else {
            Ok(())
        }
    }

    async fn check_permission(&self, request: PermissionRequest) -> Result<(), PermissionError> {
        let denied = self.denied.lock().unwrap().clone();
        if request.resources.iter().any(|resource| Some(resource) == denied.as_ref()) {
            return Err(PermissionError::Blocked { message: "Permission denied: webfetch".into() });
        }
        Ok(())
    }

    async fn research_inline_budget(&self, _session_id: &str, _call_id: &str) -> Option<u64> {
        *self.share.lock().unwrap()
    }

    async fn research_source_manifest(&self, _session_id: &str) -> Option<ResearchManifest> {
        self.manifest.lock().unwrap().clone()
    }

    async fn research_transport(&self, _request: TransportRequest) -> ResearchAdmission {
        *self.transport_calls.lock().unwrap() += 1;
        if *self.transport_denied.lock().unwrap() {
            return ResearchAdmission::deferred(ResearchLimit::TurnAttempts, "test network budget spent");
        }
        let released = self.released.clone();
        ResearchAdmission::Admitted(ResearchPermit::on_release(move || released.store(true, Ordering::SeqCst)))
    }
}

fn context(dir: &Path, host: Arc<TestHost>, session_id: &str) -> ToolContext {
    let mut global = rally_util::Global::resolve();
    global.data = dir.join(".data");
    global.bin = dir.join(".bin");
    global.home = dir.join(".home");
    ToolContext {
        session_id: session_id.into(),
        message_id: "msg_test".into(),
        call_id: "call_1".into(),
        agent: "build".into(),
        directory: dir.to_path_buf(),
        worktree: dir.to_path_buf(),
        project_id: "prj".into(),
        workspace_id: None,
        global: Arc::new(global),
        cancel: tokio_util::sync::CancellationToken::new(),
        stop: Default::default(),
        progress: Arc::new(|_| {}),
        config: Arc::new(ToolConfig::default()),
        host,
    }
}

fn default_context(dir: &Path, host: Arc<TestHost>) -> ToolContext {
    context(dir, host, "ses_test")
}

async fn run(tool: &dyn Tool, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
    execute_tool(tool, tool.name(), input, ctx, &NoHooks).await
}

fn research(result: &ToolResult) -> Value {
    result.metadata.as_ref().expect("metadata").get("research").expect("research metadata").clone()
}

fn source_id(result: &ToolResult) -> String {
    research(result)["sourceID"].as_str().expect("stored source id").to_string()
}

/// The published text is exactly the envelope plus the evidence share.
fn assert_accounted(result: &ToolResult) {
    let research = research(result);
    let inline = research["inlineBytes"].as_u64().unwrap();
    let envelope = research["envelopeBytes"].as_u64().unwrap();
    assert_eq!(inline + envelope, result.text_content().len() as u64, "no hidden overhead");
}

fn http_ok(body: &str, content_type: &str) -> String {
    format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
}

fn redirect(location: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
}

/// A loopback server answering every request with `respond(path)`.
async fn serve(respond: impl Fn(&str) -> String + Send + Sync + 'static) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let paths = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let mut buffer = vec![0u8; 4096];
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let path = request.split(' ').nth(1).unwrap_or("").to_string();
            paths.lock().unwrap().push(path);
            let _ = socket.write_all(respond(request_path(&request)).as_bytes()).await;
        }
    });
    (addr, seen)
}

fn request_path(request: &str) -> &str {
    request.lines().next().and_then(|line| line.split(' ').nth(1)).unwrap_or("")
}

// ---------------------------------------------------------------- backward compatibility

#[test]
fn only_url_fetches_are_network_research() {
    use crate::research::{ResearchDispatch, ResearchOperation};
    let tool = WebFetchTool::new();
    assert_eq!(
        tool.research_dispatch("webfetch", &json!({"url": "https://example.com"})),
        ResearchDispatch::Network(ResearchOperation::Fetch)
    );
    assert_eq!(
        tool.research_dispatch("webfetch", &json!({"sourceID": "src_0123abcd"})),
        ResearchDispatch::Local(ResearchOperation::Fetch)
    );
    assert_eq!(
        tool.research_dispatch("webfetch", &json!({"listSources": true})),
        ResearchDispatch::Local(ResearchOperation::Fetch)
    );
    assert_eq!(tool.research_dispatch("webfetch", &json!({})), ResearchDispatch::None);
}

#[test]
fn webfetch_stays_advertised_when_network_research_is_disabled() {
    let tool = WebFetchTool::new();
    let context = DefinitionContext { research_disabled: true, ..DefinitionContext::default() };
    assert!(tool.advertised(&context), "local source recovery must stay reachable");
}

#[tokio::test]
async fn many_cached_reads_stay_within_the_aggregate_evidence_share() {
    let body = "alpha ".repeat(400) + "epsilon qualifier";
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host.clone());
    let tool = WebFetchTool::new();
    let fetched = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);

    // A caller-side accountant: each read is granted what is left of B, and
    // the aggregate is checked. Core's own local-evidence ledger is the
    // remaining integration (see retrieval.md).
    let budget = 2_000u64;
    let mut remaining = budget;
    let mut total = 0u64;
    for _ in 0..6 {
        *host.share.lock().unwrap() = Some(remaining.min(800));
        let read = run(&tool, json!({"sourceID": id, "pattern": "epsilon"}), ctx.clone()).await.unwrap();
        let research = research(&read);
        let inline = research["inlineBytes"].as_u64().unwrap();
        assert!(inline <= remaining.min(800), "one cached read stays inside its granted share: {inline}");
        assert!(research["envelopeBytes"].as_u64().unwrap() <= 512, "envelope stays bounded");
        assert_accounted(&read);
        remaining = remaining.saturating_sub(inline);
        total += inline;
    }
    assert_eq!(total, budget - remaining, "the accountant and the tool agree");
    assert!(total <= budget, "many cached reads stay within the aggregate: {total} <= {budget}");
    assert!(total > 0, "the reads actually consumed evidence");
}

#[tokio::test]
async fn url_only_fetch_is_unchanged_when_it_fits() {
    let (addr, _) = serve(|_| http_ok("ok", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text"}), ctx).await.unwrap();
    assert_eq!(result.text_content(), "ok");
    assert!(research(&result)["sourceID"].is_string());
    assert_eq!(research(&result)["redirects"], json!([]));
    assert!(research(&result)["fetchedAt"].as_u64().unwrap() > 0);
    assert_accounted(&result);
    assert!(result.metadata.as_ref().unwrap().get("truncated").is_none());
}

#[tokio::test]
async fn oversized_url_only_fetch_is_bounded_with_a_handle_not_a_blind_head() {
    let body = "line of the page\n".repeat(6_000); // ~102 KiB, above the default 50 KiB cap
    let body_len = body.len();
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.starts_with("[source src_"), "{text}");
    assert!(text.contains("[omitted "), "{text}");
    assert!(text.len() < body_len);
    assert!(research(&result)["omittedBytes"].as_u64().unwrap() > 0);
}

// ---------------------------------------------------------------- late evidence

#[tokio::test]
async fn late_section_beyond_fifty_kilobytes_is_exact_and_recoverable() {
    let filler = "Filler line that must never be selected.\n".repeat(1_800); // ~66 KiB
    let body = format!("{filler}\n{SECTION_335}\n\n336.\n\nA later section.\n");
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain; charset=utf-8")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();

    let result = run(&tool, json!({"url": format!("http://{addr}/book"), "format": "text", "section": "335"}), ctx.clone()).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("[source src_"), "{text}");
    assert!(text.contains("Cheers for Physics!"), "the exact late quote is present: {text}");
    assert!(text.contains("conscience never speaks"), "adjacent negation is preserved");
    assert!(!text.contains("Filler line"), "boilerplate before the section is not returned");
    assert!(research(&result)["sourceBytes"].as_u64().unwrap() > 50 * 1024);
    assert!(research(&result)["range"]["lineStart"].as_u64().unwrap() > 1);
    assert_accounted(&result);

    let id = source_id(&result);
    let range = research(&result)["range"].clone();
    let start = range["start"].as_u64().unwrap();
    let end = range["end"].as_u64().unwrap();

    // A follow-up range reads the exact same source text without the network.
    let follow = run(&tool, json!({"sourceID": id, "range": {"start": start, "end": end}}), ctx.clone()).await.unwrap();
    assert!(follow.text_content().contains("Cheers for Physics!"));
    assert!(follow.text_content().contains("conscience never speaks"));

    // Full-source paging continues where the page ended.
    let page = run(&tool, json!({"sourceID": id, "full": true, "offset": 0, "limit": 400}), ctx.clone()).await.unwrap();
    assert!(page.text_content().contains("[source src_"));
    assert!(research(&page)["range"]["end"].as_u64().unwrap() <= 400);

    // Listing recovers the handle after compaction.
    let listed = run(&tool, json!({"listSources": true}), ctx).await.unwrap();
    assert!(listed.text_content().contains(id.as_str()), "{}", listed.text_content());
}

// ---------------------------------------------------------------- negation / footnote

#[tokio::test]
async fn negation_and_footnote_stay_with_the_passage() {
    let body = "Intro paragraph.\n\nIt is not the case that the proposition holds [1]. A qualifier follows here.\n\nUnrelated paragraph.\n\n[1]: The footnote qualifies the negation.\n";
    let (addr, _) = serve(move |_| http_ok(body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "query": "proposition"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("It is not the case that the proposition holds"), "{text}");
    assert!(text.contains("A qualifier follows"), "neighbouring qualifier kept: {text}");
    assert!(text.contains("[footnote 1"), "footnote definition appended: {text}");
    assert!(text.contains("The footnote qualifies the negation."));
}

// ---------------------------------------------------------------- editions

#[tokio::test]
async fn editions_are_distinct_sources() {
    let counter = Arc::new(AtomicUsize::new(0));
    let (addr, _) = serve(move |_| {
        let edition = counter.fetch_add(1, Ordering::SeqCst);
        let (label, body) = if edition == 0 { ("1910 Thomas Common", "first edition text") } else { ("1927 Kennedy", "second edition text") };
        http_ok(
            &format!("<html><head><title>The Joyful Wisdom</title><meta name=\"citation_edition\" content=\"{label}\"></head><body><p>{body}</p></body></html>"),
            "text/html",
        )
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let url = format!("http://{addr}/book");
    let first = run(&tool, json!({"url": url, "format": "markdown"}), ctx.clone()).await.unwrap();
    let second = run(&tool, json!({"url": url, "format": "markdown"}), ctx.clone()).await.unwrap();
    let first_id = source_id(&first);
    let second_id = source_id(&second);
    assert_ne!(first_id, second_id, "different editions are different sources");
    let first_research = research(&first);
    assert_eq!(first_research["title"], json!("The Joyful Wisdom"));
    assert_eq!(first_research["edition"], json!("1910 Thomas Common"));
    assert!(first_research["fetchedAt"].as_u64().unwrap() > 0);
    assert_eq!(first_research["redirects"], json!([]));
    assert_accounted(&first);
    assert_accounted(&second);
    let listed = run(&tool, json!({"listSources": true}), ctx).await.unwrap();
    let text = listed.text_content();
    assert!(text.contains("1910 Thomas Common"), "{text}");
    assert!(text.contains("1927 Kennedy"), "{text}");
}

// ---------------------------------------------------------------- ACLs / permissions

#[tokio::test]
async fn source_acls_and_url_permissions_are_enforced() {
    let (addr, _) = serve(|_| http_ok("secret body", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host.clone());
    let tool = WebFetchTool::new();
    let url = format!("http://{addr}/page");
    let fetched = run(&tool, json!({"url": url, "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);

    // Another session cannot read this session's handle.
    let other = context(dir.path(), host.clone(), "ses_other");
    let denied = run(&tool, json!({"sourceID": id}), other).await.unwrap_err();
    assert!(!denied.model_message().contains("secret body"));

    // A stored source owned by another session is refused even inside this session's directory.
    let store = SourceStore::open(&ctx.global, "ses_test");
    let foreign_id = sources::create_source_id("ses_test", "https://example.com/x", "https://example.com/x", "text", "secret");
    let foreign = sources::test_metadata("ses_other", &foreign_id, crate::util::now_ms());
    store.save(&foreign, "secret").unwrap();
    let denied = run(&tool, json!({"sourceID": foreign_id.as_str()}), ctx.clone()).await.unwrap_err();
    assert!(denied.model_message().contains("not available in this session"), "{}", denied.model_message());

    // The webfetch URL permission still gates handle reads.
    *host.denied.lock().unwrap() = Some(url);
    let denied = run(&tool, json!({"sourceID": id}), ctx.clone()).await.unwrap_err();
    assert!(denied.model_message().contains("Permission denied: webfetch"), "{}", denied.model_message());
    *host.denied.lock().unwrap() = None;

    // A handle remembers its redirect chain: a target that is later denied makes
    // the handle read fail too, so a handle cannot bypass the fetch's URL policy.
    let (addr, _) =
        serve(|path| if path == "/start" { redirect("/target") } else { http_ok("redirected body", "text/plain") }).await;
    let target = format!("http://{addr}/target");
    let fetched = run(&tool, json!({"url": format!("http://{addr}/start"), "format": "text"}), ctx.clone()).await.unwrap();
    let redirect_id = source_id(&fetched);
    let redirect_research = research(&fetched);
    assert_eq!(redirect_research["requestedURL"], json!(format!("http://{addr}/start")));
    assert_eq!(redirect_research["finalURL"], json!(target));
    assert_eq!(redirect_research["redirects"], json!([target]), "followed targets only, original excluded");
    let allowed = run(&tool, json!({"sourceID": redirect_id}), ctx.clone()).await.unwrap();
    assert!(allowed.text_content().contains("redirected body"));
    assert_eq!(research(&allowed)["redirects"], json!([target]), "the stored redirect chain travels with the handle");
    *host.denied.lock().unwrap() = Some(target);
    let denied = run(&tool, json!({"sourceID": redirect_id}), ctx).await.unwrap_err();
    assert!(denied.model_message().contains("Permission denied: webfetch"), "{}", denied.model_message());
}

// ---------------------------------------------------------------- pattern / range / full

#[tokio::test]
async fn pattern_range_full_and_explicit_dispositions() {
    let body = "Alpha beta gamma.\n\nDelta epsilon.\n\nZeta eta theta.\n";
    let (addr, _) = serve(move |_| http_ok(body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let url = format!("http://{addr}/page");
    let fetched = run(&tool, json!({"url": url, "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);

    let pattern = run(&tool, json!({"sourceID": id, "pattern": "epsilon"}), ctx.clone()).await.unwrap();
    assert!(pattern.text_content().contains("Delta epsilon."));

    let range = run(&tool, json!({"sourceID": id, "range": {"start": 0, "end": 5}}), ctx.clone()).await.unwrap();
    assert!(range.text_content().contains("Alpha"));

    let page = run(&tool, json!({"sourceID": id, "full": true, "offset": 0, "limit": 10}), ctx.clone()).await.unwrap();
    let next = research(&page)["range"]["end"].as_u64().unwrap();
    let continued = run(&tool, json!({"sourceID": id, "full": true, "offset": next, "limit": 10}), ctx.clone()).await.unwrap();
    assert!(continued.text_content().contains("[source src_"));

    let invalid = run(&tool, json!({"sourceID": id, "pattern": "("}), ctx.clone()).await.unwrap_err();
    assert!(invalid.model_message().starts_with("Invalid regular expression"), "{}", invalid.model_message());

    let no_hit = run(&tool, json!({"sourceID": id, "pattern": "omega"}), ctx.clone()).await.unwrap();
    assert!(no_hit.text_content().contains("[no match:"), "{}", no_hit.text_content());
    assert!(no_hit.text_content().contains(id.as_str()), "the source stays addressable after a miss");

    let past_end = run(&tool, json!({"sourceID": id, "full": true, "offset": 999_999}), ctx).await.unwrap_err();
    assert!(past_end.model_message().contains("past the end"), "{}", past_end.model_message());
}

// ---------------------------------------------------------------- expiry / storage

#[tokio::test]
async fn expired_and_unstored_sources_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();

    // Expired source: retained past the seven-day window.
    let store = SourceStore::open(&ctx.global, "ses_test");
    let expired_id = sources::create_source_id("ses_test", "https://example.com/old", "https://example.com/old", "text", "old body");
    let eight_days = 8 * 24 * 60 * 60 * 1_000;
    let old = sources::test_metadata("ses_test", &expired_id, crate::util::now_ms().saturating_sub(eight_days));
    store.save(&old, "old body").unwrap();
    let expired = run(&tool, json!({"sourceID": expired_id.as_str()}), ctx.clone()).await.unwrap_err();
    assert!(expired.model_message().contains("expired"), "{}", expired.model_message());

    // Storage failure: an unwritable data path is reported, not hidden, and the fetch still returns text.
    let blocked = tempfile::tempdir().unwrap();
    std::fs::write(blocked.path().join(".data"), b"not a directory").unwrap();
    let blocked_host = Arc::new(TestHost::default());
    let blocked_ctx = default_context(blocked.path(), blocked_host);
    let (addr, _) = serve(|_| http_ok("alpha beta", "text/plain")).await;
    let unstored = run(
        &tool,
        json!({"url": format!("http://{addr}/page"), "format": "text", "pattern": "alpha"}),
        blocked_ctx,
    )
    .await
    .unwrap();
    let text = unstored.text_content();
    assert!(text.contains("source not stored"), "{text}");
    assert!(text.contains("alpha"));
    assert!(research(&unstored)["sourceID"].is_null());
}

// ---------------------------------------------------------------- aggregate share

#[tokio::test]
async fn core_inline_share_bounds_the_result_but_keeps_the_handle() {
    let body = "word ".repeat(20_000); // 100 KiB on one line
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    *host.share.lock().unwrap() = Some(1_500);
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "pattern": "word"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(research(&result)["inlineBytes"].as_u64().unwrap() <= 1_500, "{}", research(&result)["inlineBytes"]);
    assert!(text.contains("[source src_"), "{text}");
    assert!(text.contains("[omitted "), "{text}");
}

// ---------------------------------------------------------------- Unicode / long lines

#[tokio::test]
async fn unicode_and_overlong_lines_are_safe() {
    let mut line = String::from("é🌍");
    line.push_str(&"x".repeat(100_000));
    line.push_str(" NEEDLE ");
    line.push_str(&"y".repeat(100_000));
    let body = format!("short intro\n\n{line}\n\nend\n");
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "pattern": "NEEDLE"}), ctx.clone()).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("NEEDLE"), "the late match on one huge line is found");
    assert!(!text.contains('\u{FFFD}'), "no character was split");
    let range = research(&result)["range"].clone();
    let start = range["start"].as_u64().unwrap();
    let end = range["end"].as_u64().unwrap();
    assert!(end - start <= 8 * 1024, "one evidence span stays bounded");

    // Range boundaries snap outward to whole characters.
    let unicode = "aé🌍b";
    let (addr, _) = serve(move |_| http_ok(unicode, "text/plain")).await;
    let fetched = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);
    let range = run(&tool, json!({"sourceID": id, "range": {"start": 2, "end": 4}}), ctx).await.unwrap();
    assert!(range.text_content().contains("é🌍"), "{}", range.text_content());
}

// ---------------------------------------------------------------- review regressions

#[tokio::test]
async fn unicode_query_near_end_of_200kb_line_keeps_hit_and_qualifier() {
    let prefix = "é🌍漢".repeat(20_000); // ~180 KiB in one paragraph, no sentence breaks
    let body = format!("intro\n\n{prefix} qualifier: not the NEEDLE 最後の行\n\n");
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "query": "NEEDLE"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("NEEDLE"), "late hit kept: {text}");
    assert!(text.contains("not the NEEDLE"), "adjacent qualifier kept: {text}");
    let range = research(&result)["range"].clone();
    let start = range["start"].as_u64().unwrap();
    let end = range["end"].as_u64().unwrap();
    assert!(start > 0, "the window is not the page prefix");
    assert!(end - start <= 8 * 1024);
}

#[tokio::test]
async fn section_ending_in_multibyte_without_newline_is_safe() {
    let body = "335.\n\nمرحبا بالعالم 🌍 漢字";
    let (addr, _) = serve(move |_| http_ok(body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "section": "335"}), ctx).await.unwrap();
    assert!(result.text_content().contains("مرحبا بالعالم 🌍 漢字"), "{}", result.text_content());
}

#[tokio::test]
async fn small_share_labels_partial_evidence_but_keeps_the_hit() {
    let mut line = String::from("start ");
    line.push_str(&"x".repeat(100_000));
    line.push_str(" TARGET qualifier-after");
    line.push_str(&"y".repeat(100_000));
    let body = format!("intro\n\n{line}\n");
    let (addr, _) = serve(move |_| http_ok(&body, "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    *host.share.lock().unwrap() = Some(1_200);
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "pattern": "TARGET"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("TARGET"), "the hit survives a small share: {text}");
    assert!(text.contains("partial bytes"), "incomplete evidence is labelled: {text}");
    assert_accounted(&result);
}

#[tokio::test]
async fn share_zero_renders_only_the_envelope() {
    let (addr, _) = serve(|_| http_ok("alpha beta gamma", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    *host.share.lock().unwrap() = Some(0);
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text", "pattern": "alpha"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("[source src_"), "{text}");
    assert!(!text.contains("alpha beta gamma"), "no evidence payload with share 0: {text}");
    assert!(text.contains("[omitted"), "the omission stays explicit: {text}");
    assert!(text.contains("sourceID"), "the follow-up stays explicit: {text}");
    assert_eq!(research(&result)["inlineBytes"].as_u64().unwrap(), 0);
    assert_accounted(&result);
}

#[tokio::test]
async fn long_url_with_small_share_keeps_envelope_bounded() {
    let (addr, _) = serve(|_| http_ok("alpha beta", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    *host.share.lock().unwrap() = Some(300);
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let long = format!("http://{addr}/{}", "a".repeat(1_500));
    let result = run(&tool, json!({"url": long, "format": "text", "pattern": "alpha"}), ctx).await.unwrap();
    let text = result.text_content();
    assert!(text.contains("[source src_"), "{text}");
    assert!(text.contains("[omitted"), "the omission stays explicit with a long URL: {text}");
    assert!(text.contains("sourceID"), "the follow-up stays explicit with a long URL: {text}");
    assert!(text.len() <= 512, "envelope stays inside core's mandatory bound: {} bytes", text.len());
    assert_accounted(&result);
}

#[tokio::test]
async fn denied_sources_are_hidden_from_listing() {
    let (addr, _) = serve(|_| http_ok("secret body", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host.clone());
    let tool = WebFetchTool::new();
    let url = format!("http://{addr}/page");
    let fetched = run(&tool, json!({"url": url, "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);
    *host.denied.lock().unwrap() = Some(url.clone());
    let listed = run(&tool, json!({"listSources": true}), ctx.clone()).await.unwrap();
    assert!(!listed.text_content().contains(id.as_str()), "{}", listed.text_content());
    assert!(!listed.text_content().contains(url.as_str()));
    assert!(listed.text_content().contains("hidden"), "{}", listed.text_content());
    *host.denied.lock().unwrap() = None;
    let listed = run(&tool, json!({"listSources": true}), ctx).await.unwrap();
    assert!(listed.text_content().contains(id.as_str()), "{}", listed.text_content());
}

#[tokio::test]
async fn pinned_source_survives_cap_and_reads_full() {
    let (addr, _) = serve(|_| http_ok("pinned body text", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host.clone());
    let tool = WebFetchTool::new();
    let url = format!("http://{addr}/pinned");
    let fetched = run(&tool, json!({"url": url, "format": "text"}), ctx.clone()).await.unwrap();
    let pinned = source_id(&fetched);
    *host.manifest.lock().unwrap() = Some(ResearchManifest {
        turn_id: "turn_1".into(),
        sources: vec![ResearchSource { source_id: pinned.clone(), requested_url: url.clone(), ..Default::default() }],
        omitted_bytes: 0,
    });
    let store = SourceStore::open(&ctx.global, &ctx.session_id);
    let pin = vec![pinned.clone()];
    for index in 0..sources::MAX_SOURCES_PER_SESSION {
        let filler = format!("https://filler.example/{index}");
        let id = sources::create_source_id(&ctx.session_id, &filler, &filler, "text", "filler");
        let metadata = sources::test_metadata(&ctx.session_id, &id, crate::util::now_ms() + index as u64);
        store.save_pinned(&metadata, "filler", &pin).unwrap();
    }
    // One more real fetch prunes with the manifest pin in place.
    run(&tool, json!({"url": format!("http://{addr}/next"), "format": "text"}), ctx.clone()).await.unwrap();
    let full = run(&tool, json!({"sourceID": pinned, "full": true, "offset": 0, "limit": 1000}), ctx).await.unwrap();
    assert!(full.text_content().contains("pinned body text"), "{}", full.text_content());
}

#[tokio::test]
async fn denied_intermediate_redirect_is_not_followed() {
    let (addr, seen) = serve(|path| match path {
        "/start" => redirect("/middle"),
        "/middle" => redirect("/final"),
        _ => http_ok("final body", "text/plain"),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    *host.denied.lock().unwrap() = Some(format!("http://{addr}/middle"));
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let error = run(&tool, json!({"url": format!("http://{addr}/start"), "format": "text"}), ctx).await.unwrap_err();
    assert!(error.model_message().contains("Permission denied: webfetch"), "{}", error.model_message());
    assert_eq!(*seen.lock().unwrap(), vec!["/start"], "the denied hop and everything after it are never requested");
}

#[tokio::test]
async fn local_read_and_list_do_not_debit_the_network_budget() {
    let (addr, seen) = serve(|_| http_ok("cached body text", "text/plain")).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let ctx = default_context(dir.path(), host.clone());
    let tool = WebFetchTool::new();
    let fetched = run(&tool, json!({"url": format!("http://{addr}/page"), "format": "text"}), ctx.clone()).await.unwrap();
    let id = source_id(&fetched);
    let requests_before = seen.lock().unwrap().len();
    *host.transport_denied.lock().unwrap() = true;
    let read = run(&tool, json!({"sourceID": id, "full": true, "offset": 0, "limit": 100}), ctx.clone()).await.unwrap();
    assert!(read.text_content().contains("cached body text"));
    let listed = run(&tool, json!({"listSources": true}), ctx.clone()).await.unwrap();
    assert!(listed.text_content().contains(id.as_str()));
    let blocked = run(&tool, json!({"url": format!("http://{addr}/next"), "format": "text"}), ctx).await.unwrap_err();
    assert!(blocked.model_message().contains("not executed"), "{}", blocked.model_message());
    assert_eq!(seen.lock().unwrap().len(), requests_before, "no HTTP after the network budget is spent");
    assert_eq!(*host.transport_calls.lock().unwrap(), 2, "only the two URL fetches touched transport admission");
}

#[tokio::test]
async fn cancellation_releases_the_transport_permit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // Accept and hold the connection open without answering.
        if let Ok((socket, _)) = listener.accept().await {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            drop(socket);
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let released = host.released.clone();
    let ctx = default_context(dir.path(), host);
    let tool = WebFetchTool::new();
    let result = run(&tool, json!({"url": format!("http://{addr}/hang"), "format": "text", "timeout": 0.2}), ctx).await;
    assert!(result.is_err());
    assert!(released.load(Ordering::SeqCst), "the transport permit is released when the request is cancelled");
}
