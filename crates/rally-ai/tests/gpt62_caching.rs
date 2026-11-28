//! Port of upstream 2.3.2's GPT-6.2 prompt-caching fix (#64542, #64544): every Responses route sends the
//! system prompt as a leading developer message in `input` and emits no top-level `instructions`, so the
//! prefix a normal step caches is the one `/responses/compact` reads. Non-Responses protocols are untouched.

use rally_ai::protocols::{anthropic_messages as am, open_responses as orp, openai_chat as oc, openai_responses as oai};
use rally_ai::route::auth;
use rally_ai::testing::compile_body;
use rally_ai::*;
use serde_json::{json, Value};

const SYSTEM: &str = "You are a concise, factual assistant.";

fn package(name: &str, id: &str, extra: Value) -> LanguageModel {
    let mut s = json!({"apiKey": "test"}).as_object().unwrap().clone();
    s.extend(extra.as_object().unwrap().clone());
    rally_ai::providers::language_model(&format!("@opencode/ai/providers/{name}"), id, &s).unwrap()
}

/// Every provider reaching a Responses route, including Copilot sign-in and Zen's OpenAI-compatible route.
fn responses_models() -> Vec<(&'static str, LanguageModel)> {
    vec![
        ("openai API key", oai::route().base_url(Some("https://api.openai.test/v1/".into())).auth(auth::none()).model("gpt-6.2-sol").unwrap()),
        ("Zen / OpenAI-compatible", orp::compatible_route().provider("opencode").base_url(Some("https://zen.test/v1".into())).auth(auth::none()).model("gpt-6.2-sol").unwrap()),
        ("GitHub Copilot", package("openai-compatible-responses", "gpt-6.2-sol", json!({"baseURL": "https://api.githubcopilot.test", "provider": "github-copilot"}))),
        ("Azure", package("azure/responses", "gpt-6.2-sol", json!({"resourceName": "test", "apiVersion": "v1"}))),
        ("OpenRouter", package("openrouter/responses", "openai/gpt-6.2-sol", json!({}))),
        ("xAI", package("xai", "grok-4.7", json!({}))),
        ("Alibaba", package("alibaba/responses", "qwen3-max", json!({"region": "cn-beijing"}))),
        ("Meta", package("meta/responses", "llama-5", json!({}))),
        ("DigitalOcean", package("digitalocean/responses", "openai-gpt-6.2-sol", json!({}))),
        ("Venice", package("venice/responses", "openai-gpt-6.2-sol", json!({}))),
    ]
}

fn assert_system_leads(body: &Value, name: &str) {
    assert!(body.get("instructions").is_none(), "{name}: top-level instructions must be gone: {body}");
    assert_eq!(
        body["input"][0],
        json!({"type": "message", "role": "developer", "content": SYSTEM}),
        "{name}: system prompt must lead input"
    );
}

/// Upstream `openai-responses.test.ts` / `openai-compatible-responses.test.ts`: the system prompt moves from
/// `instructions` into a leading developer message, on all Routes using the shared Responses lowering.
#[tokio::test]
async fn system_prompt_leads_input_on_every_responses_route() {
    for (name, model) in responses_models() {
        let req = LLMRequest::new(model).system(SYSTEM).prompt("Say hi.");
        let body = compile_body(&req).await.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_system_leads(&body, name);
        assert_eq!(body["input"][1]["role"], "user", "{name}: normal messages must follow the developer message");
    }
}

/// A compaction request goes through the same lowering as a normal step, so it reads the cached prefix.
#[tokio::test]
async fn compaction_request_shares_the_normal_prefix() {
    let model = oai::route().base_url(Some("https://api.openai.test/v1/".into())).auth(auth::none()).model("gpt-6.2-sol").unwrap();
    let normal = compile_body(&LLMRequest::new(model.clone()).system(SYSTEM).prompt("Say hi.")).await.unwrap();
    assert_system_leads(&normal, "normal step");

    let mut req = LLMRequest::new(model).system(SYSTEM);
    req.messages.push(Message::assistant(vec![ContentPart::Compaction(CompactionPart {
        provider: "openai".into(),
        id: Some("cmp_1".into()),
        encrypted: Some("enc".into()),
        text: None,
    })]));
    req.messages.push(Message::user_text("continue"));
    let body = compile_body(&req).await.unwrap();
    assert_system_leads(&body, "compaction");
    assert_eq!(body["input"][0], normal["input"][0]);
    assert_eq!(body["input"][1]["type"], "compaction");
}

/// Upstream `explicit-compaction.test.ts`: `/compact` echoes the leading developer message; the replayed
/// Responses window drops that one echo because the request leads with its own system prompt instead.
#[tokio::test]
async fn echoed_developer_message_is_dropped_from_the_replayed_window() {
    let model = oai::route().base_url(Some("https://api.openai.test/v1/".into())).auth(auth::none()).model("gpt-6.2-sol").unwrap();
    let window: Vec<Message> = serde_json::from_value(json!([
        {"role": "system", "content": [{"type": "text", "text": SYSTEM}]},
        {"role": "user", "content": [{"type": "text", "text": "before"}]},
        {"role": "assistant", "content": [{"type": "compaction", "provider": "openai", "encrypted": "enc"}]},
    ]))
    .unwrap();
    let mut req = LLMRequest::new(model.clone()).system(SYSTEM);
    req.messages = window.clone();
    let body = compile_body(&req).await.unwrap();
    let developers = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "message" && i["role"] == "developer")
        .count();
    assert_eq!(developers, 1, "the echoed system prompt must not be replayed twice: {body}");
    assert_system_leads(&body, "replay");
    assert_eq!(body["input"][2]["type"], "compaction");

    // Without a compaction to replay, a system message in history is not an echo: keep it.
    let mut plain = LLMRequest::new(model).system(SYSTEM);
    plain.messages = window[..1].to_vec();
    let body = compile_body(&plain).await.unwrap();
    assert_eq!(body["input"].as_array().unwrap().len(), 2);
    assert!(body["input"][1].as_object().unwrap().contains_key("content"));
    assert_eq!(body["input"][1]["role"], "developer");
}

/// Chat Completions and Anthropic Messages keep their own system shape.
#[tokio::test]
async fn other_protocols_are_unchanged() {
    let chat = oc::route().base_url(Some("https://api.openai.test/v1/".into())).auth(auth::none()).model("gpt-5.4").unwrap();
    let body = compile_body(&LLMRequest::new(chat).system(SYSTEM).prompt("hi")).await.unwrap();
    assert_eq!(body["messages"][0], json!({"role": "system", "content": SYSTEM}));
    assert!(body.get("input").is_none());

    let messages = am::route().auth(auth::none()).model("claude-sonnet-4-5").unwrap();
    let body = compile_body(&LLMRequest::new(messages).system(SYSTEM).prompt("hi")).await.unwrap();
    assert_eq!(body["system"][0]["type"], "text");
    assert_eq!(body["system"][0]["text"], json!(SYSTEM));
    assert!(body.get("input").is_none());
}
