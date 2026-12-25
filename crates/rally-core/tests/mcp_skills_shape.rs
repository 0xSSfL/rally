//! MCP skill shape, name collisions, URI addressing and versioned approval (#66201/#66210/#66220/#66731).

use rally_core::skill_discovery::{McpSkillRejection, mcp_approval_resources, parse_mcp_skill, parse_skill_address};
use rally_core::skills::{mcp_instructions, mcp_skills, with_mcp};
use serde_json::json;

fn entry(server: &str, uri: &str, name: &str, files: Vec<(&str, &str)>) -> rally_core::skill_discovery::McpSkill {
    let resources: Vec<_> = files
        .into_iter()
        .map(|(uri, digest)| json!({ "uri": uri, "digest": digest, "size": 1 }))
        .collect();
    parse_mcp_skill(
        server,
        serde_json::from_value(json!({
            "uri": uri,
            "frontmatter": { "name": name, "description": format!("{name} description") },
            "resources": resources,
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn listed_mcp_skills_become_virtual_entries_without_reading_files() {
    let skill = entry("docs", "skill://acme/deploy/SKILL.md", "deploy", vec![("skill://acme/deploy/SKILL.md", "sha256:m")]);
    let set = mcp_skills(vec![skill]);
    assert_eq!(set.skills.len(), 1);
    let listed = &set.skills[0];
    assert_eq!(listed.id, "docs:deploy");
    assert!(listed.path.to_string_lossy().starts_with("skill://docs:deploy/SKILL.md#"));
    assert!(listed.content.is_empty());
    let version = &set.origins["docs:deploy"].version;
    assert!(version.starts_with("sha256:") && version.len() == 71);
    assert!(mcp_instructions(&set, "docs:deploy", "body").starts_with("This skill comes from MCP server \"docs\""));
}

#[test]
fn same_named_skills_from_one_server_are_not_dropped() {
    let a = entry("docs", "skill://acme/billing/refunds/SKILL.md", "refunds", vec![("skill://acme/billing/refunds/SKILL.md", "sha256:m")]);
    let b = entry("docs", "skill://acme/support/refunds/SKILL.md", "refunds", vec![("skill://acme/support/refunds/SKILL.md", "sha256:m")]);
    let set = mcp_skills(vec![a, b]);
    assert_eq!(set.skills.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["docs:billing.refunds", "docs:support.refunds"]);
    let merged = with_mcp(Vec::new(), &set);
    assert_eq!(merged.len(), 2);
}

#[test]
fn a_skill_can_be_addressed_by_uri_and_is_approved_per_version() {
    assert_eq!(
        parse_skill_address("docs:skill://acme/billing/refunds/SKILL.md"),
        Some(("docs".into(), "skill://acme/billing/refunds/SKILL.md".into()))
    );
    assert_eq!(parse_skill_address("docs:deploy"), None);
    let (resources, save) = mcp_approval_resources("docs:deploy", "sha256:abc");
    assert_eq!(resources[1], "docs:deploy@sha256:abc");
    assert_eq!(save, vec!["docs:deploy@sha256:abc".to_string()]);
}

#[test]
fn dynamic_skills_are_not_registered() {
    let dynamic: rally_core::skill_discovery::McpSkillEntry = serde_json::from_value(json!({
        "uri": "skill://acme/live/SKILL.md",
        "frontmatter": { "name": "live", "description": "Generated" },
        "resources": "dynamic",
    }))
    .unwrap();
    assert!(matches!(parse_mcp_skill("docs", dynamic), Err(McpSkillRejection::Dynamic)));
}
