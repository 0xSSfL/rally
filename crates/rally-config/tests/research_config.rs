//! The additive `research` policy decodes next to the existing `websearch` provider enum without
//! changing it. Unrun in the team sandbox; the Lead runs
//! `cargo test -p rally-config --test research_config` after closure.

use rally_config::schema::{Info, Research, WebSearch};
use serde_json::json;

#[test]
fn research_policy_is_additive_and_backward_compatible() {
    let info = Info::from_value(&json!({
        "websearch": {"provider": "firecrawl"},
        "research": {
            "enabled": true,
            "max_rounds_per_turn": 8,
            "max_searches_per_round": 8,
            "max_fetches_per_round": 4,
            "max_in_flight_per_turn": 4,
            "max_in_flight_per_provider": 2,
            "max_inline_bytes_per_round": 98304,
            "max_provider_attempts_per_turn": 16,
            "fallback": {"enabled": true, "max_attempts": 3, "providers": ["exa", "tavily"]}
        }
    }))
    .expect("valid config");
    let research = info.research.expect("research decoded");
    assert_eq!(research.enabled, Some(true));
    assert_eq!(research.max_rounds_per_turn, Some(8));
    assert_eq!(research.max_searches_per_round, Some(8));
    assert_eq!(research.max_fetches_per_round, Some(4));
    assert_eq!(research.max_in_flight_per_turn, Some(4));
    assert_eq!(research.max_in_flight_per_provider, Some(2));
    assert_eq!(research.max_inline_bytes_per_round, Some(98_304));
    assert_eq!(research.max_provider_attempts_per_turn, Some(16));
    let fallback = research.fallback.expect("fallback decoded");
    assert_eq!(fallback.enabled, Some(true));
    assert_eq!(fallback.max_attempts, Some(3));
    assert_eq!(fallback.providers, Some(vec!["exa".to_string(), "tavily".to_string()]));
    // The existing selection enum is untouched.
    assert_eq!(info.websearch, Some(WebSearch::Provider("firecrawl".into())));
}

#[test]
fn absent_research_keeps_todays_behavior() {
    let info = Info::from_value(&json!({"websearch": false})).expect("valid config");
    assert!(info.research.is_none());
    assert_eq!(info.websearch, Some(WebSearch::Disabled));
    let info = Info::from_value(&json!({})).expect("valid config");
    assert!(info.research.is_none());
    assert!(info.websearch.is_none());
}

#[test]
fn partial_research_policy_decodes() {
    let info = Info::from_value(&json!({"research": {"enabled": true}})).expect("valid config");
    assert_eq!(info.research, Some(Research { enabled: Some(true), ..Research::default() }));
}

#[test]
fn invalid_research_values_fail_the_document() {
    assert!(Info::from_value(&json!({"research": {"max_searches_per_round": -1}})).is_none());
    assert!(Info::from_value(&json!({"research": {"max_searches_per_round": 0}})).is_none());
    assert!(Info::from_value(&json!({"research": {"enabled": "yes"}})).is_none());
    assert!(Info::from_value(&json!({"research": {"fallback": {"providers": "exa"}}})).is_none());
}

#[test]
fn research_survives_normalization() {
    let result = rally_config::normalize::normalize(&json!({
        "research": {"enabled": true, "max_searches_per_round": 8, "fallback": {"enabled": true, "providers": ["exa"]}}
    }));
    let rally_config::normalize::NormalizeResult::Normalized { encoded, diagnostics } = result else {
        panic!("the document should normalize");
    };
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(encoded["research"]["enabled"], json!(true));
    assert_eq!(encoded["research"]["max_searches_per_round"], json!(8));
    assert_eq!(encoded["research"]["fallback"]["providers"], json!(["exa"]));
}
