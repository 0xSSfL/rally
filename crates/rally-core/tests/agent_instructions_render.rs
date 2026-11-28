//! Rendering of agent instructions on selection switches (#63669, #65034).

use rally_core::agent::{Agent, AgentInstructions};
use rally_core::instructions::{Read, agent_instruction_value, agent_source, agent_switch_text};

fn agent(id: &str, name: &str, instructions: AgentInstructions) -> Agent {
    Agent { id: id.into(), name: name.into(), instructions: Some(instructions), ..Agent::default_for(id) }
}

#[test]
fn initial_instructions_are_added_as_a_tagged_update() {
    let build = agent("build", "Build", AgentInstructions::Text("Be kind.".into()));
    let source = agent_source(&build);
    let Read::Value(value) = &source.read else { panic!("expected a value") };
    assert_eq!(
        (source.initial)(value).unwrap(),
        "<system-update>\nYou are the Build agent. Follow these instructions while you are the Build agent:\n\nBe kind.\n</system-update>"
    );
    assert!(!build.system.as_deref().is_some_and(|s| s.contains("Be kind.")), "instructions are not a system override");
}

#[test]
fn switching_away_sends_the_unselected_text_once() {
    let plan = agent(
        "plan",
        "Plan",
        AgentInstructions::Selected { selected: "Plan rules".into(), unselected: "Left Plan mode".into() },
    );
    let build = Agent::default_for("build");
    assert_eq!(
        agent_switch_text(Some(&plan), Some(&build)),
        Some("<system-update>\nLeft Plan mode\n</system-update>".into())
    );
    assert_eq!(
        agent_switch_text(None, Some(&plan)),
        Some("<system-update>\nPlan rules\n</system-update>".into())
    );

    let source = agent_source(&plan);
    let before = serde_json::to_value(agent_instruction_value(&plan).unwrap()).unwrap();
    // Without instructions the source is removed, which renders the unselected text once.
    assert_eq!((source.removed)(&before), agent_switch_text(Some(&plan), Some(&build)));
    assert!(matches!(agent_source(&build).read, Read::Removed));
}

#[test]
fn a_direct_switch_between_two_instructed_agents_is_one_update() {
    let plan = agent(
        "plan",
        "Plan",
        AgentInstructions::Selected { selected: "Plan rules".into(), unselected: "Left Plan".into() },
    );
    let review = agent(
        "review",
        "Review",
        AgentInstructions::Selected { selected: "Review rules".into(), unselected: "Left Review".into() },
    );
    let text = agent_switch_text(Some(&plan), Some(&review)).unwrap();
    assert!(text.contains("Left Plan"));
    assert!(text.contains("Review rules"));
    assert_eq!(text.matches("<system-update>").count(), 2);
}
