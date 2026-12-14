//! Instruction sources (`core/instructions/index.ts`, `builtins.ts`, `instruction-discovery.ts`,
//! `skill/instructions.ts`, `session/instruction-entry.ts`).

use std::cmp::Ordering;

use rally_config::schema::{
    Budgeted, InstructionBudget, InstructionBudgetConfig, InstructionBudgetStrategy, InstructionBudgetUnit, ReattachBudget,
    Truncation, INSTRUCTION_SOURCE_AGENTS_MD, INSTRUCTION_SOURCE_MCP_INSTRUCTIONS, INSTRUCTION_SOURCE_SKILL_DESCRIPTION,
    INSTRUCTION_SOURCE_SKILL_LISTING,
};
use serde_json::{Map, Value};
use sha2::Digest;

pub const REMOVED: &str = "removed";

pub enum Read {
    Value(Value),
    Unavailable,
    Removed,
}

type R1 = Box<dyn Fn(&Value) -> Option<String> + Send + Sync>;
type R2 = Box<dyn Fn(&Value, &Value) -> Option<String> + Send + Sync>;

pub struct Source {
    pub key: String,
    pub read: Read,
    pub initial: R1,
    pub changed: R2,
    pub removed: R1,
}

impl Source {
    pub fn new(
        key: impl Into<String>,
        read: Read,
        initial: impl Fn(&Value) -> Option<String> + Send + Sync + 'static,
        changed: impl Fn(&Value, &Value) -> Option<String> + Send + Sync + 'static,
        removed: Option<String>,
    ) -> Source {
        Source {
            key: key.into(),
            read,
            initial: Box::new(initial),
            changed: Box::new(changed),
            removed: Box::new(move |_| removed.clone()),
        }
    }
}

/// JavaScript `a.localeCompare(b)` (see [`rally_schema::collate`]).
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    rally_schema::collate::locale_compare(a, b)
}

fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// JS `JSON.stringify` for a number.
pub fn js_number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if !f.is_finite() {
        return "null".into();
    }
    if f == f.trunc() && f.abs() < 1e21 {
        return format!("{}", f as i128);
    }
    let s = format!("{f}");
    // Rust prints e.g. "1e-7" as "0.0000001"; JS uses exponent form below 1e-6.
    if f.abs() < 1e-6 || f.abs() >= 1e21 {
        let e = format!("{f:e}");
        return if e.contains("e-") { e } else { e.replace('e', "e+") };
    }
    s
}

/// Canonical JSON (keys sorted by UTF-16 code units).
pub fn canonical(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(canonical).collect::<Vec<_>>().join(",")),
        Value::Object(o) => {
            let mut entries: Vec<(&String, &Value)> = o.iter().collect();
            entries.sort_by(|a, b| utf16_cmp(a.0, b.0));
            format!(
                "{{{}}}",
                entries
                    .iter()
                    .map(|(k, v)| format!("{}:{}", serde_json::to_string(k).unwrap(), canonical(v)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Number(n) => js_number(n),
        other => serde_json::to_string(other).unwrap(),
    }
}

pub fn hash(v: &Value) -> String {
    hex::encode(sha2::Sha256::digest(canonical(v).as_bytes()))
}

pub struct Admission {
    pub delta: Map<String, Value>,
    pub blobs: Vec<(String, Value)>,
}

pub fn diff(sources: &[Source], previous: Option<&Map<String, Value>>) -> Result<Admission, String> {
    if previous.is_none() {
        let blocked: Vec<&str> =
            sources.iter().filter(|s| matches!(s.read, Read::Unavailable)).map(|s| s.key.as_str()).collect();
        if !blocked.is_empty() {
            return Err(format!("Instruction initialization blocked by unavailable sources: {}", blocked.join(", ")));
        }
    }
    let mut delta = Map::new();
    let mut blobs = Vec::new();
    for s in sources {
        match &s.read {
            Read::Unavailable => {}
            Read::Removed => {
                if previous.is_some_and(|p| p.contains_key(&s.key)) {
                    delta.insert(s.key.clone(), Value::String(REMOVED.into()));
                }
            }
            Read::Value(v) => {
                let h = hash(v);
                if previous.and_then(|p| p.get(&s.key)).and_then(Value::as_str) == Some(h.as_str()) {
                    continue;
                }
                delta.insert(s.key.clone(), Value::String(h.clone()));
                blobs.push((h, v.clone()));
            }
        }
    }
    Ok(Admission { delta, blobs })
}

pub fn render_initial(sources: &[Source], values: &Map<String, Value>) -> String {
    join(&render_initial_keyed(sources, values))
}

/// `renderInitial`: each source's rendered text, keyed so consumers can tell the sources apart
/// (`Instructions.Rendered`).
pub fn render_initial_keyed(sources: &[Source], values: &Map<String, Value>) -> Vec<(String, String)> {
    sources.iter().filter_map(|s| values.get(&s.key).and_then(|v| (s.initial)(v)).map(|text| (s.key.clone(), text))).collect()
}

/// `Instructions.join`: the text models see for rendered sources.
pub fn join(rendered: &[(String, String)]) -> String {
    rendered.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n\n")
}

/// `delta` maps key → `Some(current)` or `None` (removed).
pub fn render_update(sources: &[Source], previous: &Map<String, Value>, delta: &[(String, Option<Value>)]) -> String {
    sources
        .iter()
        .filter_map(|s| {
            let (_, cur) = delta.iter().find(|(k, _)| k == &s.key)?;
            match cur {
                None => previous.get(&s.key).and_then(|p| (s.removed)(p)),
                Some(c) => match previous.get(&s.key) {
                    Some(p) => (s.changed)(p, c),
                    None => (s.initial)(c),
                },
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `diffByKey`
pub fn diff_by_key<'a, A>(
    previous: &'a [A],
    current: &'a [A],
    key: impl Fn(&A) -> String,
    changed: impl Fn(&A, &A) -> bool,
) -> (Vec<&'a A>, Vec<&'a A>, Vec<(&'a A, &'a A)>) {
    let added = current.iter().filter(|c| !previous.iter().any(|p| key(p) == key(c))).collect();
    let removed = previous.iter().filter(|p| !current.iter().any(|c| key(c) == key(p))).collect();
    let ch = current
        .iter()
        .filter_map(|c| previous.iter().find(|p| key(p) == key(c)).filter(|p| changed(p, c)).map(|p| (p, c)))
        .collect();
    (added, removed, ch)
}

// ---------- built-in sources ----------

pub fn js_date_string(now: chrono::DateTime<chrono::Local>) -> String {
    now.format("%a %b %d %Y").to_string()
}

pub fn date_source() -> Source {
    Source::new(
        "core/date",
        Read::Value(Value::String(js_date_string(chrono::Local::now()))),
        |v| Some(format!("Today's date: {}", v.as_str()?)),
        |_, v| Some(format!("Today's date is now: {}", v.as_str()?)),
        None,
    )
}

pub fn js_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

pub fn environment_source(directory: &str, project_directory: &str, is_git: bool, tmp: &str) -> Source {
    let env = [
        "<env>".to_string(),
        format!("  Working directory: {directory}"),
        format!("  Workspace root folder: {project_directory}"),
        format!("  Is directory a git repo: {}", if is_git { "yes" } else { "no" }),
        format!("  Platform: {}", js_platform()),
        format!("  Prefer {tmp} over generic system temporary directories such as /tmp; it is pre-created and approved for external access."),
        "</env>".to_string(),
    ]
    .join("\n");
    Source::new(
        "core/environment",
        Read::Value(Value::String(env)),
        |v| Some(format!("Here is some useful information about the environment you are running in:\n{}", v.as_str()?)),
        |_, v| Some(format!("The environment you are running in is now:\n{}", v.as_str()?)),
        None,
    )
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct File {
    pub path: String,
    pub content: String,
}

fn render_files(files: &[File]) -> String {
    files.iter().map(|f| format!("Instructions from: {}\n{}", f.path, f.content)).collect::<Vec<_>>().join("\n\n")
}

fn unit_name(unit: InstructionBudgetUnit) -> &'static str {
    match unit {
        InstructionBudgetUnit::Chars => "chars",
        InstructionBudgetUnit::Tokens => "tokens",
    }
}

/// Apply one source budget and make a cut visible (a warning in the log; the marker itself is in
/// the model-visible text). No budget declared means the text is unchanged (HO-04).
fn budgeted(source: &str, label: &str, text: &str, hint: &str, budgets: &InstructionBudgetConfig) -> Budgeted {
    let Some(budget) = budgets.get(source) else {
        return Budgeted { text: text.to_string(), truncation: None };
    };
    let out = budget.apply(source, label, text, hint);
    if let Some(t) = &out.truncation {
        let unit = unit_name(t.unit);
        if t.refused {
            tracing::error!(source, label, original = t.original, kept = t.kept, omitted = t.omitted, unit, "instruction source exceeded its hard budget and was refused");
        } else {
            tracing::warn!(source, label, original = t.original, kept = t.kept, omitted = t.omitted, unit, "instruction source truncated to its budget");
        }
    }
    out
}

/// Budget every instruction file and keep the truncation records for a caller that wants to
/// publish them as events.
pub fn budget_files(files: Vec<File>, budgets: &InstructionBudgetConfig) -> (Vec<File>, Vec<Truncation>) {
    let mut truncations = Vec::new();
    let files = files
        .into_iter()
        .map(|f| {
            let hint = format!("Read the full file at {}.", f.path);
            let out = budgeted(INSTRUCTION_SOURCE_AGENTS_MD, &f.path, &f.content, &hint, budgets);
            truncations.extend(out.truncation);
            File { path: f.path, content: out.text }
        })
        .collect();
    (files, truncations)
}

/// jsdiff `createPatch(...)` body from the first `@@`, trailing whitespace trimmed.
pub fn unified_hunks(before: &str, after: &str) -> String {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut out = String::new();
    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        out.push_str(&hunk.to_string());
    }
    out.trim_end().to_string()
}

/// AGENTS.md discovery source; `files = None` → unavailable.
pub fn discovery_source(files: Option<Vec<File>>) -> Source {
    discovery_source_budgeted(files, &InstructionBudgetConfig::default()).0
}

/// Budgeted discovery source: applies `instructions.budget.agents_md` per file. Returns the cuts
/// so the caller can publish them; with no declared budget the pair is `(source, [])` and the
/// behaviour is unchanged.
pub fn discovery_source_budgeted(files: Option<Vec<File>>, budgets: &InstructionBudgetConfig) -> (Source, Vec<Truncation>) {
    let (files, truncations) = match files {
        Some(files) => {
            let (files, truncations) = budget_files(files, budgets);
            (Some(files), truncations)
        }
        None => (None, Vec::new()),
    };
    let read = match files {
        None => Read::Unavailable,
        Some(f) if f.is_empty() => Read::Removed,
        Some(f) => Read::Value(serde_json::to_value(f).unwrap()),
    };
    let decode = |v: &Value| serde_json::from_value::<Vec<File>>(v.clone()).ok();
    let (initial_budgets, changed_budgets) = (budgets.clone(), budgets.clone());
    let source = Source {
        key: "core/instructions".into(),
        read,
        initial: Box::new(move |v| {
            decode(v).map(|mut f| {
                f = budget_files(f, &initial_budgets).0;
                render_files(&f)
            })
        }),
        changed: Box::new(move |p, c| {
            let after = decode(c)?;
            let after = budget_files(after, &changed_budgets).0;
            let Some(before) = decode(p) else { return Some(render_files(&after)) };
            let before = budget_files(before, &changed_budgets).0;
            let (added, removed, changed) =
                diff_by_key(&before, &after, |f| f.path.clone(), |a, b| a.content != b.content);
            let mut parts: Vec<String> = removed.iter().map(|f| format!("The instructions from {} no longer apply.", f.path)).collect();
            parts.extend(added.iter().map(|f| format!("New instructions apply from:\n{}", render_files(&[(*f).clone()]))));
            parts.extend(changed.iter().map(|(b, a)| {
                let diff = ["The instructions from ".to_string() + &a.path + " changed. Here's the diff:", "```diff".into(), unified_hunks(&b.content, &a.content), "```".into()].join("\n");
                let replacement = format!("The instructions changed:\n{}", render_files(&[(*a).clone()]));
                if diff.encode_utf16().count() < replacement.encode_utf16().count() { diff } else { replacement }
            }));
            // An update that renders nothing is no update (2.2.7).
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }),
        removed: Box::new(|_| Some("Previously loaded instructions no longer apply.".into())),
    };
    (source, truncations)
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkillSummary {
    pub id: String,
    pub name: String,
    pub description: String,
}

fn skill_entries(skills: &[&SkillSummary]) -> Vec<String> {
    skills
        .iter()
        .flat_map(|s| {
            [
                "  <skill>".to_string(),
                format!("    <id>{}</id>", s.id),
                format!("    <name>{}</name>", s.name),
                format!("    <description>{}</description>", s.description),
                "  </skill>".to_string(),
            ]
        })
        .collect()
}

fn render_skills(skills: &[SkillSummary]) -> String {
    let mut lines = vec![
        "Skills provide specialized instructions and workflows for specific tasks.".to_string(),
        "Use the skill tool to load a skill when a task matches its description.".to_string(),
        "The user may also invoke a skill directly. When that happens, its instructions appear in the conversation as a <skill_content> block, the same shape the skill tool returns. A skill that is already present this way does not need to be invoked again.".to_string(),
    ];
    if skills.is_empty() {
        lines.push("No skills are currently available.".into());
    } else {
        lines.push("<available_skills>".into());
        lines.extend(skill_entries(&skills.iter().collect::<Vec<_>>()));
        lines.push("</available_skills>".into());
    }
    lines.join("\n")
}

/// `skills` must already be filtered (not denied, has description, autoinvoke != false).
pub fn skill_source(skills: Vec<SkillSummary>) -> Source {
    skill_source_budgeted(skills, &InstructionBudgetConfig::default()).0
}

/// Budgeted skill listing: `instructions.budget.skill_description` caps one description and
/// `instructions.budget.skill_listing` caps the whole rendered listing. Every skill keeps its id
/// and name, and the full description stays reachable through the skill tool.
pub fn skill_source_budgeted(mut skills: Vec<SkillSummary>, budgets: &InstructionBudgetConfig) -> (Source, Vec<Truncation>) {
    skills.sort_by(|a, b| locale_compare(&a.id, &b.id));
    let truncations = fit_skills(&mut skills, budgets);
    let read = if skills.is_empty() { Read::Removed } else { Read::Value(serde_json::to_value(&skills).unwrap()) };
    let decode = |v: &Value| serde_json::from_value::<Vec<SkillSummary>>(v.clone()).ok();
    let (initial_budgets, changed_budgets) = (budgets.clone(), budgets.clone());
    let source = Source {
        key: "core/skill-guidance".into(),
        read,
        initial: Box::new(move |v| {
            decode(v).map(|mut s| {
                fit_skills(&mut s, &initial_budgets);
                render_skills(&s)
            })
        }),
        changed: Box::new(move |p, c| {
            let mut current = decode(c)?;
            fit_skills(&mut current, &changed_budgets);
            let Some(mut previous) = decode(p) else { return Some(render_skills(&current)) };
            fit_skills(&mut previous, &changed_budgets);
            let (added, removed, changed) = diff_by_key(
                &previous,
                &current,
                |s| s.id.clone(),
                |a, b| a.name != b.name || a.description != b.description,
            );
            // Added, changed, and removed skills render as deltas; the full list is restated only when no entry differs.
            if added.is_empty() && changed.is_empty() && removed.is_empty() {
                return Some(format!(
                    "The available skills have changed. This list supersedes the previous available skills list.\n{}",
                    render_skills(&current)
                ));
            }
            let mut lines = Vec::new();
            if !added.is_empty() {
                lines.push("New skills are available in addition to those previously listed:".to_string());
                lines.extend(skill_entries(&added));
            }
            if !changed.is_empty() {
                lines.push(
                    "The following skills have changed. Each entry replaces the previously listed skill with the same ID:"
                        .to_string(),
                );
                lines.extend(skill_entries(&changed.iter().map(|(_, c)| *c).collect::<Vec<_>>()));
            }
            if !removed.is_empty() {
                lines.push(format!(
                    "The following skill IDs are no longer available and must not be used: {}.",
                    removed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            Some(lines.join("\n"))
        }),
        removed: Box::new(|_| Some("Skill guidance is no longer available. Do not use any previously listed skill.".into())),
    };
    (source, truncations)
}

/// Apply the per-description cap first, then allocate the total listing budget across
/// descriptions. Ids, names and the XML wrapper are fixed overhead and are not counted: the
/// `skill_listing` budget is the total across the listed descriptions. A description that would
/// exceed its share is shortened with the standard marker.
fn fit_skills(skills: &mut [SkillSummary], budgets: &InstructionBudgetConfig) -> Vec<Truncation> {
    let mut truncations = Vec::new();
    if let Some(budget) = budgets.get(INSTRUCTION_SOURCE_SKILL_DESCRIPTION) {
        for skill in skills.iter_mut() {
            let out = budget.apply(
                INSTRUCTION_SOURCE_SKILL_DESCRIPTION,
                &skill.id,
                &skill.description,
                "Load the skill with the skill tool for the full description.",
            );
            if let Some(t) = out.truncation {
                let unit = unit_name(t.unit);
                tracing::warn!(source = INSTRUCTION_SOURCE_SKILL_DESCRIPTION, skill = %skill.id, original = t.original, kept = t.kept, unit, "skill description truncated to its budget");
                truncations.push(t);
            }
            skill.description = out.text;
        }
    }
    let Some(budget) = budgets.get(INSTRUCTION_SOURCE_SKILL_LISTING) else { return truncations };
    if skills.is_empty() {
        return truncations;
    }
    let unit = budget.unit();
    let available = budget.limit;
    let count = skills.len() as u64;
    let mut allowance = available / count;
    // Redistribute what short descriptions did not use to the ones that are over.
    for _ in 0..4 {
        let used: u64 = skills.iter().map(|s| rally_config::schema::instruction_units(&s.description, unit).min(allowance)).sum();
        let short = skills.iter().filter(|s| rally_config::schema::instruction_units(&s.description, unit) < allowance).count() as u64;
        let leftover = available.saturating_sub(used);
        if leftover == 0 || short == 0 {
            break;
        }
        allowance += leftover / short;
    }
    let share = InstructionBudget {
        limit: allowance,
        unit: Some(unit),
        strategy: Some(InstructionBudgetStrategy::HeadTail),
    };
    for skill in skills.iter_mut() {
        let out = share.apply(
            INSTRUCTION_SOURCE_SKILL_LISTING,
            &skill.id,
            &skill.description,
            "Load the skill with the skill tool for the full description.",
        );
        if let Some(t) = out.truncation {
            let unit = unit_name(t.unit);
            tracing::warn!(source = INSTRUCTION_SOURCE_SKILL_LISTING, skill = %skill.id, original = t.original, kept = t.kept, unit, "skill description shortened to fit the listing budget");
            truncations.push(t);
        }
        skill.description = out.text;
    }
    truncations
}

// ---------- agent instructions ----------

/// The stored value of `core/agent`: both texts travel with the value so the unselected text can still
/// be sent after an agent is edited or removed (`instructions/agent.ts`, upstream #63669).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentInstructionValue {
    pub id: String,
    pub active: String,
    pub inactive: String,
    pub changed: String,
}

fn agent_text(text: &str) -> String {
    crate::prompt::system_update(text)
}

/// `AgentInstructions.selected`: a plain string is introduced under the agent's name, because models
/// only reliably drop instructions on leaving when they were introduced under that name.
pub fn agent_instruction_value(agent: &crate::agent::Agent) -> Option<AgentInstructionValue> {
    let instructions = agent.instructions.as_ref()?;
    let id = agent.id.clone();
    Some(match instructions {
        crate::agent::AgentInstructions::Selected { selected, unselected } => AgentInstructionValue {
            id,
            active: selected.clone(),
            inactive: unselected.clone(),
            changed: selected.clone(),
        },
        crate::agent::AgentInstructions::Text(text) => AgentInstructionValue {
            id: id.clone(),
            active: format!(
                "You are the {} agent. Follow these instructions while you are the {} agent:\n\n{}",
                agent.name, agent.name, text
            ),
            changed: format!(
                "Your instructions as the {} agent changed. These replace the previous ones:\n\n{}",
                agent.name, text
            ),
            inactive: format!(
                "You are no longer the {} agent. Stop following the instructions you were given as the {} agent. Keep following anything the user asked for.",
                agent.name, agent.name
            ),
        },
    })
}

/// `AgentInstructions.make`: one source for whichever agent is selected. The baseline carries the
/// active text without replacing `system`; a switch emits the old inactive text followed by the new
/// active one in a single update.
pub fn agent_source(agent: &crate::agent::Agent) -> Source {
    let decode = |v: &Value| serde_json::from_value::<AgentInstructionValue>(v.clone()).ok();
    let read = match agent_instruction_value(agent) {
        Some(value) => Read::Value(serde_json::to_value(value).unwrap()),
        None => Read::Removed,
    };
    Source {
        key: "core/agent".into(),
        read,
        initial: Box::new(move |v| decode(v).map(|s| agent_text(&s.active))),
        changed: Box::new(move |p, c| {
            let previous = decode(p)?;
            let current = decode(c)?;
            if previous.id != current.id {
                Some(format!("{}\n\n{}", agent_text(&previous.inactive), agent_text(&current.active)))
            } else if previous.active == current.active {
                None
            } else {
                Some(agent_text(&current.changed))
            }
        }),
        removed: Box::new(move |p| decode(p).map(|s| agent_text(&s.inactive))),
    }
}

/// The instructions shown when a session starts in an agent (baseline text).
pub fn agent_initial_text(agent: &crate::agent::Agent) -> Option<String> {
    agent_instruction_value(agent).map(|s| agent_text(&s.active))
}

/// Text to append once when a session selects a different agent (or starts in one). Both texts are
/// included when switching directly between two agents that have instructions.
pub fn agent_switch_text(previous: Option<&crate::agent::Agent>, current: Option<&crate::agent::Agent>) -> Option<String> {
    let leaving = previous.and_then(agent_instruction_value).map(|s| s.inactive);
    let entering = current.and_then(agent_instruction_value).map(|s| s.active);
    match (leaving, entering) {
        (None, None) => None,
        (Some(text), None) => Some(agent_text(&text)),
        (None, Some(text)) => Some(agent_text(&text)),
        (Some(leaving), Some(entering)) => Some(format!("{}\n\n{}", agent_text(&leaving), agent_text(&entering))),
    }
}

fn js_stringify_pretty(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap(),
    }
}

/// Session context entry source `api/{key}`; `value = None` is a tombstone.
pub fn entry_source(key: &str, value: Option<Value>) -> Source {
    let k = key.to_string();
    let (k1, k2, k3) = (k.clone(), k.clone(), k.clone());
    Source {
        key: format!("api/{key}"),
        read: match value {
            Some(v) => Read::Value(v),
            None => Read::Removed,
        },
        initial: Box::new(move |v| Some(format!("<context key=\"{k1}\">\n{}\n</context>", js_stringify_pretty(v)))),
        changed: Box::new(move |_, v| {
            Some(format!(
                "The context under \"{k2}\" changed and supersedes the previous value:\n<context key=\"{k2}\">\n{}\n</context>",
                js_stringify_pretty(v)
            ))
        }),
        removed: Box::new(move |_| Some(format!("The context under \"{k3}\" no longer applies. Disregard it."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_sorted() {
        let v = serde_json::json!({"b": 1, "a": [true, null, "x"], "B": 2.5});
        assert_eq!(canonical(&v), r#"{"B":2.5,"a":[true,null,"x"],"b":1}"#);
    }
    /// 2.2.7 `renderUpdate`: an AGENTS.md update that renders nothing (same files and contents) is no update.
    #[test]
    fn an_instruction_update_that_renders_nothing_is_none() {
        let files = vec![File { path: "/p/AGENTS.md".into(), content: "Be nice.".into() }];
        let source = discovery_source(Some(files.clone()));
        let value = serde_json::to_value(&files).unwrap();
        assert_eq!((source.changed)(&value, &value), None);
        let changed = serde_json::to_value(vec![File { path: "/p/AGENTS.md".into(), content: "Be kind.".into() }]).unwrap();
        assert!((source.changed)(&value, &changed).is_some());
    }

    // skill/instructions.test.ts "renders only the changed skill when a description changes"
    #[test]
    fn renders_only_the_changed_skill_when_a_description_changes() {
        let skill = |description: &str| SkillSummary { id: "effect".into(), name: "Effect".into(), description: description.into() };
        let value = |d: &str| serde_json::to_value(vec![skill(d)]).unwrap();
        let source = skill_source(vec![skill("Build applications with Effect")]);
        assert_eq!(
            (source.changed)(&value("Build applications with Effect"), &value("Build applications with Effect v4")).unwrap(),
            [
                "The following skills have changed. Each entry replaces the previously listed skill with the same ID:",
                "  <skill>",
                "    <id>effect</id>",
                "    <name>Effect</name>",
                "    <description>Build applications with Effect v4</description>",
                "  </skill>",
            ]
            .join("\n")
        );
    }
    // mcp-instructions.test.ts "lists Code Mode servers as direct tools when the agent cannot use execute".
    #[test]
    fn mcp_servers_are_direct_when_execute_is_denied() {
        let tool = |server: &str, name: &str| rally_mcp::types::Tool {
            server: server.into(),
            name: name.into(),
            description: None,
            input_schema: None,
            output_schema: None,
            codemode: None,
            raw: Map::new(),
        };
        let tools = vec![tool("alpha", "lookup")];
        let instructions = vec![("alpha".to_string(), "Alpha instructions".to_string())];
        let deny = |action: &str| rally_schema::PermissionRule {
            action: action.into(),
            resource: "*".into(),
            effect: rally_schema::Effect::Deny,
        };
        let allowed = mcp_summaries(instructions.clone(), &tools, &[]);
        assert!(allowed[0].codemode);
        let direct = mcp_summaries(instructions.clone(), &tools, &[deny("execute")]);
        assert_eq!(direct.len(), 1);
        assert!(!direct[0].codemode);
        let source = mcp_source(direct);
        let Read::Value(value) = &source.read else { panic!("expected instructions") };
        assert_eq!(
            (source.initial)(value).unwrap(),
            ["<mcp_instructions>", "  <server name=\"alpha\">", "    Alpha instructions", "  </server>", "</mcp_instructions>"]
                .join("\n")
        );
        let hidden = tools[0].prefixed_name();
        assert!(mcp_summaries(instructions, &tools, &[deny("execute"), deny(&hidden)]).is_empty());
    }
    // upstream #63669 / #65034: instructions are harness updates, never a system replacement.
    #[test]
    fn agent_instructions_are_introduced_and_withdrawn_as_tagged_updates() {
        use crate::agent::{Agent, AgentInstructions};
        let mut agent = Agent::default_for("build");
        agent.name = "Build".into();
        agent.instructions = Some(AgentInstructions::Text("Be kind.".into()));
        let source = agent_source(&agent);
        let Read::Value(value) = &source.read else { panic!("expected instructions") };
        let initial = (source.initial)(value).unwrap();
        assert_eq!(initial, crate::prompt::system_update(
            "You are the Build agent. Follow these instructions while you are the Build agent:\n\nBe kind."
        ));
        let inactive = (source.removed)(value).unwrap();
        assert!(inactive.contains("You are no longer the Build agent"));
        assert!(inactive.starts_with("<system-update>\n"));
    }

    #[test]
    fn agent_switch_replaces_both_texts_and_ignores_unselected_edits() {
        use crate::agent::{Agent, AgentInstructions};
        let selected = |id: &str, name: &str, text: &str| {
            Agent {
                id: id.into(),
                name: name.into(),
                instructions: Some(AgentInstructions::Selected { selected: text.into(), unselected: format!("Left {name}") }),
                ..Agent::default_for(id)
            }
        };
        let plan = selected("plan", "Plan", "Plan rules");
        let other = selected("review", "Review", "Review rules");
        let source = agent_source(&plan);
        let before = serde_json::to_value(agent_instruction_value(&plan).unwrap()).unwrap();
        let after = serde_json::to_value(agent_instruction_value(&other).unwrap()).unwrap();
        let text = (source.changed)(&before, &after).unwrap();
        assert_eq!(
            text,
            format!(
                "{}\n\n{}",
                crate::prompt::system_update("Left Plan"),
                crate::prompt::system_update("Review rules")
            )
        );
        // Editing only the unselected text while the agent stays selected is not an update.
        let mut edited = agent_instruction_value(&plan).unwrap();
        edited.inactive = "You have left Plan mode".into();
        assert_eq!((source.changed)(&before, &serde_json::to_value(edited).unwrap()), None);
        // Editing the selected text sends the replacement once (`active` holds it for the baseline and
        // `changed` is the text rendered when it is edited mid-session).
        let mut edited = agent_instruction_value(&plan).unwrap();
        edited.active = "New plan rules".into();
        edited.changed = "New plan rules".into();
        assert_eq!(
            (source.changed)(&before, &serde_json::to_value(&edited).unwrap()),
            Some(crate::prompt::system_update("New plan rules"))
        );
    }

    #[test]
    fn switch_text_is_sent_once_and_only_for_agents_with_instructions() {
        use crate::agent::{Agent, AgentInstructions};
        let with = |id: &str| Agent {
            instructions: Some(AgentInstructions::Selected { selected: format!("{id} rules"), unselected: format!("Left {id}") }),
            ..Agent::default_for(id)
        };
        let without = Agent::default_for("build");
        assert_eq!(agent_switch_text(None, Some(&without)), None);
        assert_eq!(agent_switch_text(Some(&without), None), None);
        let a = with("alpha");
        let b = with("beta");
        assert_eq!(
            agent_switch_text(Some(&a), Some(&b)),
            Some(format!(
                "{}\n\n{}",
                crate::prompt::system_update("Left alpha"),
                crate::prompt::system_update("beta rules")
            ))
        );
        assert_eq!(agent_switch_text(Some(&a), Some(&without)), Some(crate::prompt::system_update("Left alpha")));
    }

    #[test]
    fn a_server_that_offers_skills_drops_its_generic_instructions() {
        let tool = |server: &str| rally_mcp::types::Tool {
            server: server.into(),
            name: "lookup".into(),
            description: None,
            input_schema: None,
            output_schema: None,
            codemode: None,
            raw: Map::new(),
        };
        let tools = vec![tool("alpha"), tool("beta")];
        let instructions = vec![("alpha".to_string(), "Alpha".to_string()), ("beta".to_string(), "Beta".to_string())];
        let summaries = mcp_summaries_with_servers(instructions.clone(), &tools, &[], &["alpha".into()]);
        assert_eq!(summaries.iter().map(|s| s.server.as_str()).collect::<Vec<_>>(), ["beta"]);
        assert_eq!(mcp_summaries(instructions, &tools, &[]).len(), 2);
    }

    #[test]
    fn date_format() {
        use chrono::TimeZone;
        let d = chrono::Local.with_ymd_and_hms(2026, 10, 5, 12, 0, 0).unwrap();
        assert_eq!(js_date_string(d), "Mon Oct 05 2026");
    }
}

/// The MCP servers whose instructions this session sees (`McpInstructions.load`): a server is listed when the
/// session can reach at least one of its tools. Without `execute`, Code Mode server tools are exposed directly, so
/// such a server is listed as a direct one.
pub fn mcp_summaries(
    instructions: Vec<(String, String)>,
    tools: &[rally_mcp::types::Tool],
    permissions: &[rally_schema::PermissionRule],
) -> Vec<rally_mcp::naming::InstructionSummary> {
    mcp_summaries_with_servers(instructions, tools, permissions, &[])
}

/// `mcp_summaries` with #66201's rule: a server that offers skills says what it needs to in them, so
/// its generic instructions are not included as well.
pub fn mcp_summaries_with_servers(
    instructions: Vec<(String, String)>,
    tools: &[rally_mcp::types::Tool],
    permissions: &[rally_schema::PermissionRule],
    servers_with_skills: &[String],
) -> Vec<rally_mcp::naming::InstructionSummary> {
    use crate::permission::evaluate;
    let can_execute = evaluate("execute", "*", permissions).effect != rally_schema::Effect::Deny;
    instructions
        .into_iter()
        .filter(|(server, _)| !servers_with_skills.iter().any(|name| name == server))
        .filter_map(|(server, text)| {
            let owned: Vec<_> = tools.iter().filter(|t| t.server == server).collect();
            let codemode = can_execute && owned.first().is_none_or(|t| t.codemode != Some(false));
            let visible =
                owned.iter().any(|t| evaluate(&t.prefixed_name(), "*", permissions).effect != rally_schema::Effect::Deny);
            visible.then_some(rally_mcp::naming::InstructionSummary { server, instructions: text, codemode })
        })
        .collect()
}

/// `core/mcp-guidance` (`core/mcp/instructions.ts`).
/// One skill body that is currently in context, with the version it was loaded at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSkill {
    pub id: String,
    pub version: String,
    pub content: String,
}

/// What a post-compaction re-attach would keep, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReattachPlan {
    pub text: String,
    pub kept: Vec<(String, String)>,
    pub dropped: Vec<(String, String)>,
}

/// Rebuild the skills that must survive a compaction: newest first, one entry per id, each capped
/// by `per_skill` and the whole set by `total`. The newest skill is always kept (truncated to
/// whatever is left); an older one that does not fit is dropped whole, never partially kept.
/// `loaded` is oldest → newest. The budgets count skill bodies; the wrapper is fixed overhead.
pub fn reattach_plan(loaded: &[LoadedSkill], budget: &ReattachBudget) -> ReattachPlan {
    let unit = budget.unit();
    let (per, total) = (budget.per_skill(), budget.total());
    let mut remaining = total;
    let mut seen: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut parts = Vec::new();
    let mut first = true;
    for skill in loaded.iter().rev() {
        if seen.iter().any(|id| id == &skill.id) {
            continue;
        }
        seen.push(skill.id.clone());
        let cap = if first { per.min(remaining) } else { per };
        if cap == 0 {
            dropped.push((skill.id.clone(), skill.version.clone()));
            first = false;
            continue;
        }
        let out = InstructionBudget { limit: cap, unit: Some(unit), strategy: Some(InstructionBudgetStrategy::Head) }.apply(
            "skill_reattach",
            &skill.id,
            &skill.content,
            "Re-read the skill with the skill tool if you need the rest.",
        );
        let count = rally_config::schema::instruction_units(&out.text, unit);
        if !first && count > remaining {
            dropped.push((skill.id.clone(), skill.version.clone()));
            continue;
        }
        remaining = remaining.saturating_sub(count);
        parts.push(format!("<skill id=\"{}\" version=\"{}\">\n{}\n</skill>", skill.id, skill.version, out.text));
        kept.push((skill.id.clone(), skill.version.clone()));
        first = false;
    }
    let text = if parts.is_empty() {
        String::new()
    } else {
        format!(
            "The following skills were loaded earlier in this session and are re-attached after compaction, newest first. Re-read a skill with the skill tool if you need its full content.\n<reattached_skills>\n{}\n</reattached_skills>",
            parts.join("\n")
        )
    };
    ReattachPlan { text, kept, dropped }
}

pub fn mcp_source(servers: Vec<rally_mcp::naming::InstructionSummary>) -> Source {
    mcp_source_budgeted(servers, &InstructionBudgetConfig::default()).0
}

/// Budgeted MCP instructions: `instructions.budget.mcp_instructions` applies per server.
pub fn mcp_source_budgeted(
    mut servers: Vec<rally_mcp::naming::InstructionSummary>,
    budgets: &InstructionBudgetConfig,
) -> (Source, Vec<Truncation>) {
    let mut truncations = Vec::new();
    if let Some(budget) = budgets.get(INSTRUCTION_SOURCE_MCP_INSTRUCTIONS) {
        for server in &mut servers {
            let out = budget.apply(
                INSTRUCTION_SOURCE_MCP_INSTRUCTIONS,
                &server.server,
                &server.instructions,
                "See the MCP server's own documentation for the full instructions.",
            );
            if let Some(t) = out.truncation {
                let unit = unit_name(t.unit);
                tracing::warn!(source = INSTRUCTION_SOURCE_MCP_INSTRUCTIONS, server = %server.server, original = t.original, kept = t.kept, unit, "MCP instructions truncated to their budget");
                truncations.push(t);
            }
            server.instructions = out.text;
        }
    }
    servers.sort_by(|a, b| locale_compare(&a.server, &b.server));
    #[derive(serde::Serialize, serde::Deserialize)]
    struct S {
        server: String,
        instructions: String,
        codemode: bool,
    }
    let to = |v: &Value| -> Option<Vec<rally_mcp::naming::InstructionSummary>> {
        let items: Vec<S> = serde_json::from_value(v.clone()).ok()?;
        Some(items.into_iter().map(|s| rally_mcp::naming::InstructionSummary { server: s.server, instructions: s.instructions, codemode: s.codemode }).collect())
    };
    let read = if servers.is_empty() {
        Read::Removed
    } else {
        Read::Value(serde_json::to_value(servers.iter().map(|s| S { server: s.server.clone(), instructions: s.instructions.clone(), codemode: s.codemode }).collect::<Vec<_>>()).unwrap())
    };
    let (initial_budgets, changed_budgets) = (budgets.clone(), budgets.clone());
    let fit = move |mut items: Vec<rally_mcp::naming::InstructionSummary>, budgets: &InstructionBudgetConfig| {
        if let Some(budget) = budgets.get(INSTRUCTION_SOURCE_MCP_INSTRUCTIONS) {
            for server in &mut items {
                server.instructions = budget
                    .apply(
                        INSTRUCTION_SOURCE_MCP_INSTRUCTIONS,
                        &server.server,
                        &server.instructions,
                        "See the MCP server's own documentation for the full instructions.",
                    )
                    .text;
            }
        }
        items
    };
    let source = Source {
        key: "core/mcp-guidance".into(),
        read,
        initial: Box::new(move |v| to(v).map(|s| rally_mcp::naming::render_instructions(&fit(s, &initial_budgets)))),
        changed: Box::new(move |p, c| {
            let cur = fit(to(c)?, &changed_budgets);
            Some(match to(p) {
                Some(prev) => rally_mcp::naming::render_instructions_update(&fit(prev, &changed_budgets), &cur),
                None => rally_mcp::naming::render_instructions(&cur),
            })
        }),
        removed: Box::new(|_| Some("MCP server instructions are no longer available.".into())),
    };
    (source, truncations)
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use rally_config::schema::{INSTRUCTION_SOURCE_SKILL_BODY, InstructionBudget, InstructionBudgetUnit};

    fn chars(limit: u64) -> InstructionBudget {
        InstructionBudget { limit, unit: Some(InstructionBudgetUnit::Chars), strategy: None }
    }

    fn budgeted(source: &Source) -> String {
        let Read::Value(value) = &source.read else { panic!("expected a value") };
        (source.initial)(value).unwrap()
    }

    #[test]
    fn no_declared_budget_leaves_every_source_unchanged() {
        let budgets = InstructionBudgetConfig::default();
        let files = vec![File { path: "/p/AGENTS.md".into(), content: "x".repeat(10_000) }];

        let (source, cuts) = discovery_source_budgeted(Some(files.clone()), &budgets);
        assert!(cuts.is_empty());
        assert_eq!(budgeted(&source), render_files(&files));

        let skills = vec![SkillSummary { id: "a".into(), name: "A".into(), description: "d".repeat(500) }];
        let (source, cuts) = skill_source_budgeted(skills.clone(), &budgets);
        assert!(cuts.is_empty());
        assert_eq!(budgeted(&source), render_skills(&skills));

        let servers = vec![rally_mcp::naming::InstructionSummary { server: "alpha".into(), instructions: "i".repeat(500), codemode: true }];
        let (source, cuts) = mcp_source_budgeted(servers.clone(), &budgets);
        assert!(cuts.is_empty());
        assert_eq!(budgeted(&source), rally_mcp::naming::render_instructions(&servers));
    }

    #[test]
    fn agents_md_is_budgeted_per_file_with_a_marker() {
        let mut budgets = InstructionBudgetConfig::default();
        budgets.agents_md = Some(chars(120));
        let files = vec![
            File { path: "/p/AGENTS.md".into(), content: "a".repeat(1_000) },
            File { path: "/p/sub/AGENTS.md".into(), content: "b".repeat(50) },
        ];
        let (source, cuts) = discovery_source_budgeted(Some(files), &budgets);
        assert_eq!(cuts.len(), 1, "only the oversized file is cut");
        let text = budgeted(&source);
        assert!(text.contains("/p/AGENTS.md"));
        assert!(text.contains("instructions.budget.agents_md"));
        assert!(text.contains(&format!("{} chars omitted", cuts[0].omitted)), "{text}");
        assert!(text.contains(&"b".repeat(50)), "the small file is unchanged");
    }

    #[test]
    fn skill_descriptions_have_a_per_skill_cap_and_a_listing_budget() {
        let mut budgets = InstructionBudgetConfig::default();
        budgets.skill_description = Some(chars(60));
        let skills = vec![
            SkillSummary { id: "alpha".into(), name: "Alpha".into(), description: "a".repeat(400) },
            SkillSummary { id: "beta".into(), name: "Beta".into(), description: "b".repeat(400) },
        ];
        let (source, cuts) = skill_source_budgeted(skills, &budgets);
        assert_eq!(cuts.len(), 2);
        let text = budgeted(&source);
        assert!(text.contains("<id>alpha</id>") && text.contains("<id>beta</id>"), "ids stay discoverable");
        assert!(text.contains("skill tool"), "the marker says where the full description is");

        let mut budgets = InstructionBudgetConfig::default();
        budgets.skill_listing = Some(chars(700));
        let skills = (0..5)
            .map(|i| SkillSummary { id: format!("s{i}"), name: format!("S{i}"), description: "d".repeat(500) })
            .collect();
        let (source, cuts) = skill_source_budgeted(skills, &budgets);
        assert!(!cuts.is_empty());
        let Read::Value(value) = &source.read else { panic!("expected a value") };
        let listed: Vec<SkillSummary> = serde_json::from_value(value.clone()).unwrap();
        let total: u64 = listed
            .iter()
            .map(|s| rally_config::schema::instruction_units(&s.description, InstructionBudgetUnit::Chars))
            .sum();
        assert!(total <= 700, "{total} description chars");
        let text = budgeted(&source);
        for i in 0..5 {
            assert!(text.contains(&format!("<id>s{i}</id>")), "every skill stays listed");
        }
    }

    #[test]
    fn mcp_instructions_are_budgeted_per_server() {
        let mut budgets = InstructionBudgetConfig::default();
        budgets.mcp_instructions = Some(chars(80));
        let servers = vec![
            rally_mcp::naming::InstructionSummary { server: "alpha".into(), instructions: "a".repeat(500), codemode: true },
            rally_mcp::naming::InstructionSummary { server: "beta".into(), instructions: "short".into(), codemode: false },
        ];
        let (source, cuts) = mcp_source_budgeted(servers, &budgets);
        assert_eq!(cuts.len(), 1);
        let text = budgeted(&source);
        assert!(text.contains("alpha") && text.contains("beta"));
        assert!(text.contains("instructions.budget.mcp_instructions"));
        assert!(text.contains("short"));
    }

    #[test]
    fn the_skill_body_budget_is_a_char_cap() {
        // The source key exists in the shared config even though the tool crate applies it.
        let mut budgets = InstructionBudgetConfig::default();
        budgets.skill_body = Some(chars(10));
        assert_eq!(budgets.get(INSTRUCTION_SOURCE_SKILL_BODY).unwrap().limit, 10);
    }

    fn reattach(per: u64, total: u64, unit: InstructionBudgetUnit) -> ReattachBudget {
        ReattachBudget { per_skill: Some(per), total: Some(total), unit: Some(unit) }
    }

    #[test]
    fn reattach_is_newest_first_and_dedupes_by_id() {
        let skill = |id: &str, v: &str, n: usize| LoadedSkill { id: id.into(), version: v.into(), content: "x".repeat(n) };
        let loaded = vec![skill("a", "1", 80), skill("b", "1", 80), skill("a", "2", 80)];
        let plan = reattach_plan(&loaded, &reattach(100, 250, InstructionBudgetUnit::Chars));
        assert_eq!(plan.kept, vec![("a".to_string(), "2".to_string()), ("b".to_string(), "1".to_string())]);
        assert!(plan.dropped.is_empty());
        assert!(plan.text.contains("id=\"a\" version=\"2\""), "the newest copy wins");
        assert!(!plan.text.contains("id=\"a\" version=\"1\""));
    }

    #[test]
    fn reattach_drops_older_skills_that_do_not_fit_the_total() {
        let skill = |id: &str| LoadedSkill { id: id.into(), version: "1".into(), content: "x".repeat(80) };
        let plan = reattach_plan(&[skill("a"), skill("b"), skill("c")], &reattach(100, 150, InstructionBudgetUnit::Chars));
        assert_eq!(plan.kept, vec![("c".to_string(), "1".to_string())], "newest first, older ones dropped whole");
        assert_eq!(plan.dropped.len(), 2);
    }

    #[test]
    fn reattach_caps_each_skill_and_always_keeps_the_newest() {
        let loaded = vec![LoadedSkill { id: "a".into(), version: "1".into(), content: "x".repeat(1_000) }];
        let plan = reattach_plan(&loaded, &reattach(300, 300, InstructionBudgetUnit::Chars));
        assert_eq!(plan.kept.len(), 1);
        assert!(plan.text.contains("instructions.budget.skill_reattach"));
        assert!(plan.text.contains("Re-read the skill with the skill tool"));
        assert!(reattach_plan(&[], &reattach(50, 50, InstructionBudgetUnit::Chars)).text.is_empty());
    }
}
