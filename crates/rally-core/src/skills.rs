//! Skills (`core/skill.ts`, `core/plugin/skill.ts`, `core/config/plugin/skill.ts`, compatibility roots).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine;
use indexmap::IndexMap;
use parking_lot::Mutex;
use rally_config::sources::{Skill, SkillSource};

use crate::location::Location;
use crate::skill_discovery::{McpSkill, mcp_skill_ids};

const RALLY_CONTENT: &str = include_str!("../../../assets/skill/rally.md");
const REPORT_CONTENT: &str = include_str!("../../../assets/skill/report.md");
const TEAM_CONTENT: &str = include_str!("../../../assets/skill/team.md");
const DESIGN_CONTENT: &str = include_str!("../../../assets/skill/design.md");
const DESIGN_PRINCIPLES_CONTENT: &str = include_str!("../../../assets/skill/design-principles.md");
const PROJECT_GOALS_CONTENT: &str = include_str!("../../../assets/skill/project-goals.md");
const EMPIRICAL_RESEARCH_CONTENT: &str =
    include_str!("../../../assets/skill/empirical-research.md");
/// `BrowserSkill.info.content` (plugin-browser/src/skill.ts), its operation list included.
const BROWSER_CONTENT: &str = include_str!("../../../assets/skill/browser.md");
const BROWSER_DESCRIPTION: &str = "In-app browser fast path: “open Chrome/browser” means Rally tab; narrate briefly, do NOT load this skill first — immediately call tools.browser.tabs.open({url}) (signatures are pinned in the catalog), batch follow-ups in one execute program, and answer from the returned title/URL or find result. Load this skill only for advanced work: screenshots, console/network, design inspect, downloads/uploads, or failures.";
pub const RALLY_DESCRIPTION: &str = "Use this skill for any question about rally itself — how it works, configuring it, its CLI, TUI, HTTP API, agents, commands, skills, tools, permissions, MCP servers, providers and models, sessions and storage, plugins, the background service, and the fleet/Connect features — and for contributing to the rally codebase.";
const DESIGN_DESCRIPTION: &str = concat!(
    "Design and review app interfaces with a screenshot-first critique loop: visual hierarchy, spacing and type systems, colour/contrast and dark mode, component patterns (centered popups only for consequential flows, inline morphing controls for reversible ones, context chips for quotes/attachments, collapsed tool cards, separated settings cards), motion, RTL/i18n, and accessibility. ",
    "Use proactively whenever building or changing anything a user sees or touches — screens, panels, dialogs, composers, settings, landing pages, empty/loading/error states — and when reviewing a screenshot or UI for defects like floating panes, raw markup leaks, duplicated metadata, or inline confirm cards.\n\n",
    "Examples:\n",
    "- user: \"Make this settings page look better\" → hierarchy/spacing/token pass, render screenshots at wide and narrow sizes, critique, iterate\n",
    "- user: \"Why does this terminal look like it is floating?\" → name the defect from the screenshot, fix docking inside the existing grammar, prove with before/after at real sizes\n",
    "- user: \"Add an install confirmation\" → installing is reversible, so no popup: the row morphs inline with size/cost on it, progress, verifying, installed, error with retry",
);
const DESIGN_PRINCIPLES_DESCRIPTION: &str = concat!(
    "Decide user-facing tradeoffs the way the owner would: interruption matches consequence (centered popup only for consequential flows, inline morphing controls for reversible ones), one surface per thing, rendered never raw, features work by default, screenshots and owner approval before ship. ",
    "Use proactively whenever proposing, building, or reviewing anything a user sees, when two good options conflict, or when a decision might otherwise be re-asked instead of settled in the skill file.\n\n",
    "Examples:\n",
    "- user: \"Add a confirmation before installing\" → reversible action, so the row morphs inline with progress instead of interrupting with a popup\n",
    "- user: \"Where should the version live?\" → one surface per thing: pick one home, link from elsewhere, delete the duplicate",
);
const PROJECT_GOALS_DESCRIPTION: &str = concat!(
    "Judge what to work on and whether a result is good enough against measurable project goals: main always green, proof attached to every PR, revert rate, time-to-proof, fast checks, visible native-test debt, no repeated corrections. ",
    "Use proactively when choosing or scoping work, prioritising a backlog, or reporting whether a change actually improved anything.\n\n",
    "Examples:\n",
    "- user: \"Is this PR ready?\" → check proof attached, exact-commit CI green, unproven parts labelled\n",
    "- user: \"What should we do next?\" → pick the ticket that moves a measured goal, name the measure",
);
const EMPIRICAL_RESEARCH_DESCRIPTION: &str = concat!(
    "Find out what is true before building on it: falsifiable hypothesis, baseline benchmark on current code, smallest change, same benchmark again, keep only what wins; research existing harnesses and open source first, prove in real conditions, A/B every skill and rule. ",
    "Use proactively before any improvement, optimisation, or adoption decision, and whenever a claim needs evidence instead of intuition.\n\n",
    "Examples:\n",
    "- user: \"Make lint faster\" → benchmark the current lint first, change, re-run the identical benchmark, honest table\n",
    "- user: \"Should we adopt this tool?\" → verify capability, licence, and maturity at the source; build only for a demonstrated gap",
);
const REPORT_DESCRIPTION: &str = "Use when the user wants to report a rally issue or bug. Collect standard diagnostics, add user-specific reproduction context, and publish the issue with GitHub CLI.";
const TEAM_DESCRIPTION: &str = concat!(
    "Coordinate a small team of agents through rally's durable team generation: open a generation, decompose work into task-board rows with disjoint write scopes and dependencies, spawn workers and an independent reviewer when the work needs one, exchange directed peer/Lead messages, track claims, review structured findings, and close the team cleanly. ",
    "Use proactively when a feature or refactor spans several files or crates, when parallel workers must divide work none can see all at once, or when a finished branch needs an independent reviewer.\n\n",
    "Examples:\n",
    "- user: \"Build this multi-crate feature with a few agents\" → team_open, board rows, spawn workers with generationID\n",
    "- user: \"Split this refactor across files\" → disjoint writeScopes, dependencies, claim each row\n",
    "- user: \"Have another agent review this branch\" → admit the reviewer, team_review_update, relay findings\n",
    "- user: \"My workers keep overwriting each other\" → use the board and claims instead of shared files",
);

fn os_type() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows_NT",
        other => other,
    }
}

fn os_release() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default()
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}

fn report_content(version: &str, channel: &str, plugins: &[String]) -> String {
    let terminal = ["TERM_PROGRAM", "TERM", "COLORTERM"]
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| format!("{k}={v}")))
        .collect::<Vec<_>>()
        .join(", ");
    let terminal = if terminal.is_empty() { "Unavailable: terminal environment variables are not set".to_string() } else { terminal };
    let shell = std::env::var("SHELL")
        .or_else(|_| std::env::var("ComSpec"))
        .or_else(|_| std::env::var("COMSPEC"))
        .unwrap_or_else(|_| "Unavailable: shell environment variable is not set".into());
    let mut sorted = plugins.to_vec();
    sorted.sort();
    [
        REPORT_CONTENT.to_string(),
        String::new(),
        "## Runtime Diagnostics Snapshot".into(),
        String::new(),
        "These values were captured when the built-in report skill was registered. Verify them before publishing.".into(),
        String::new(),
        format!("- rally version: {version}"),
        format!("- install/channel: {channel}"),
        format!(
            "- OS: {} {} ({} {}{})",
            os_type(),
            os_release(),
            crate::instructions::js_platform(),
            arch(),
            if emulated_on_arm64() { ", emulated on ARM64" } else { "" }
        ),
        format!("- Terminal: {terminal}"),
        format!("- Shell: {shell}"),
        format!("- Active plugins: {}", if sorted.is_empty() { "None found in config".to_string() } else { sorted.join(", ") }),
    ]
    .join("\n")
}

/// All skills for a location, later sources replacing earlier ones by id (without plugins; see
/// `Plugins::skills`).
pub async fn list(location: &Location, global: &rally_util::Global, version: &str) -> Vec<Skill> {
    with_configured(builtin(location, version), location, global).await
}

/// The built-in skills (`opencode.skill`, a `pre` internal plugin).
pub fn builtin(location: &Location, version: &str) -> Vec<Skill> {
    builtin_with(version, &configured_plugins(location))
}

/// The configured plugin targets the report skill lists (`configuredPlugins`).
pub fn configured_plugins(location: &Location) -> Vec<String> {
    rally_config::fold::plugins(&location.entries)
        .iter()
        .map(|p| serde_json::to_value(p).ok().and_then(|v| v.as_str().map(str::to_string).or_else(|| v["package"].as_str().map(str::to_string))).unwrap_or_default())
        .collect()
}

/// The built-in skills with the report skill's diagnostics captured for `plugins`: upstream captures them when
/// the `opencode.skill` plugin registers the skill (its activation), not on every read.
pub fn builtin_with(version: &str, plugins: &[String]) -> Vec<Skill> {
    let mut out: Vec<Skill> = Vec::new();
    for (id, name, description, path, content) in [
        ("rally", "Rally", RALLY_DESCRIPTION, "skill://rally/SKILL.md", RALLY_CONTENT.to_string()),
        ("report", "Report", REPORT_DESCRIPTION, "skill://report/SKILL.md", report_content(version, rally_util::version::CHANNEL, plugins)),
        ("team", "Team", TEAM_DESCRIPTION, "skill://team/SKILL.md", TEAM_CONTENT.to_string()),
        ("design", "Design", DESIGN_DESCRIPTION, "skill://design/SKILL.md", DESIGN_CONTENT.to_string()),
        ("design-principles", "Design Principles", DESIGN_PRINCIPLES_DESCRIPTION, "skill://design-principles/SKILL.md", DESIGN_PRINCIPLES_CONTENT.to_string()),
        ("project-goals", "Project Goals", PROJECT_GOALS_DESCRIPTION, "skill://project-goals/SKILL.md", PROJECT_GOALS_CONTENT.to_string()),
        ("empirical-research", "Empirical Research", EMPIRICAL_RESEARCH_DESCRIPTION, "skill://empirical-research/SKILL.md", EMPIRICAL_RESEARCH_CONTENT.to_string()),
    ] {
        out.push(Skill { id: id.into(), name: name.into(), description: Some(description.into()), autoinvoke: None, path: PathBuf::from(path), content, files: Vec::new() });
    }
    out
}

/// The built-in `browser` skill that the `opencode.browser` plugin adds (plugin-browser/src/skill.ts).
/// Every agent denies it until a desktop browser attaches, so the model never sees it in the CLI.
pub fn browser() -> Skill {
    Skill {
        id: "browser".into(),
        name: "Browser".into(),
        description: Some(BROWSER_DESCRIPTION.into()),
        autoinvoke: None,
        path: PathBuf::from("skill://browser/SKILL.md"),
        content: BROWSER_CONTENT.trim_end_matches('\n').to_string(),
        files: Vec::new(),
    }
}

/// Adds `skill` like the skill editor's `add` (a `Map.set`): an existing id is replaced in place.
pub fn add(skills: &mut Vec<Skill>, skill: Skill) {
    match skills.iter_mut().find(|s| s.id == skill.id) {
        Some(existing) => *existing = skill,
        None => skills.push(skill),
    }
}

/// Applies the compatibility roots and configured skill sources (`post` internal plugins) after
/// `skills`, later ids replacing earlier ones.
pub async fn with_configured(skills: Vec<Skill>, location: &Location, global: &rally_util::Global) -> Vec<Skill> {
    with_sources(skills, location, global, true, true).await
}

/// [`with_configured`] with the compatibility roots (`opencode.config.compatibility`) and the
/// configured sources (`opencode.config.skill`) individually enabled.
pub async fn with_sources(skills: Vec<Skill>, location: &Location, global: &rally_util::Global, compat: bool, config: bool) -> Vec<Skill> {
    let home = &global.home;
    let mut out: IndexMap<String, Skill> = IndexMap::new();
    for s in skills {
        out.insert(s.id.clone(), s);
    }
    // Compatibility roots register before config sources, so configured skills win (`plugin/internal.ts`).
    let (claude, agents) = location.sources.compatibility();
    for s in rally_config::sources::compatibility_skills(&claude, &agents).into_iter().filter(|_| compat) {
        out.insert(s.id.clone(), s);
    }
    let sources = if config { rally_config::sources::skill_sources(&location.entries, home, &location.directory) } else { vec![] };
    for source in sources {
        let dirs = match source {
            SkillSource::Directory { path } => vec![path],
            SkillSource::Url { url } => crate::skill_discovery::pull_cached(&global.cache, &url).await,
            // MCP skills are registered from connected servers, not from a directory on disk.
            SkillSource::Mcp { .. } => Vec::new(),
        };
        for path in dirs {
            let Ok(dir) = rally_util::fs::canonicalize(&path) else { continue };
            for s in rally_config::sources::scan_skills(&dir) {
                out.insert(s.id.clone(), s);
            }
        }
    }
    out.into_values().collect()
}

/// MCP skills registered for the session, with the metadata needed to approve them and load their
/// files by URI. Their content is not read until a skill or one of its files is used.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpSkillSet {
    pub skills: Vec<Skill>,
    pub origins: IndexMap<String, McpSkill>,
}

/// Build the skill entries a connected set of MCP servers lists. Same-named skills of one server get
/// distinct ids from their paths, so neither is silently dropped.
pub fn mcp_skills(entries: Vec<McpSkill>) -> McpSkillSet {
    let mut out = McpSkillSet::default();
    for (id, skill) in mcp_skill_ids(&entries) {
        out.skills.push(Skill {
            id: id.clone(),
            // Upstream names an MCP skill after its registered id.
            name: id.clone(),
            description: Some(skill.description.clone()),
            autoinvoke: None,
            path: PathBuf::from(mcp_skill_path(&id, &skill)),
            content: String::new(),
            // Names are known up front; contents are loaded on demand by the skill tool.
            files: skill.files.keys().map(|file| (file.clone(), String::new())).collect(),
        });
        out.origins.insert(id, skill);
    }
    out
}

/// Bridge from the entries a connected MCP server lists to rally's skill shape. Dynamic skills and
/// entries without a listed `SKILL.md` are rejected before anything is read.
pub fn listed_mcp_skills(listed: Vec<rally_mcp::manager::ListedSkill>) -> McpSkillSet {
    let entries = listed
        .into_iter()
        .filter_map(|item| {
            let value = serde_json::to_value(&item.skill).ok()?;
            let entry: crate::skill_discovery::McpSkillEntry = serde_json::from_value(value).ok()?;
            crate::skill_discovery::parse_mcp_skill(&item.server, entry).ok()
        })
        .collect();
    mcp_skills(entries)
}

/// Skills confirmed through `skills/get` are not in the location's listed set, but a later `read` of
/// one of their files still needs their metadata. Keep them by id for this process.
static RESOLVED: LazyLock<Mutex<HashMap<String, rally_tools::host::SkillInfo>>> = LazyLock::new(Default::default);

pub fn remember_resolved(skill: rally_tools::host::SkillInfo) {
    RESOLVED.lock().insert(skill.id.clone(), skill);
}

pub fn resolved(id: &str) -> Option<rally_tools::host::SkillInfo> {
    RESOLVED.lock().get(id).cloned()
}

/// The view of a skill a tool receives through `ToolHost`.
pub fn to_host_info(skill: &Skill) -> rally_tools::host::SkillInfo {
    rally_tools::host::SkillInfo {
        id: skill.id.clone(),
        name: skill.name.clone(),
        description: skill.description.clone(),
        path: skill.path.clone(),
        content: skill.content.clone(),
        files: skill.files.clone(),
    }
}

/// Metadata carried in an MCP skill's virtual path, decoded by the host when a file is read.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct McpSkillMeta {
    pub server: String,
    pub version: String,
    pub uri: String,
    pub files: Vec<String>,
}

pub fn mcp_meta_of_path(path: &Path) -> Option<McpSkillMeta> {
    let text = path.to_string_lossy();
    let (_, encoded) = text.split_once('#')?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The virtual path of a registered MCP skill carries the metadata a tool needs to approve and load
/// it later: the server, exact version and the URI of its manifest. It remains a `skill://` URI, so
/// tools keep treating the skill as in-memory.
pub fn mcp_skill_path(id: &str, origin: &McpSkill) -> String {
    let meta = serde_json::json!({
        "server": origin.server,
        "version": origin.version,
        "uri": origin.entry.uri,
        "files": origin.files.keys().collect::<Vec<_>>(),
    });
    let bytes = serde_json::to_vec(&meta).unwrap_or_default();
    format!("skill://{id}/SKILL.md#{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Add MCP skills alongside the directory/HTTP ones. `add` replaces by id in place, so an MCP skill
/// with the same id as a local skill wins without disturbing the other entries.
pub fn with_mcp(mut skills: Vec<Skill>, mcp: &McpSkillSet) -> Vec<Skill> {
    for skill in &mcp.skills {
        add(&mut skills, skill.clone());
    }
    skills
}

/// The body a model sees for an MCP skill: say where it came from, since it is not on this machine.
pub fn mcp_instructions(mcp: &McpSkillSet, id: &str, content: &str) -> String {
    match mcp.origins.get(id) {
        Some(skill) => format!("This skill comes from MCP server \"{}\", not from this machine.\n\n{}", skill.server, content),
        None => content.to_string(),
    }
}

/// Under emulation on Windows ARM64, `os.arch()` reads x64 but `PROCESSOR_IDENTIFIER` still names the
/// ARM host.
fn emulated_on_arm64() -> bool {
    cfg!(windows) && arch() == "x64" && std::env::var("PROCESSOR_IDENTIFIER").is_ok_and(|p| p.starts_with("ARM"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_discovery::parse_mcp_skill;
    use serde_json::json;

    fn mcp(server: &str, uri: &str, name: &str) -> McpSkill {
        parse_mcp_skill(
            server,
            serde_json::from_value(json!({
                "uri": uri,
                "frontmatter": { "name": name, "description": format!("{name} from {server}") },
                "resources": [{ "uri": uri, "digest": "sha256:m", "size": 1 }],
            }))
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn mcp_skills_are_virtual_and_keep_server_versions() {
        let set = mcp_skills(vec![mcp("docs", "skill://acme/deploy/SKILL.md", "deploy")]);
        let skill = &set.skills[0];
        assert_eq!(skill.id, "docs:deploy");
        assert_eq!(skill.name, "docs:deploy");
        assert!(skill.path.to_string_lossy().starts_with("skill://docs:deploy/SKILL.md#"));
        assert_eq!(skill.description.as_deref(), Some("deploy from docs"));
        assert!(skill.content.is_empty(), "MCP content is loaded on demand");
        let version = &set.origins["docs:deploy"].version;
        assert!(version.starts_with("sha256:") && version.len() == 71);
        assert_eq!(
            mcp_instructions(&set, "docs:deploy", "Body"),
            "This skill comes from MCP server \"docs\", not from this machine.\n\nBody"
        );
    }

    #[test]
    fn mcp_skills_do_not_displace_one_another_or_local_skills() {
        let local = Skill {
            id: "deploy".into(),
            name: "Deploy".into(),
            description: None,
            autoinvoke: None,
            path: PathBuf::from("/skills/deploy/SKILL.md"),
            content: "local".into(),
            files: Vec::new(),
        };
        let set = mcp_skills(vec![
            mcp("docs", "skill://acme/billing/refunds/SKILL.md", "refunds"),
            mcp("docs", "skill://acme/support/refunds/SKILL.md", "refunds"),
        ]);
        assert_eq!(set.skills.len(), 2);
        let merged = with_mcp(vec![local], &set);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["deploy", "docs:billing.refunds", "docs:support.refunds"]);
        assert_eq!(merged[0].content, "local");
    }

    #[test]
    fn mcp_skills_resolved_registry_keeps_confirmed_skills() {
        let info = crate::skills::to_host_info(&mcp_skills(vec![mcp("docs", "skill://acme/deploy/SKILL.md", "deploy")]).skills[0]);
        remember_resolved(info.clone());
        assert_eq!(resolved(&info.id), Some(info));
    }

    #[test]
    fn mcp_skills_path_meta_round_trip() {
        let set = mcp_skills(vec![mcp("docs", "skill://acme/deploy/SKILL.md", "deploy")]);
        let path = PathBuf::from(mcp_skill_path("docs:deploy", &set.origins["docs:deploy"]));
        let meta = mcp_meta_of_path(&path).unwrap();
        assert_eq!(meta.server, "docs");
        assert_eq!(meta.uri, "skill://acme/deploy/SKILL.md");
        assert!(meta.version.starts_with("sha256:"));
        assert!(meta.files.is_empty());
        assert_eq!(mcp_meta_of_path(Path::new("/local/SKILL.md")), None);
    }

    #[test]
    fn listed_protocol_entries_bridge_to_skill_entries() {
        let listed = vec![rally_mcp::manager::ListedSkill {
            server: "docs".into(),
            skill: serde_json::from_value(json!({
                "uri": "skill://acme/deploy/SKILL.md",
                "frontmatter": { "name": "deploy", "description": "Deploy" },
                "resources": [{ "uri": "skill://acme/deploy/SKILL.md", "digest": "sha256:m", "size": 1 }],
            }))
            .unwrap(),
        }];
        let set = listed_mcp_skills(listed);
        assert_eq!(set.skills.len(), 1);
        assert_eq!(set.skills[0].id, "docs:deploy");
        assert_eq!(set.origins["docs:deploy"].manifest, "sha256:m");
    }

    #[test]
    fn add_replaces_a_skill_by_id_in_place() {
        let mut skills = vec![Skill {
            id: "x".into(),
            name: "One".into(),
            description: None,
            autoinvoke: None,
            path: PathBuf::from("one.md"),
            content: "one".into(),
            files: Vec::new(),
        }];
        let base = skills[0].clone();
        add(&mut skills, Skill { name: "Two".into(), content: "two".into(), ..base });
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "Two");
    }

    #[test]
    fn team_is_a_builtin_skill() {
        let skills = builtin_with("0.0.0", &[]);
        let team = skills.iter().find(|s| s.id == "team").expect("the team skill is built in");
        assert_eq!(team.name, "Team");
        assert_eq!(team.description.as_deref(), Some(TEAM_DESCRIPTION));
        assert_eq!(team.path, PathBuf::from("skill://team/SKILL.md"));
        assert!(team.files.is_empty());
        assert!(team.content.lines().count() < 500, "a skill is a briefing, not a manual");
    }

    #[test]
    fn design_is_a_builtin_skill() {
        let skills = builtin_with("0.0.0", &[]);
        let design = skills.iter().find(|s| s.id == "design").expect("the design skill is built in");
        assert_eq!(design.name, "Design");
        assert_eq!(design.description.as_deref(), Some(DESIGN_DESCRIPTION));
        assert_eq!(design.path, PathBuf::from("skill://design/SKILL.md"));
        assert!(design.files.is_empty());
        assert!(design.content.lines().count() < 500, "a skill is a briefing, not a manual");
        for needle in ["centered popup", "chips", "screenshot", "rtl", "contrast"] {
            assert!(design.content.to_lowercase().contains(needle), "design skill covers {needle}");
        }
    }

    #[test]
    fn design_description_carries_its_triggers() {
        assert!(DESIGN_DESCRIPTION.contains("Use proactively"));
        assert!(DESIGN_DESCRIPTION.contains("Examples:"));
        assert!(DESIGN_DESCRIPTION.contains("screenshot"));
    }

    #[test]
    fn team_description_carries_its_triggers() {
        // The description is all an agent sees before loading the skill.
        assert!(TEAM_DESCRIPTION.contains("Use proactively"));
        assert!(TEAM_DESCRIPTION.contains("Examples:"));
        assert!(TEAM_DESCRIPTION.contains("user:"));
    }

    #[test]
    fn team_skill_names_every_team_tool() {
        for tool in [
            "team_open",
            "team_members",
            "team_close",
            "send_message",
            "wait_agent",
            "list_agents",
            "interrupt_agent",
            "claim",
            "release",
            "claims",
            "team_task_create",
            "team_task_list",
            "team_task_get",
            "team_task_update",
            "team_review_update",
            "subagent",
        ] {
            assert!(TEAM_CONTENT.contains(tool), "team.md must document {tool}");
        }
    }


    #[test]
    fn factory_skills_are_builtin() {
        let skills = builtin_with("0.0.0", &[]);
        for (id, name, description, needles) in [
            ("design-principles", "Design Principles", DESIGN_PRINCIPLES_DESCRIPTION, ["interruption matches consequence", "one surface per thing", "rendered, never raw", "morphing inline", "compact and calm"][..].as_ref()),
            ("project-goals", "Project Goals", PROJECT_GOALS_DESCRIPTION, ["main is always green", "revert rate", "time-to-proof", "trust per change"][..].as_ref()),
            ("empirical-research", "Empirical Research", EMPIRICAL_RESEARCH_DESCRIPTION, ["hypothesis", "baseline", "keep or delete", "factory-bench"][..].as_ref()),
        ] {
            let skill = skills.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("the {id} skill is built in"));
            assert_eq!(skill.name, name);
            assert_eq!(skill.description.as_deref(), Some(description));
            assert_eq!(skill.path, PathBuf::from(format!("skill://{id}/SKILL.md")));
            assert!(skill.files.is_empty());
            assert!(skill.content.lines().count() < 500, "a skill is a briefing, not a manual");
            for needle in needles {
                assert!(skill.content.to_lowercase().contains(needle), "{id} covers {needle}");
            }
            assert!(description.contains("Use proactively"), "{id} description carries its triggers");
            assert!(description.contains("Examples:"), "{id} description carries examples");
        }
    }

    #[test]
    fn the_rally_skill_lists_the_factory_skills() {
        for id in ["design-principles", "project-goals", "empirical-research"] {
            assert!(RALLY_CONTENT.contains(&format!("`{id}`")), "rally.md enumerates {id}");
        }
    }

    #[test]
    fn the_rally_skill_lists_the_team_skill() {
        assert!(RALLY_CONTENT.contains("`team`"), "rally.md enumerates the built-in skills");
    }
}
