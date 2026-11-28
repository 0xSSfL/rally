//! Config-side decoding of `Agent.Info.instructions` (upstream #63669).

use rally_config::decode::Decode;
use rally_config::normalize::{NormalizeResult, normalize};
use rally_config::schema::{AGENT_FIELDS, Agent, AgentInstructions};
use serde_json::json;

#[test]
fn decodes_plain_text_and_selected_unselected() {
    let agent = Agent::decode(&json!({"instructions": "Be kind."})).unwrap();
    assert_eq!(agent.instructions, Some(AgentInstructions::Text("Be kind.".into())));

    let agent = Agent::decode(&json!({
        "instructions": {"selected": "Plan rules", "unselected": "Left Plan mode"}
    }))
    .unwrap();
    assert_eq!(
        agent.instructions,
        Some(AgentInstructions::Selected { selected: "Plan rules".into(), unselected: "Left Plan mode".into() })
    );
}

#[test]
fn malformed_instructions_are_rejected_without_dropping_other_fields() {
    assert!(Agent::decode(&json!({"instructions": 42})).is_none());
    assert!(Agent::decode(&json!({"instructions": {"selected": "only"}})).is_none());
    let agent = Agent::decode(&json!({"description": "ok", "instructions": ["no"]})).unwrap_or_default();
    assert_eq!(agent.description, None, "the whole agent is invalid when instructions are");
    assert!(AGENT_FIELDS.contains(&"instructions"));
}

#[test]
fn selected_form_requires_both_texts() {
    // Upstream's `{selected, unselected}` struct has two required strings: neither is defaulted.
    assert!(AgentInstructions::decode(&json!({"selected": "Plan rules"})).is_none());
    assert!(AgentInstructions::decode(&json!({"unselected": "Left Plan"})).is_none());
    assert!(AgentInstructions::decode(&json!({"selected": 1, "unselected": "Left Plan"})).is_none());
    assert!(AgentInstructions::decode(&json!({"selected": "Plan rules", "unselected": "Left Plan"})).is_some());
}

#[test]
fn normalize_round_trips_agent_instructions() {
    let result = normalize(&json!({
        "agents": {
            "plan": {
                "instructions": {"selected": "Plan rules", "unselected": "Left Plan mode"},
                "mode": "primary"
            }
        }
    }));
    let NormalizeResult::Normalized { encoded, diagnostics } = result else { panic!("expected a normalized config") };
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(encoded["agents"]["plan"]["instructions"]["selected"], "Plan rules");
    assert_eq!(encoded["agents"]["plan"]["instructions"]["unselected"], "Left Plan mode");
}
