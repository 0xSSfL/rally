//! Session-end learning candidate detection (opt-in, deterministic, no LLM).
//!
//! Hermes Agent learns through a background review fork: counters (10 user
//! turns for memory, 10 tool iterations for skills) spawn a forked agent that
//! replays the conversation and may write memory/skill stores directly. That
//! costs a second model pass per trigger and writes without review on the
//! CLI. Rally's long memory is the owner's Obsidian vault on the control
//! machine, and its rule is reviewed write-back only
//! (`rally_memory_loop`): agents propose, the owner approves.
//!
//! This module is the missing front half of that loop, kept deliberately
//! cheap and honest:
//!
//! * **Trigger** — [`review_trigger`] mirrors Hermes' two counters, with the
//!   unit fixed: tool iterations also count toward memory review, so one
//!   long single-prompt session (the common Rally shape) still gets reviewed
//!   instead of waiting for ten human prompts that may never come.
//! * **Detection** — [`detect_candidates`] scans a finished session's signals
//!   (user text + tool outcomes) and emits *proposals*, never writes:
//!   a skill candidate when a non-trivial multi-tool workflow succeeded
//!   (especially after a failure the agent recovered from — the trajectory
//!   worth keeping), and a lesson/user-preference candidate when the owner
//!   corrected the agent ("don't…", "always…", "from now on…").
//! * **Safety** — opt-in gate first (off means no scan, no proposals),
//!   secret-shaped text is refused outright, evidence quotes are capped,
//!   candidates are deduped and capped per session. A candidate is a value
//!   for the reviewed queue; approving/installing stays an owner action.
//! * **Curator** — [`curator_transition`] is the deterministic lifecycle
//!   half of Hermes' curator for agent-created skills: active → stale →
//!   archive *candidate*. Pinned or non-agent-created skills are never
//!   touched, and nothing here deletes or moves a file.
//!
//! The detector is pure over its input so it can be unit-tested and
//! micro-benchmarked without a model, a vault, or the network. Wiring: the
//! session-end hook maps a finished session to [`SessionSignals`], calls
//! [`detect_candidates`] only when lesson capture is enabled, and feeds each
//! candidate to the reviewed queue as a proposal (kind `skill` / `lesson`).

use std::collections::HashSet;

/// Hermes defaults: memory review every 10 user turns, skill review every
/// 10 tool-calling iterations. Kept as named constants so config can move
/// them later without hunting literals.
pub const MEMORY_NUDGE_TURNS: u32 = 10;
pub const SKILL_NUDGE_ITERATIONS: u32 = 10;
/// A session shorter than this is not worth a review fork/proposal scan at
/// session end (Hermes' pre-compression flush uses 6 user turns).
pub const SESSION_END_MIN_TURNS: u32 = 2;
/// Evidence quotes and titles stay short: a proposal is a pointer back to
/// the session, not a copy of it.
pub const MAX_EVIDENCE_CHARS: usize = 240;
pub const MAX_TITLE_CHARS: usize = 80;
pub const MAX_CANDIDATES_PER_SESSION: usize = 3;
/// Curator lifecycle defaults (Hermes: stale 14 d, archive 30 d at the
/// inspected revision; older docs said 30/90 — the code wins).
pub const STALE_AFTER_DAYS: i64 = 14;
pub const ARCHIVE_AFTER_DAYS: i64 = 30;

/// One tool call's outcome, as the session record knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSignal {
    pub name: String,
    pub ok: bool,
}

/// The finished session, reduced to what detection needs. Built by the
/// caller from the stored transcript; no transcript text is retained here
/// beyond capped evidence quotes in the emitted candidates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSignals {
    pub session_id: String,
    /// User messages in order (corrections live here).
    pub user_texts: Vec<String>,
    /// Tool calls in order, across all turns.
    pub tool_calls: Vec<ToolSignal>,
    /// The session reached a successful outcome (final turn completed).
    pub completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateKind {
    /// Procedural memory: a reusable workflow, rendered as a SKILL.md draft.
    Skill,
    /// Declarative memory: a project/environment fact or correction.
    Lesson,
    /// User modeling: how the owner wants to work (USER.md equivalent).
    UserPreference,
}

impl CandidateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateKind::Skill => "skill",
            CandidateKind::Lesson => "lesson",
            CandidateKind::UserPreference => "user_preference",
        }
    }
}

/// A proposal for the reviewed queue. `body` is Markdown the owner reads
/// before anything is written anywhere; `evidence` says why it was proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub kind: CandidateKind,
    pub title: String,
    pub body: String,
    pub evidence: Vec<String>,
    /// Explainable strength, 0..=100. Advisory ordering only — never an
    /// auto-approve threshold.
    pub score: u32,
    /// Normalized identity for queue dedupe across sessions.
    pub dedupe_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTrigger {
    None,
    Memory,
    Skill,
    Both,
}

/// Hermes' two counters, with tool iterations counting toward both reviews.
/// `turns_since_memory` / `iterations_since_skill` are the caller's durable
/// counters (rebuilt from history on resume, as Hermes does); this only
/// decides. A zero interval disables that review, as in Hermes.
pub fn review_trigger(
    turns_since_memory: u32,
    iterations_since_skill: u32,
    memory_interval: u32,
    skill_interval: u32,
) -> ReviewTrigger {
    let memory = memory_interval > 0
        && (turns_since_memory >= memory_interval
            || iterations_since_skill >= memory_interval.saturating_mul(SKILL_NUDGE_ITERATIONS));
    let skill = skill_interval > 0 && iterations_since_skill >= skill_interval;
    match (memory, skill) {
        (true, true) => ReviewTrigger::Both,
        (true, false) => ReviewTrigger::Memory,
        (false, true) => ReviewTrigger::Skill,
        (false, false) => ReviewTrigger::None,
    }
}

/// Whether a finished session is worth scanning for candidates at all.
/// Opt-in is the caller's gate; this is the size gate.
pub fn worth_scanning(signals: &SessionSignals) -> bool {
    signals.completed
        && (signals.user_texts.len() as u32 >= SESSION_END_MIN_TURNS
            || signals.tool_calls.len() as u32 >= SKILL_NUDGE_ITERATIONS)
}

/// Secret-shaped text never becomes a proposal (and therefore never reaches
/// the vault or a skill). Deliberately narrow, like the queue's screen:
/// labelled assignments and known key shapes.
fn looks_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const LABELS: [&str; 8] = [
        "api_key", "api-key", "apikey", "access_token", "auth_token", "password=", "passwd=", "secret=",
    ];
    if LABELS.iter().any(|label| lower.contains(label)) {
        return true;
    }
    const PREFIXES: [&str; 6] = ["sk-", "ghp_", "github_pat_", "akia", "xoxb-", "-----begin"];
    PREFIXES.iter().any(|prefix| lower.contains(prefix))
        || lower.contains("bearer ")
}

fn cap(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn normalize_key(text: &str) -> String {
    let mut key = String::new();
    let mut last_space = true;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            key.extend(ch.to_lowercase());
            last_space = false;
        } else if !last_space {
            key.push(' ');
            last_space = true;
        }
    }
    key.trim().to_string()
}

fn slug(text: &str) -> String {
    let key = normalize_key(text).replace(' ', "-");
    let slug: String = key.chars().take(48).collect();
    slug.trim_matches('-').to_string()
}

/// Correction / standing-preference markers in owner text. Matched on word
/// boundaries of the lowercased text; the quote itself is the evidence.
const PREFERENCE_MARKERS: [&str; 10] = [
    "from now on",
    "always ",
    "never ",
    "don't ",
    "do not ",
    "i prefer",
    "remember that",
    "remember:",
    "instead of",
    "stop doing",
];

fn preference_candidate(signals: &SessionSignals, seen: &mut HashSet<String>) -> Vec<Candidate> {
    let mut out = Vec::new();
    for text in &signals.user_texts {
        let lower = format!(" {} ", text.to_ascii_lowercase());
        let Some(marker) = PREFERENCE_MARKERS.iter().find(|m| lower.contains(*m)) else {
            continue;
        };
        if looks_secret(text) {
            continue;
        }
        let quote = cap(text, MAX_EVIDENCE_CHARS);
        let dedupe_key = format!("user_preference:{}", normalize_key(&quote));
        if !seen.insert(dedupe_key.clone()) {
            continue;
        }
        out.push(Candidate {
            kind: CandidateKind::UserPreference,
            title: cap(&format!("Owner preference: {quote}"), MAX_TITLE_CHARS),
            body: format!(
                "## Proposed user preference\n\n> {quote}\n\nSource session: `{}`. \
                 Confirm this is a standing preference, not a one-off, before saving it to long memory.\n",
                signals.session_id
            ),
            evidence: vec![format!("owner correction marker “{}”", marker.trim())],
            score: 70,
            dedupe_key,
        });
    }
    out
}

/// A skill candidate needs a real workflow: enough tool iterations, more
/// than one kind of tool, and a successful outcome. A failure the agent
/// recovered from raises the score — that trajectory is the lesson Hermes'
/// review fork is prompted to look for ("hit dead ends before finding the
/// path that works").
fn skill_candidate(signals: &SessionSignals) -> Option<Candidate> {
    let iterations = signals.tool_calls.len() as u32;
    let distinct: HashSet<&str> = signals.tool_calls.iter().map(|t| t.name.as_str()).collect();
    if !signals.completed || iterations < SKILL_NUDGE_ITERATIONS || distinct.len() < 3 {
        return None;
    }
    // Recovery: a tool that failed and later succeeded.
    let mut failed: HashSet<&str> = HashSet::new();
    let mut recovered: Vec<&str> = Vec::new();
    for call in &signals.tool_calls {
        if call.ok {
            if failed.contains(call.name.as_str()) && !recovered.contains(&call.name.as_str()) {
                recovered.push(call.name.as_str());
            }
        } else {
            failed.insert(call.name.as_str());
        }
    }
    // The workflow, as the successful tool sequence with repeats collapsed.
    let mut steps: Vec<&str> = Vec::new();
    for call in signals.tool_calls.iter().filter(|t| t.ok) {
        if steps.last() != Some(&call.name.as_str()) {
            steps.push(call.name.as_str());
        }
    }
    let task = signals.user_texts.first().map(|t| cap(t, MAX_TITLE_CHARS)).unwrap_or_default();
    if looks_secret(&task) {
        return None;
    }
    let name = {
        let s = slug(&task);
        if s.is_empty() { "session-workflow".to_string() } else { s }
    };
    let mut score = 50 + (iterations.min(30) - SKILL_NUDGE_ITERATIONS) + (distinct.len() as u32).min(10);
    if !recovered.is_empty() {
        score += 20;
    }
    let mut body = format!(
        "---\nname: {name}\ndescription: Proposed from session {} — review before installing.\nstatus: proposed\n---\n\n# {task}\n\n## Workflow that worked\n\n",
        signals.session_id
    );
    for (i, step) in steps.iter().enumerate() {
        body.push_str(&format!("{}. `{step}`\n", i + 1));
    }
    if !recovered.is_empty() {
        body.push_str(&format!(
            "\n## Pitfalls\n\n- {} failed first and succeeded on a later attempt; keep the recovery path, not just the happy path.\n",
            recovered.join(", ")
        ));
    }
    body.push_str("\n## Verify\n\n- Re-run the workflow end to end before trusting this skill.\n");
    let mut evidence = vec![
        format!("{iterations} tool iterations across {} distinct tools", distinct.len()),
        "session completed successfully".to_string(),
    ];
    if !recovered.is_empty() {
        evidence.push(format!("recovered from failure in: {}", recovered.join(", ")));
    }
    Some(Candidate {
        kind: CandidateKind::Skill,
        title: cap(&format!("Skill candidate: {task}"), MAX_TITLE_CHARS),
        body,
        evidence,
        score: score.min(100),
        dedupe_key: format!("skill:{name}"),
    })
}

/// Scan a finished session for learning candidates. `enabled` is the
/// owner's opt-in (lesson capture); when off this is a no-op, so wiring it
/// unconditionally at session end is safe. Proposals only — nothing is
/// written, installed, or sent anywhere by this function.
pub fn detect_candidates(enabled: bool, signals: &SessionSignals) -> Vec<Candidate> {
    if !enabled || !worth_scanning(signals) {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut candidates = preference_candidate(signals, &mut seen);
    if let Some(skill) = skill_candidate(signals) {
        if seen.insert(skill.dedupe_key.clone()) {
            candidates.push(skill);
        }
    }
    candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.dedupe_key.cmp(&b.dedupe_key)));
    candidates.truncate(MAX_CANDIDATES_PER_SESSION);
    candidates
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuratorTransition {
    /// Leave it alone (pinned, not agent-created, or recently used).
    Keep,
    /// Mark stale: unused past the stale threshold.
    MarkStale,
    /// Propose archiving (recoverable, owner-approved): unused past the
    /// archive threshold. Never a delete.
    ProposeArchive,
}

/// Deterministic curator lifecycle for one skill. Only agent-created,
/// unpinned skills ever transition — bundled/user skills are the owner's,
/// exactly Hermes' invariant.
pub fn curator_transition(
    created_by_agent: bool,
    pinned: bool,
    days_since_last_use: i64,
    stale_after_days: i64,
    archive_after_days: i64,
) -> CuratorTransition {
    if !created_by_agent || pinned {
        return CuratorTransition::Keep;
    }
    // Floor the thresholds like Hermes does: a zero/negative config must
    // never mass-archive every skill on the next pass.
    let stale = stale_after_days.max(1);
    let archive = archive_after_days.max(stale + 1);
    if days_since_last_use >= archive {
        CuratorTransition::ProposeArchive
    } else if days_since_last_use >= stale {
        CuratorTransition::MarkStale
    } else {
        CuratorTransition::Keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(spec: &[(&str, bool)]) -> Vec<ToolSignal> {
        spec.iter().map(|(name, ok)| ToolSignal { name: name.to_string(), ok: *ok }).collect()
    }

    fn workflow_session() -> SessionSignals {
        SessionSignals {
            session_id: "ses_test".into(),
            user_texts: vec![
                "fix the flaky export test".into(),
                "from now on always run the full suite before saying done".into(),
            ],
            tool_calls: tools(&[
                ("grep", true),
                ("read", true),
                ("shell", false),
                ("edit", true),
                ("shell", true),
                ("read", true),
                ("edit", true),
                ("shell", true),
                ("grep", true),
                ("shell", true),
                ("read", true),
            ]),
            completed: true,
        }
    }

    #[test]
    fn opt_in_off_is_a_no_op() {
        assert!(detect_candidates(false, &workflow_session()).is_empty());
    }

    #[test]
    fn trivial_or_unfinished_sessions_propose_nothing() {
        let mut signals = workflow_session();
        signals.tool_calls.truncate(3);
        signals.user_texts.truncate(1);
        assert!(detect_candidates(true, &signals).is_empty());
        let mut unfinished = workflow_session();
        unfinished.completed = false;
        assert!(detect_candidates(true, &unfinished).is_empty());
    }

    #[test]
    fn recovered_workflow_becomes_a_skill_proposal_not_an_install() {
        let candidates = detect_candidates(true, &workflow_session());
        let skill = candidates.iter().find(|c| c.kind == CandidateKind::Skill).expect("skill candidate");
        assert!(skill.body.contains("status: proposed"));
        assert!(skill.body.contains("## Pitfalls"));
        assert!(skill.evidence.iter().any(|e| e.contains("recovered from failure")));
        assert!(skill.score > 70);
    }

    #[test]
    fn owner_correction_becomes_a_preference_proposal() {
        let candidates = detect_candidates(true, &workflow_session());
        let pref = candidates
            .iter()
            .find(|c| c.kind == CandidateKind::UserPreference)
            .expect("preference candidate");
        assert!(pref.body.contains("always run the full suite"));
        assert!(pref.dedupe_key.starts_with("user_preference:"));
    }

    #[test]
    fn secret_shaped_text_is_refused() {
        let mut signals = workflow_session();
        signals.user_texts = vec![
            "always use api_key=sk-live-123 for this".into(),
            "never commit the password=hunter2 file".into(),
        ];
        let candidates = detect_candidates(true, &signals);
        assert!(candidates.iter().all(|c| c.kind != CandidateKind::UserPreference));
        assert!(candidates.iter().all(|c| !c.body.contains("sk-live")));
    }

    #[test]
    fn duplicate_corrections_dedupe_and_cap_holds() {
        let mut signals = workflow_session();
        signals.user_texts = (0..8).map(|i| format!("always do thing {i}")).collect();
        signals.user_texts.push("always do thing 0".into());
        let candidates = detect_candidates(true, &signals);
        assert!(candidates.len() <= MAX_CANDIDATES_PER_SESSION);
        let keys: HashSet<&str> = candidates.iter().map(|c| c.dedupe_key.as_str()).collect();
        assert_eq!(keys.len(), candidates.len());
    }

    #[test]
    fn trigger_counters_match_hermes_units() {
        // 10 human turns -> memory; 10 tool iterations -> skill.
        assert_eq!(review_trigger(10, 0, 10, 10), ReviewTrigger::Memory);
        assert_eq!(review_trigger(1, 10, 10, 10), ReviewTrigger::Skill);
        assert_eq!(review_trigger(10, 10, 10, 10), ReviewTrigger::Both);
        assert_eq!(review_trigger(3, 4, 10, 10), ReviewTrigger::None);
        // One long single-prompt session still earns a memory review.
        assert_eq!(review_trigger(1, 100, 10, 10), ReviewTrigger::Both);
        // Zero disables, as in Hermes.
        assert_eq!(review_trigger(99, 99, 0, 0), ReviewTrigger::None);
    }

    #[test]
    fn curator_never_touches_pinned_or_user_skills() {
        assert_eq!(curator_transition(false, false, 365, 14, 30), CuratorTransition::Keep);
        assert_eq!(curator_transition(true, true, 365, 14, 30), CuratorTransition::Keep);
        assert_eq!(curator_transition(true, false, 3, 14, 30), CuratorTransition::Keep);
        assert_eq!(curator_transition(true, false, 14, 14, 30), CuratorTransition::MarkStale);
        assert_eq!(curator_transition(true, false, 30, 14, 30), CuratorTransition::ProposeArchive);
        // Broken config cannot mass-archive.
        assert_eq!(curator_transition(true, false, 0, 0, 0), CuratorTransition::Keep);
    }

    /// Micro-benchmark: detection cost per finished session, vs Hermes'
    /// background-review fork (a second model pass, ~30k tokens by its own
    /// docs). Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_detect_candidates() {
        let signals = workflow_session();
        let rounds = 20_000;
        let start = std::time::Instant::now();
        let mut total = 0usize;
        for _ in 0..rounds {
            total += detect_candidates(true, &signals).len();
        }
        let elapsed = start.elapsed();
        println!(
            "detect_candidates: {} rounds, {} candidates, {:?} total, {:.2} µs/session",
            rounds,
            total,
            elapsed,
            elapsed.as_secs_f64() * 1e6 / rounds as f64
        );
        assert!(total > 0);
    }
}
