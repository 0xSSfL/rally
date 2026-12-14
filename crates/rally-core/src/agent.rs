//! Agents (`core/src/agent.ts`, `core/src/plugin/agent.ts`, `core/src/plugin/plan.ts`).

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use rally_schema::types::{Effect, ModelRef, PermissionRule, Ruleset};

pub const DEFAULT_ID: &str = "build";
pub const PROMPT_EXPLORE: &str = include_str!("../../../assets/prompt/agent/explore.txt");
pub const PROMPT_TITLE: &str = include_str!("../../../assets/prompt/agent/title.txt");
pub const PROMPT_SUMMARY: &str = include_str!("../../../assets/prompt/agent/summary.txt");
/// The independent verifier's brief (`assets/prompt/subagent/reviewer.txt`, Phase F3). Its final
/// JSON is parsed by [`crate::reviewer`].
pub const PROMPT_REVIEWER: &str = include_str!("../../../assets/prompt/subagent/reviewer.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Subagent,
    Primary,
    All,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub settings: Map<String, Value>,
    pub headers: Map<String, Value>,
    pub body: Map<String, Value>,
}

/// `Agent.Info.instructions` (upstream #63669): text added to the default prompt while this agent is
/// selected, not a replacement for `system`. A string is introduced under the agent's name and withdrawn
/// when the session switches away; `{ selected, unselected }` sends both texts exactly as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AgentInstructions {
    Text(String),
    Selected { selected: String, unselected: String },
}

impl AgentInstructions {
    /// The text shown while the agent is selected.
    pub fn active(&self) -> &str {
        match self {
            Self::Text(text) | Self::Selected { selected: text, .. } => text,
        }
    }

    /// The text shown once when the session switches away.
    pub fn inactive(&self) -> &str {
        match self {
            Self::Text(_) => "",
            Self::Selected { unselected, .. } => unselected,
        }
    }
}

/// `Agent.Info`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    pub request: Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Added to the prompt while selected; unlike `system`, it does not replace the default prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<AgentInstructions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub mode: Mode,
    pub hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    pub permissions: Ruleset,
}

fn rule(action: &str, resource: &str, effect: Effect) -> PermissionRule {
    PermissionRule { action: action.into(), resource: resource.into(), effect }
}

impl Agent {
    /// `Info.default(id)`
    pub fn default_for(id: &str) -> Agent {
        Agent {
            id: id.into(),
            name: id.into(),
            model: None,
            request: Request::default(),
            system: None,
            instructions: None,
            description: None,
            mode: Mode::Primary,
            hidden: false,
            color: None,
            steps: None,
            permissions: vec![
                rule("*", "*", Effect::Allow),
                rule("read", "*.env", Effect::Ask),
                rule("read", "*.env.*", Effect::Ask),
                rule("read", "*.env.example", Effect::Allow),
                // A versioned MCP skill is approved per version: the rule matches `id@sha256:...`.
                rule("skill", "*@sha256:*", Effect::Ask),
            ],
        }
    }

    pub fn selectable(&self) -> bool {
        self.mode != Mode::Subagent && !self.hidden
    }
}

/// Whether `agent_id` may be spawned from a position held by `ancestors` — the
/// caller's whole lineage, nearest first. Every ancestor must allow it: a grant on
/// the parent does not imply a grant on the child.
///
/// A position no ancestor's rules mention is not a refusal: [`crate::permission::evaluate`]
/// answers such a rule with [`Effect::Ask`], and the convention the rest of the tree
/// filters by (`runner.rs`'s subagent list, `instructions.rs`) is `effect != Deny` — an
/// ask is settled at spawn time by the permission layer, so it is not this function's
/// call to refuse. Only an explicit deny refuses.
pub fn spawn_allowed(ancestors: &[Agent], agent_id: &str) -> bool {
    ancestors
        .iter()
        .all(|ancestor| crate::permission::evaluate("subagent", agent_id, &ancestor.permissions).effect != Effect::Deny)
}

#[derive(Debug, Clone, Default)]
pub struct Agents {
    pub items: IndexMap<String, Agent>,
    pub default: Option<String>,
}

/// Plan-mode scratch directory (`core/plugin/plan.ts`). Upstream writes `~/.opencode/plan`;
/// rally owns its data, so this lives under rally's own data dir (`~/.local/share/rally/plan`).
pub fn plan_dir() -> std::path::PathBuf {
    rally_util::Global::resolve().data.join("plan")
}

impl Agents {
    pub fn update(&mut self, id: &str, f: impl FnOnce(&mut Agent)) {
        let entry = self.items.entry(id.to_string()).or_insert_with(|| Agent::default_for(id));
        f(entry);
    }

    /// Built-in agents (AgentPlugin then PlanPlugin order).
    pub fn builtin() -> Agents {
        use Effect::*;
        let mut a = Agents::default();
        a.update(DEFAULT_ID, |i| {
            i.name = "Build".into();
            i.description = Some("The default agent. Executes tools based on configured permissions.".into());
            i.mode = Mode::Primary;
            i.permissions.push(rule("question", "*", Allow));
        });
        a.update("general", |i| {
            i.name = "General".into();
            i.description = Some("General-purpose agent for researching complex questions and executing multi-step tasks. Use this agent to execute multiple units of work in parallel.".into());
            i.mode = Mode::Subagent;
            i.permissions.extend([rule("question", "*", Deny), rule("subagent", "*", Deny)]);
        });
        a.update("explore", |i| {
            i.name = "Explore".into();
            i.description = Some("Fast agent specialized for exploring codebases. Use this when you need to quickly find files by patterns (eg. \"src/components/**/*.tsx\"), search code for keywords (eg. \"API endpoints\"), or answer questions about the codebase (eg. \"how do API endpoints work?\"). When calling this agent, specify the desired thoroughness level: \"quick\" for basic searches, \"medium\" for moderate exploration, or \"very thorough\" for comprehensive analysis across multiple locations and naming conventions.".into());
            i.system = Some(PROMPT_EXPLORE.into());
            i.mode = Mode::Subagent;
            i.permissions.extend([
                rule("*", "*", Deny),
                rule("shell", "*", Allow),
                rule("grep", "*", Allow),
                rule("glob", "*", Allow),
                rule("webfetch", "*", Allow),
                rule("websearch", "*", Allow),
                rule("read", "*", Allow),
                rule("read", "*.env", Ask),
                rule("read", "*.env.*", Ask),
                rule("read", "*.env.example", Allow),
                rule("subagent", "*", Deny),
                rule("external_directory", "*", Allow),
            ]);
        });
        a.update("reviewer", |i| {
            i.name = "Reviewer".into();
            i.description = Some("Independent verifier for a finished task: reads the diff and the files around it, may run the tests, and reports only blocking issues. It never edits, so it cannot repair what it finds. Staff it on a model from a different provider than the one that wrote the code.".into());
            i.system = Some(PROMPT_REVIEWER.into());
            i.mode = Mode::Subagent;
            // Evidence, not repair: read and run, never write. `*` deny first, so any tool added later
            // is refused until it is listed here on purpose.
            i.permissions.extend([
                rule("*", "*", Deny),
                rule("read", "*", Allow),
                rule("read", "*.env", Ask),
                rule("read", "*.env.*", Ask),
                rule("read", "*.env.example", Allow),
                rule("grep", "*", Allow),
                rule("glob", "*", Allow),
                rule("shell", "*", Allow),
                // A team reviewer records its verdict on the shared board instead of repairing the
                // code: exactly the coordination tools its role needs. Everything else in the team
                // namespace (claim, message, create/update, open/close) stays behind the `*` deny.
                rule("team_task_get", "*", Allow),
                rule("team_task_list", "*", Allow),
                rule("team_members", "*", Allow),
                rule("team_review_update", "*", Allow),
                rule("edit", "*", Deny),
                rule("write", "*", Deny),
                rule("patch", "*", Deny),
                rule("subagent", "*", Deny),
                rule("question", "*", Deny),
                rule("external_directory", "*", Allow),
                // HO-30: the review tool and the board reads it needs. The general
                // deny above still hides every other team-mutating tool.
                rule("team_review_update", "*", Allow),
                rule("team_members", "*", Allow),
                rule("team_task_get", "*", Allow),
                rule("team_task_list", "*", Allow),
            ]);
        });
        a.update("compaction", |i| {
            i.name = "Compaction".into();
            i.mode = Mode::Primary;
            i.hidden = true;
        });
        a.update("title", |i| {
            i.name = "Title".into();
            i.mode = Mode::Primary;
            i.hidden = true;
            i.system = Some(PROMPT_TITLE.into());
            i.permissions.push(rule("*", "*", Deny));
        });
        a.update("summary", |i| {
            i.name = "Summary".into();
            i.mode = Mode::Primary;
            i.hidden = true;
            i.system = Some(PROMPT_SUMMARY.into());
            i.permissions.push(rule("*", "*", Deny));
        });
        let plan = plan_dir();
        a.update("plan", |i| {
            i.name = "Plan".into();
            i.description = Some("Read-only agent for exploring the codebase and planning work before implementation.".into());
            i.mode = Mode::Primary;
            // Plan mode is now this agent's instructions: the shared instruction machinery introduces
            // them while it is selected and withdraws them once when the session switches away.
            i.instructions = Some(AgentInstructions::Selected {
                selected: plan_enter(),
                unselected: PLAN_UNSELECTED.to_string(),
            });
            i.permissions.extend([
                rule("question", "*", Allow),
                rule("edit", "*", Deny),
                rule("edit", &format!("{}/*", plan.display()), Allow),
            ]);
        });
        a
    }

    /// Default agent id (`default_agent` if selectable, else build if selectable, else first selectable).
    pub fn default_id(&self) -> Option<String> {
        let ok = |id: &str| self.items.get(id).is_some_and(Agent::selectable);
        if let Some(d) = self.default.as_deref().filter(|d| ok(d)) {
            return Some(d.into());
        }
        if ok(DEFAULT_ID) {
            return Some(DEFAULT_ID.into());
        }
        self.items.values().find(|a| a.selectable()).map(|a| a.id.clone())
    }

    pub fn select(&self, id: Option<&str>) -> Option<&Agent> {
        match id {
            Some(id) => self.items.get(id),
            None => self.items.get(&self.default_id().unwrap_or_else(|| DEFAULT_ID.into())),
        }
    }

    /// `list()` puts the default first.
    pub fn list(&self) -> Vec<&Agent> {
        let d = self.default_id();
        let mut out: Vec<&Agent> = self.items.values().collect();
        if let Some(d) = d {
            if let Some(pos) = out.iter().position(|a| a.id == d) {
                let item = out.remove(pos);
                out.insert(0, item);
            }
        }
        out
    }
}

/// Plan-mode text shown while the `plan` agent is selected (upstream `plugin/plan.ts`).
pub const PLAN_SELECTED: &str = "You are in Plan mode. Discuss the plan with the user directly in the conversation. Do not create or update plan files unless the user explicitly asks you to; when they do, write them only in:\n${directory}\n\nDo not modify any other files or ask a subagent to do so.\n\nYou remain in Plan mode until the user switches agents. If the user asks you to implement changes, do not do so. Tell them they need to switch agents.";
pub const PLAN_UNSELECTED: &str = "You are no longer the Plan agent, so you are NO LONGER in Plan mode. The previous Plan restrictions no longer apply. Any Plan mode instructions from earlier in this conversation are no longer active.";

pub fn plan_enter() -> String {
    PLAN_SELECTED.replace("${directory}", &plan_dir().display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent holding exactly `rules`.
    fn agent(rules: Vec<PermissionRule>) -> Agent {
        Agent { permissions: rules, ..Agent::default_for("test") }
    }

    #[test]
    fn no_ancestors_allows_anything() {
        assert!(spawn_allowed(&[], "review"));
    }

    #[test]
    fn one_ancestor_denying_refuses() {
        let ancestors = [agent(vec![rule("subagent", "review", Effect::Deny)])];
        assert!(!spawn_allowed(&ancestors, "review"));
    }

    #[test]
    fn one_denying_ancestor_is_enough() {
        let ancestors = [
            agent(vec![rule("subagent", "review", Effect::Allow)]),
            agent(vec![rule("subagent", "review", Effect::Deny)]),
        ];
        assert!(!spawn_allowed(&ancestors, "review"));
    }

    #[test]
    fn every_ancestor_allowing_allows() {
        let ancestors = [
            agent(vec![rule("subagent", "review", Effect::Allow)]),
            agent(vec![rule("subagent", "*", Effect::Allow)]),
        ];
        assert!(spawn_allowed(&ancestors, "review"));
    }

    #[test]
    fn a_rule_naming_another_agent_does_not_refuse_this_one() {
        let ancestors = [agent(vec![rule("subagent", "review", Effect::Deny)])];
        assert!(spawn_allowed(&ancestors, "explore"));
    }

    #[test]
    fn default_agent_asks_for_each_versioned_skill() {
        let default = Agent::default_for("build");
        assert_eq!(
            crate::permission::evaluate("skill", "team:deploy@sha256:abc", &default.permissions).effect,
            Effect::Ask
        );
        // Unversioned, user-authored skills stay allowed.
        assert_eq!(crate::permission::evaluate("skill", "deploy", &default.permissions).effect, Effect::Allow);
    }

    #[test]
    fn plan_mode_uses_agent_instructions() {        let plan = Agents::builtin().items.get("plan").cloned().unwrap();
        let instructions = plan.instructions.expect("plan has instructions");
        assert!(instructions.active().contains("You are in Plan mode"));
        assert!(instructions.active().contains(&plan_dir().display().to_string()));
        assert_eq!(instructions.inactive(), PLAN_UNSELECTED);
        assert!(plan.system.is_none(), "instructions are added to the prompt, not a system override");
    }

    #[test]
    fn instructions_texts_are_exact_for_selected_variant() {
        let instr = AgentInstructions::Selected { selected: "Plan rules".into(), unselected: "Left Plan".into() };
        assert_eq!(instr.active(), "Plan rules");
        assert_eq!(instr.inactive(), "Left Plan");
    }

    /// F3's reviewer has to exist as a real agent: `runner::select` errors with `agent_not_found`
    /// when a child names one that is not in the set, so the verdict plumbing was unreachable
    /// without this.
    #[test]
    fn the_reviewer_agent_exists_and_cannot_edit() {
        use Effect::*;
        let agents = Agents::builtin();
        let reviewer = agents.items.get("reviewer").expect("a builtin reviewer");
        assert_eq!(reviewer.mode, Mode::Subagent);
        assert!(!reviewer.selectable(), "a reviewer is staffed, never picked as the chat's agent");
        assert!(reviewer.system.as_deref().is_some_and(|s| s.contains("\"verdict\":\"approve\"")), "its brief states the JSON verdict");
        // Evidence, not repair.
        for (action, effect) in [("edit", Deny), ("write", Deny), ("patch", Deny), ("read", Allow), ("shell", Allow)] {
            assert_eq!(crate::permission::evaluate(action, "anything", &reviewer.permissions).effect, effect, "{action}");
        }
        // It cannot staff anyone, so a reviewer cannot recurse into a second opinion.
        assert_eq!(crate::permission::evaluate("subagent", "explore", &reviewer.permissions).effect, Deny);
        // The response to `.env` matches every other agent: ask, never silently read.
        assert_eq!(crate::permission::evaluate("read", "deploy.env", &reviewer.permissions).effect, Ask);
    }

    /// The reviewer's snapshot is what the model is actually offered. `Registry::snapshot` drops a
    /// tool when `wholly_disabled` finds a `*` deny as its last matching rule, so that is the exact
    /// filter asserted here: the coordination tools its role needs, and nothing that writes,
    /// claims, messages or opens/closes the team.
    #[test]
    fn the_reviewer_is_offered_its_coordination_tools_but_no_write_claim_or_message_tools() {
        let agents = Agents::builtin();
        let reviewer = agents.items.get("reviewer").expect("a builtin reviewer");
        for tool in [
            "read",
            "grep",
            "glob",
            "shell",
            "team_task_get",
            "team_task_list",
            "team_members",
            "team_review_update",
        ] {
            assert!(
                !rally_tools::registry::wholly_disabled(tool, &reviewer.permissions),
                "{tool} must be offered to the reviewer"
            );
        }
        for tool in [
            "write",
            "edit",
            "patch",
            "claim",
            "release",
            "send_message",
            "team_open",
            "team_close",
            "team_task_create",
            "team_task_update",
            "subagent",
        ] {
            assert!(
                rally_tools::registry::wholly_disabled(tool, &reviewer.permissions),
                "{tool} must stay denied to the reviewer"
            );
        }
    }

    /// The triage and staffing assets are loaded by `rally-tools`; reviewer.txt by this crate. All
    /// three end with a newline, and a blank-line-only asset would read as an empty rule.
    #[test]
    fn reviewer_brief_is_not_empty() {
        assert!(PROMPT_REVIEWER.trim().len() > 200, "the reviewer brief is a real brief");
        // It has to state the verdict shape it expects, since `crate::reviewer::parse` reads exactly that.
        assert!(PROMPT_REVIEWER.contains("\"verdict\":\"approve\""), "{PROMPT_REVIEWER}");
        assert!(PROMPT_REVIEWER.contains("\"verdict\":\"block\""), "{PROMPT_REVIEWER}");
        // And it has to forbid editing: the agent's permission rules say the same, and a brief that
        // invited a fix would leave the reviewer trying a tool it cannot use.
        assert!(PROMPT_REVIEWER.contains("You may not edit"), "{PROMPT_REVIEWER}");
    }
}
