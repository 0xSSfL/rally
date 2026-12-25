//! Anthropic server-side context editing (`clear_tool_uses_20250919`,
//! `clear_thinking_20251015`) as an opt-in `contextManagement` provider option,
//! plus a deterministic prefix-stability / cache-payoff fixture.
//!
//! Before this, `decode_context_management` accepted only `compact_20260112` and
//! `required_betas` sent the compaction beta for any edit, so a clearing request
//! was rejected locally — and would have carried the wrong beta if it had passed.

use rally_ai::protocols::anthropic_messages as am;
use rally_ai::route::auth;
use rally_ai::testing::{compile_body, compile_text};
use rally_ai::*;
use serde_json::{json, Value};

fn model() -> LanguageModel {
    am::route().base_url(Some("https://api.anthropic.test/v1/".into())).auth(auth::none()).model("claude-sonnet-4-5").unwrap()
}

fn request(edits: Option<Value>) -> LLMRequest {
    let mut req = LLMRequest::new(model()).system("You are concise.").prompt("Say hello.");
    req.cache = Some(CachePolicy::none());
    req.generation = Some(GenerationOptions { max_tokens: Some(20.0), ..Default::default() });
    if let Some(edits) = edits {
        req = req.provider_option("contextManagement", json!({ "edits": edits }));
    }
    req
}

async fn betas(req: &LLMRequest) -> String {
    Client::new().compile(req).await.unwrap().prepared.headers.get("anthropic-beta").cloned().unwrap_or_default()
}

#[tokio::test]
async fn context_editing_is_opt_in() {
    let req = request(None);
    let body = compile_body(&req).await.unwrap();
    assert!(body.get("context_management").is_none(), "no edits declared, none sent: {body}");
    assert_eq!(betas(&req).await, "interleaved-thinking-2025-05-14");
}

#[tokio::test]
async fn clear_tool_uses_lowers_with_its_own_beta() {
    let req = request(Some(json!([{
        "type": "clear_tool_uses_20250919",
        "trigger": {"type": "input_tokens", "value": 100000},
        "keep": {"type": "tool_uses", "value": 3},
        "clearAtLeast": {"type": "input_tokens", "value": 20000},
        "excludeTools": ["memory"],
        "clearToolInputs": true
    }])));
    let body = compile_body(&req).await.unwrap();
    assert_eq!(
        body["context_management"],
        json!({"edits": [{
            "type": "clear_tool_uses_20250919",
            "trigger": {"type": "input_tokens", "value": 100000},
            "keep": {"type": "tool_uses", "value": 3},
            "clear_at_least": {"type": "input_tokens", "value": 20000},
            "exclude_tools": ["memory"],
            "clear_tool_inputs": true
        }]})
    );
    let betas = betas(&req).await;
    assert!(betas.contains("context-management-2025-06-27"), "{betas}");
    assert!(!betas.contains("compact-2026-01-12"), "clearing is not compaction: {betas}");
}

#[tokio::test]
async fn clear_tool_uses_accepts_defaults_shorthand_and_snake_case() {
    // Bare type = API defaults (trigger 100k, keep 3). Numbers are shorthand for
    // the typed knob; snake_case keys pass through under their wire names.
    let body = compile_body(&request(Some(json!([{"type": "clear_tool_uses_20250919"}])))).await.unwrap();
    assert_eq!(body["context_management"], json!({"edits": [{"type": "clear_tool_uses_20250919"}]}));

    let body = compile_body(&request(Some(json!([{
        "type": "clear_tool_uses_20250919",
        "trigger": {"type": "tool_uses", "value": 40},
        "keep": 5,
        "clear_at_least": 10000
    }]))))
    .await
    .unwrap();
    assert_eq!(
        body["context_management"]["edits"][0],
        json!({
            "type": "clear_tool_uses_20250919",
            "trigger": {"type": "tool_uses", "value": 40},
            "keep": {"type": "tool_uses", "value": 5},
            "clear_at_least": {"type": "input_tokens", "value": 10000}
        })
    );
}

#[tokio::test]
async fn clear_thinking_keep_all_and_turns() {
    for (keep, wire) in [
        (json!("all"), json!("all")),
        (json!({"type": "thinking_turns", "value": 3}), json!({"type": "thinking_turns", "value": 3})),
        (json!(2), json!({"type": "thinking_turns", "value": 2})),
    ] {
        let req = request(Some(json!([{"type": "clear_thinking_20251015", "keep": keep}])));
        let body = compile_body(&req).await.unwrap();
        assert_eq!(body["context_management"]["edits"][0]["keep"], wire);
        assert!(betas(&req).await.contains("context-management-2025-06-27"));
    }
}

#[tokio::test]
async fn thinking_edit_is_moved_first_and_betas_combine() {
    // The API requires clear_thinking first when strategies combine; declaring it
    // last must not 400. Compaction alongside clearing carries both betas.
    let req = request(Some(json!([
        {"type": "clear_tool_uses_20250919"},
        {"type": "compact_20260112", "trigger": {"type": "input_tokens", "value": 150000}},
        {"type": "clear_thinking_20251015", "keep": "all"}
    ])));
    let body = compile_body(&req).await.unwrap();
    let types: Vec<&str> =
        body["context_management"]["edits"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["clear_thinking_20251015", "clear_tool_uses_20250919", "compact_20260112"]);
    let betas = betas(&req).await;
    assert!(betas.contains("context-management-2025-06-27"), "{betas}");
    assert!(betas.contains("compact-2026-01-12"), "{betas}");
}

#[tokio::test]
async fn invalid_edits_are_rejected_locally() {
    for edits in [
        json!([{"type": "clear_everything"}]),
        json!([{"type": "clear_tool_uses_20250919"}, {"type": "clear_tool_uses_20250919"}]),
        json!([{"type": "clear_thinking_20251015", "keep": {"type": "thinking_turns", "value": 0}}]),
        json!([{"type": "clear_thinking_20251015", "keep": "none"}]),
        json!([{"type": "clear_tool_uses_20250919", "excludeTools": [42]}]),
        json!([{"type": "clear_tool_uses_20250919", "trigger": {"type": "chars", "value": 10}}]),
        json!([{"type": "clear_tool_uses_20250919", "clearToolInputs": "yes"}]),
        json!([{"type": "compact_20260112", "trigger": {"type": "input_tokens", "value": 1000}}]),
    ] {
        assert!(compile_body(&request(Some(edits.clone()))).await.is_err(), "must reject {edits}");
    }
}

// ---------------------------------------------------------------------------------------------
// Prefix-stability + cache-payoff fixture (deterministic, no provider)
// ---------------------------------------------------------------------------------------------

const TURNS: usize = 30;
const RESULT_CHARS: usize = 8_000; // ~2,000 estimated tokens per tool result

fn tool_turn(index: usize) -> Vec<Message> {
    vec![
        Message::assistant(vec![ContentPart::ToolCall(ToolCallPart {
            id: format!("call_{index}"),
            name: "read".into(),
            namespace: None,
            input: json!({"path": format!("src/file_{index}.rs")}),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })]),
        Message::tool(ToolResultPart {
            id: format!("call_{index}"),
            name: "read".into(),
            namespace: None,
            result: ToolResultValue::text(format!("turn {index} ").repeat(RESULT_CHARS / 8)),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        }),
    ]
}

fn long_request(turns: usize, edits: Option<Value>) -> LLMRequest {
    let mut req = LLMRequest::new(model()).system("You are a coding agent. ".repeat(200)).prompt("Fix the bug.");
    req.generation = Some(GenerationOptions { max_tokens: Some(1024.0), ..Default::default() });
    req.tools.push(ToolEntry::Tool(ToolDefinition::new(
        "read",
        "Read a file.",
        json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
    )));
    for i in 0..turns {
        req.messages.extend(tool_turn(i));
    }
    if let Some(edits) = edits {
        req = req.provider_option("contextManagement", json!({ "edits": edits }));
    }
    req
}

fn common_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

fn count_cache_control(body: &Value) -> usize {
    match body {
        Value::Object(o) => o.iter().map(|(k, v)| (k == "cache_control") as usize + count_cache_control(v)).sum(),
        Value::Array(a) => a.iter().map(count_cache_control).sum(),
        _ => 0,
    }
}

/// Append-only growth must keep the serialized prefix byte-identical (that is what
/// every provider's exact-prefix cache matches on), the breakpoint budget must
/// hold, and opting into context editing must not disturb the prefix: the edit
/// declaration rides at the tail of the body.
#[tokio::test]
async fn prefix_stability_fixture() {
    let before = compile_text(&long_request(TURNS, None)).await.unwrap();
    let after = compile_text(&long_request(TURNS + 1, None)).await.unwrap();
    let shared = common_prefix(&before, &after);
    let ratio = shared as f64 / before.len() as f64;
    println!("prefix fixture: {} -> {} bytes, common prefix {shared} ({:.4})", before.len(), after.len(), ratio);
    assert!(ratio > 0.98, "append-only turn must reuse >98% of the prefix, got {ratio:.4}");

    let body: Value = serde_json::from_str(&before).unwrap();
    let breakpoints = count_cache_control(&body);
    println!("prefix fixture: {breakpoints} cache breakpoints");
    assert!((1..=4).contains(&breakpoints), "auto policy within the 4-breakpoint cap, got {breakpoints}");
    assert_eq!(body["system"][0]["cache_control"], json!({"type": "ephemeral"}), "system survives compaction/clearing");

    let edited = compile_text(&long_request(
        TURNS,
        Some(json!([{"type": "clear_tool_uses_20250919", "clearAtLeast": 20000, "keep": 3}])),
    ))
    .await
    .unwrap();
    let shared = common_prefix(&before, &edited);
    println!("prefix fixture: context-editing opt-in shares {shared}/{} prefix bytes", before.len());
    assert!(shared as f64 / before.len() as f64 > 0.99, "opt-in declaration must not bust the cached prefix");
}

/// Cache-payoff arithmetic for one clearing batch, at Anthropic's published
/// multipliers (cache read 0.1x, 5-minute cache write 1.25x base input).
/// Clearing `cleared` tokens invalidates the prefix after the clear point, so
/// the surviving suffix is rewritten once; every later turn then reads
/// `cleared` fewer tokens. The fixture pins the break-even so `clear_at_least`
/// can be chosen from numbers instead of vibes. Estimates only — no provider
/// tokens are claimed.
#[test]
fn clear_at_least_payoff_fixture() {
    // Fixture history: 30 results x ~2,000 tok, keep 3 -> 27 cleared.
    let cleared = (TURNS - 3) as f64 * (RESULT_CHARS / 4) as f64;
    let suffix_rewrite = 3.0 * (RESULT_CHARS / 4) as f64; // kept tail rewritten once
    let write_premium = suffix_rewrite * 1.25;
    let saving_per_turn = cleared * 0.1; // those tokens no longer cache-read each turn
    let break_even_turns = write_premium / saving_per_turn;
    println!(
        "payoff fixture: cleared {cleared:.0} tok, one-time rewrite premium {write_premium:.0} tok-eq, \
         saving {saving_per_turn:.0} tok-eq/turn, break-even {break_even_turns:.2} turns"
    );
    assert!(cleared >= 20_000.0, "fixture batch clears the declared clear_at_least gate");
    assert!(break_even_turns < 2.0, "a 20k+ batch pays back within two turns, got {break_even_turns:.2}");
    // The gate matters: a small batch (clear 2k, rewrite a 54k suffix) does not.
    let small_break_even = (54_000.0 * 1.25) / (2_000.0 * 0.1);
    assert!(small_break_even > 100.0, "tiny clears never pay back: {small_break_even:.0} turns");
}

/// Micro-benchmark: request compilation cost on the long-history fixture.
/// Ignored by default (timing); run with `-- --ignored --nocapture`.
#[tokio::test]
#[ignore = "timing micro-benchmark"]
async fn bench_compile_long_history() {
    let req = long_request(TURNS, Some(json!([{"type": "clear_tool_uses_20250919", "clearAtLeast": 20000}])));
    let start = std::time::Instant::now();
    let mut bytes = 0usize;
    for _ in 0..200 {
        bytes += compile_text(&req).await.unwrap().len();
    }
    let elapsed = start.elapsed();
    println!("bench: 200 compiles of {}-byte body in {elapsed:?} ({:?}/compile)", bytes / 200, elapsed / 200);
}
