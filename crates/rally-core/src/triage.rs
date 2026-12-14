//! Decide whether a user task needs helpers at all ("solo" vs "team").
//!
//! The `subagent` tool only asks *how* to split work; nothing asked *whether*
//! a task should be split at all, so every task that could use a helper got
//! one. This module answers the cheaper question first, deterministically: a
//! task that fits in one agent stays in one agent, and the transcript can say
//! why. No model call is made — the verdict is a pure function of the text so
//! it is reproducible and cheap enough to run on every message.

/// How hard / what kind of work a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    Lookup,
    Mechanical,
    Review,
    Implementation,
    Architecture,
}

/// Whether the task should be handled by one agent or split across helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Solo,
    Team,
}

/// One reason that contributed to the verdict, so the transcript can say *why*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    /// The matched keyword/pattern, as it appeared in the task text.
    pub matched: String,
    /// How that match pushed the verdict.
    pub note: &'static str,
}

/// The triage result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Triage {
    pub kind: TaskKind,
    pub shape: Shape,
    /// Human-readable, one line, e.g. "implementation touching several areas".
    pub reason: String,
    pub signals: Vec<Signal>,
}

/// Below this many characters a task is assumed to fit in one message.
const SHORT: usize = 200;

/// Words that mark an implementation request.
const IMPLEMENTATION: [&str; 14] = [
    "add",
    "implement",
    "feature",
    "refactor",
    "migrate",
    "support",
    "build",
    "integrate",
    "endpoint",
    "middleware",
    "page",
    "screen",
    "component",
    "module",
];

/// Wording that marks a task as design/debugging, which is always a team job.
const ARCHITECTURE: [&str; 10] = [
    "design",
    "architecture",
    "race condition",
    "deadlock",
    "root cause",
    "why does",
    "debug",
    "redesign",
    "system",
    "tradeoff",
];

/// Single small edits: cheap to do inline, not worth a helper.
const MECHANICAL: [&str; 9] = [
    "typo",
    "rename",
    "format",
    "formatter",
    "whitespace",
    "fix this line",
    "one line",
    "single line",
    "comment",
];

/// Questions about existing code. One reader is enough, so always solo.
const LOOKUP: [&str; 11] = [
    "search",
    "find",
    "grep",
    "look up",
    "lookup",
    "where is",
    "list",
    "explain",
    "what does",
    "show me",
    "read",
];

/// Inspection of existing work rather than changing it.
const REVIEW: [&str; 4] = ["review", "check", "inspect", "audit"];

/// Wording that turns a file count into breadth ("every file", "all crates").
const BREADTH: [&str; 4] = ["every", "all", "across", "each"];

/// Extensions that make a dotted token look like a file name.
const EXTENSIONS: [&str; 22] = [
    "rs", "toml", "json", "jsonc", "md", "ts", "tsx", "js", "jsx", "py", "go", "java", "c", "h",
    "cpp", "hpp", "sh", "css", "html", "yml", "yaml", "sql",
];

/// The keyword read of a task: the original heuristic, kept as one input to the profile (HO-31).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeywordRead {
    pub kind: TaskKind,
    pub shape: Shape,
    pub reason: String,
    pub signals: Vec<Signal>,
    /// The text matched both an inspection family and a change family.
    pub conflicting: bool,
    /// Nothing matched, or the signals conflict: the ask is vague.
    pub vague: bool,
    /// A breadth word ("every", "all", "across", "each") appeared.
    pub breadth: bool,
}

/// Triage a user task. Pure: no I/O, no host, no model.
pub fn triage(task: &str) -> Triage {
    let read = keyword_read(task);
    Triage { kind: read.kind, shape: read.shape, reason: read.reason, signals: read.signals }
}

/// The keyword heuristic, with the context the profile reads. Matching is whole-word: "read" no
/// longer matches "thread", and "add" no longer matches "address".
pub fn keyword_read(task: &str) -> KeywordRead {
    let text = task.to_lowercase();
    let words = split_words(&text);
    let files = file_like_count(&file_tokens(&text));

    let mut signals: Vec<Signal> = Vec::new();
    let push = |matched: &str, note: &'static str, signals: &mut Vec<Signal>| {
        if !signals.iter().any(|s| s.matched == matched) {
            signals.push(Signal { matched: matched.to_string(), note });
        }
    };

    // Rule 2 — one small edit is never worth a helper.
    let mechanical = MECHANICAL.iter().copied().find(|p| words_contain(&words, p));
    let single_file = files == 1 && !words.iter().any(|w| w == "and" || w == "every" || w == "all");
    if let Some(p) = mechanical {
        push(p, "single small edit", &mut signals);
    }
    if single_file {
        push("one file", "change stays in one file", &mut signals);
    }
    if (mechanical.is_some() || single_file) && task.chars().count() < SHORT {
        let reason = match mechanical {
            Some(p) => format!("small mechanical edit ({p})"),
            None => "change touches one file".to_string(),
        };
        return KeywordRead {
            kind: TaskKind::Mechanical,
            shape: Shape::Solo,
            reason,
            signals,
            conflicting: false,
            vague: false,
            breadth: false,
        };
    }

    let lookup = LOOKUP.iter().copied().find(|p| words_contain(&words, p));
    let review = REVIEW.iter().copied().find(|p| words_contain(&words, p));
    let implementation = IMPLEMENTATION.iter().copied().find(|w| words.iter().any(|t| t == w));
    let architecture = ARCHITECTURE.iter().copied().find(|p| words_contain(&words, p));
    let breadth = BREADTH.iter().copied().find(|w| words.iter().any(|t| t == *w));

    if let Some(p) = lookup {
        push(p, "a question about existing code", &mut signals);
    }
    if let Some(p) = review {
        push(p, "inspection of existing work", &mut signals);
    }
    if let Some(p) = implementation {
        push(p, "changes code", &mut signals);
    }
    if let Some(p) = architecture {
        push(p, "design or debugging work", &mut signals);
    }

    // Rule 6 — architecture is always a team job: the lead must not downgrade
    // the model on a design question, so it gets helpers to explore options.
    if let Some(p) = architecture {
        return KeywordRead {
            kind: TaskKind::Architecture,
            shape: Shape::Team,
            reason: format!("architecture work ({p}) needs parallel investigation"),
            signals,
            conflicting: false,
            vague: false,
            breadth: breadth.is_some(),
        };
    }

    // A lookup or review next to implementation wording is ambiguous; the
    // default keeps that in one agent rather than guessing a split.
    let conflicting = (lookup.is_some() || review.is_some()) && implementation.is_some();

    if let Some(p) = implementation {
        if !conflicting {
            let long = task.chars().count() >= SHORT;
            let conjunction = words.iter().any(|w| w == "and");
            if long || conjunction || breadth.is_some() || files > 1 {
                let why = if breadth.is_some() {
                    format!("implementation ({p}) spread across several areas")
                } else if files > 1 {
                    format!("implementation ({p}) touching {files} files")
                } else if long {
                    format!("implementation ({p}) large enough to parallelise")
                } else {
                    format!("implementation ({p}) touching more than one area")
                };
                return KeywordRead {
                    kind: TaskKind::Implementation,
                    shape: Shape::Team,
                    reason: why,
                    signals,
                    conflicting: false,
                    vague: false,
                    breadth: breadth.is_some(),
                };
            }
            return KeywordRead {
                kind: TaskKind::Implementation,
                shape: Shape::Solo,
                reason: format!("single small implementation ({p})"),
                signals,
                conflicting: false,
                vague: false,
                breadth: breadth.is_some(),
            };
        }
    }

    if let Some(p) = review.or(lookup) {
        let kind = if review.is_some() { TaskKind::Review } else { TaskKind::Lookup };
        let reason = match (kind, conflicting) {
            (_, true) => "lookup and implementation mixed; unclear, not split".to_string(),
            (TaskKind::Review, false) => format!("review of existing work ({p})"),
            _ => format!("lookup ({p}) answered by one agent"),
        };
        return KeywordRead {
            kind,
            shape: Shape::Solo,
            reason,
            signals,
            conflicting,
            vague: conflicting,
            breadth: breadth.is_some(),
        };
    }

    // Rule 7 — nothing matched, or signals conflict: keep it in one agent and
    // say so, rather than adding helpers to a vague task.
    KeywordRead {
        kind: TaskKind::Implementation,
        shape: Shape::Solo,
        reason: "task unclear; not split".to_string(),
        signals,
        conflicting,
        vague: true,
        breadth: breadth.is_some(),
    }
}

// ---------------------------------------------------------------------------------------------
// HO-31: task profile
// ---------------------------------------------------------------------------------------------

/// Staffing score a task needs before a team is worth its coordination cost:
/// `parallelism + risk / 2 + length / 3 - ambiguity`.
pub const TEAM_SCORE: i32 = 45;
/// A team is never staffed on a task this ambiguous, whatever its score.
pub const TEAM_AMBIGUITY: u32 = 60;
/// Risk at which an independent review is worth its cost.
pub const REVIEW_RISK: u32 = 60;
/// The most helpers a plan staffs (the Lead and an optional reviewer are not helpers).
pub const MAX_HELPERS: u32 = 3;
/// The expected-size budget: a base, plus per named file, plus per expected-length point.
pub const BUDGET_BASE: u64 = 12_000;
pub const BUDGET_PER_FILE: u64 = 6_000;
pub const BUDGET_PER_LENGTH: u64 = 300;

/// Wording whose mistakes are expensive: migration, deletion, security, concurrency, production.
const RISKY: [&str; 11] = [
    "migrate",
    "migration",
    "delete",
    "drop",
    "security",
    "auth",
    "permission",
    "race condition",
    "deadlock",
    "production",
    "breaking",
];

/// The staffing plan a profile supports, with the budget it implies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffingPlan {
    /// Helpers are justified.
    pub team: bool,
    /// An independent review is worth it (high risk).
    pub reviewer: bool,
    /// Workers to staff beside the Lead (0 solo).
    pub helpers: u32,
    pub budget: Budget,
    /// One line a reviewer can recompute the verdict from.
    pub reason: String,
}

/// What the plan expects to spend. A planning hint, never a hard limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// The rung helpers should be staffed from (see [`crate::ladder::suggested_rung`]).
    pub rung: crate::ladder::Rung,
    /// Expected input tokens for the whole plan.
    pub tokens: u64,
    /// Agents the plan pays for, the Lead included.
    pub agents: u32,
}

/// A task's feature vector and the staffing it supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskProfile {
    pub kind: TaskKind,
    /// The keyword verdict, kept as one input among the numbers below.
    pub shape: Shape,
    /// The keyword heuristic's own reason, kept for the log.
    pub keyword_reason: String,
    /// Distinct file-like paths named.
    pub files: u32,
    /// 0-100: how unclear the ask is.
    pub ambiguity: u32,
    /// 0-100: how separable the work is.
    pub parallelism: u32,
    /// 0-100: what a wrong answer would cost.
    pub risk: u32,
    /// 0-100: how much work it is expected to be.
    pub length: u32,
    /// The keyword signals.
    pub signals: Vec<Signal>,
    /// One line per number, so the log explains itself.
    pub factors: Vec<String>,
    pub plan: StaffingPlan,
}

impl TaskProfile {
    /// The staffing score: separability and size pay, ambiguity costs.
    pub fn score(&self) -> i32 {
        self.parallelism as i32 + (self.risk / 2) as i32 + (self.length / 3) as i32 - self.ambiguity as i32
    }

    /// One line for the log and the child brief.
    pub fn line(&self) -> String {
        let plan = &self.plan;
        format!(
            "task profile: {} (files {}, ambiguity {}, parallelism {}, risk {}, length {}, score {}; helpers {}, reviewer {}, ~{} tok, rung {})",
            if plan.team { "team" } else { "solo" },
            self.files,
            self.ambiguity,
            self.parallelism,
            self.risk,
            self.length,
            self.score(),
            plan.helpers,
            plan.reviewer,
            plan.budget.tokens,
            match plan.budget.rung {
                crate::ladder::Rung::Lookup => "lookup",
                crate::ladder::Rung::Bounded => "bounded",
                crate::ladder::Rung::Focused => "focused",
            }
        )
    }
}

/// Profile a task. Pure and deterministic: the same text always yields the same vector, and no
/// model call is made.
pub fn profile(task: &str) -> TaskProfile {
    let read = keyword_read(task);
    let text = task.to_lowercase();
    let words = split_words(&text);
    let files = file_like_count(&file_tokens(&text)) as u32;
    let chars = task.chars().count() as u32;
    let mut factors: Vec<String> = Vec::new();

    // Parallelism: work that can be handed out independently.
    let mut parallelism = 0u32;
    if read.shape == Shape::Team {
        parallelism += 30;
        factors.push("parallelism +30: the keyword triage sees separable work".into());
    }
    if read.breadth {
        parallelism += 20;
        factors.push("parallelism +20: breadth wording (every/all/across/each)".into());
    }
    if words.iter().any(|w| w == "and") {
        parallelism += 10;
        factors.push("parallelism +10: a conjunction joins asks".into());
    }
    if files >= 2 {
        parallelism += 15;
        factors.push(format!("parallelism +15: {files} files named"));
    }
    if chars >= SHORT as u32 {
        parallelism += 10;
        factors.push("parallelism +10: a long ask".into());
    }
    let parallelism = parallelism.min(100);

    // Ambiguity: how little the ask pins down.
    let mut ambiguity = 0u32;
    if read.vague {
        ambiguity += 40;
        factors.push("ambiguity +40: nothing matched, or the signals conflict".into());
    }
    if read.conflicting {
        ambiguity += 25;
        factors.push("ambiguity +25: inspection and change wording together".into());
    }
    if chars < 40 {
        ambiguity += 10;
        factors.push("ambiguity +10: a very short ask".into());
    }
    let ambiguity = ambiguity.min(100);

    // Risk: what a wrong answer would cost.
    let mut risk = match read.kind {
        TaskKind::Architecture => 40,
        TaskKind::Review => 30,
        TaskKind::Implementation => 20,
        TaskKind::Lookup => 5,
        TaskKind::Mechanical => 0,
    };
    factors.push(format!("risk {risk}: {:?} work", read.kind));
    let risky: Vec<&str> = RISKY.iter().copied().filter(|w| words_contain(&words, w)).collect();
    if !risky.is_empty() {
        let added = (risky.len() as u32 * 10).min(40);
        risk += added;
        factors.push(format!("risk +{added}: {}", risky.join(", ")));
    }
    if files >= 3 {
        risk += 10;
        factors.push(format!("risk +10: {files} files named"));
    }
    let risk = risk.min(100);

    // Expected length: a proxy from the ask's size and the areas it names.
    let mut length = (chars / 20).min(40);
    length += files.min(5) * 8;
    if read.kind == TaskKind::Architecture {
        length += 20;
    }
    if read.shape == Shape::Team {
        length += 10;
    }
    let length = length.min(100);

    // The staffing decision: solo by default. A team is staffed only when the score pays for
    // coordination and the ask is clear enough to divide; the keyword verdict is one input.
    let score = parallelism as i32 + (risk / 2) as i32 + (length / 3) as i32 - ambiguity as i32;
    let blocked = matches!(read.kind, TaskKind::Mechanical | TaskKind::Lookup);
    let team = score >= TEAM_SCORE && ambiguity <= TEAM_AMBIGUITY && !blocked;
    let helpers =
        if team { (1 + u32::from(files >= 2) + u32::from(parallelism >= 70)).min(MAX_HELPERS) } else { 0 };
    let reviewer = risk >= REVIEW_RISK;
    let agents = 1 + helpers + u32::from(reviewer);
    let per_agent = BUDGET_BASE + files as u64 * BUDGET_PER_FILE + length as u64 * BUDGET_PER_LENGTH;
    let budget = Budget { rung: crate::ladder::suggested_rung(risk, length, ambiguity), tokens: per_agent * agents as u64, agents };
    let verdict = if team {
        format!("team: score {score} >= {TEAM_SCORE}, ambiguity {ambiguity} <= {TEAM_AMBIGUITY}")
    } else if blocked {
        format!("solo: {:?} work does not need helpers", read.kind)
    } else if score < TEAM_SCORE {
        format!("solo: score {score} < {TEAM_SCORE}")
    } else {
        format!("solo: ambiguity {ambiguity} > {TEAM_AMBIGUITY}")
    };
    TaskProfile {
        kind: read.kind,
        shape: read.shape,
        keyword_reason: read.reason.clone(),
        files,
        ambiguity,
        parallelism,
        risk,
        length,
        signals: read.signals,
        factors,
        plan: StaffingPlan { team, reviewer, helpers, budget, reason: format!("{verdict}; keyword read: {}", read.reason) },
    }
}


/// Lowercased alphanumeric words, dropping punctuation and separators.
fn split_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Whether `phrase` occurs in `words` as whole words: "read" does not match "thread".
fn words_contain(words: &[String], phrase: &str) -> bool {
    let needle: Vec<String> = split_words(phrase);
    !needle.is_empty() && words.windows(needle.len()).any(|window| window == needle.as_slice())
}

/// Whitespace tokens with the punctuation that makes a file name kept (`foo.rs`,
/// `src/main.rs`): the keyword words drop the dots.
fn file_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|token| {
            token
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '.' && c != '_' && c != '-')
                .to_string()
        })
        .filter(|token| !token.is_empty())
        .collect()
}

/// A token that looks like a file: `foo.rs`, `src/main.rs`, `crates/x/src/y.toml`.
fn is_file_like(word: &str) -> bool {
    if word.contains('/') {
        return true;
    }
    let Some((_, rest)) = word.rsplit_once('.') else { return false };
    !rest.is_empty() && EXTENSIONS.contains(&rest)
}

/// How many distinct file-like tokens the text names.
fn file_like_count(tokens: &[String]) -> usize {
    let mut files: Vec<&str> = tokens.iter().map(String::as_str).filter(|w| is_file_like(w)).collect();
    files.sort_unstable();
    files.dedup();
    files.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typo_is_mechanical_and_solo() {
        let t = triage("fix this typo in the README");
        assert_eq!(t.kind, TaskKind::Mechanical);
        assert_eq!(t.shape, Shape::Solo);
    }

    #[test]
    fn rename_is_mechanical_and_solo() {
        let t = triage("rename the field");
        assert_eq!(t.kind, TaskKind::Mechanical);
        assert_eq!(t.shape, Shape::Solo);
    }

    #[test]
    fn where_is_is_lookup_and_solo() {
        let t = triage("where is the session store defined?");
        assert_eq!(t.kind, TaskKind::Lookup);
        assert_eq!(t.shape, Shape::Solo);
    }

    #[test]
    fn explain_is_lookup_and_solo() {
        let t = triage("explain how the job recovery works");
        assert_eq!(t.kind, TaskKind::Lookup);
        assert_eq!(t.shape, Shape::Solo);
    }

    #[test]
    fn review_is_solo() {
        let t = triage("review the scheduler change");
        assert_eq!(t.kind, TaskKind::Review);
        assert_eq!(t.shape, Shape::Solo);
    }

    #[test]
    fn endpoint_plus_and_is_team() {
        let t = triage("add rate limiting to every API endpoint and update the docs");
        assert_eq!(t.kind, TaskKind::Implementation);
        assert_eq!(t.shape, Shape::Team);
    }

    #[test]
    fn component_plus_and_is_team() {
        let t = triage("implement a login page component and wire it into the router");
        assert_eq!(t.kind, TaskKind::Implementation);
        assert_eq!(t.shape, Shape::Team);
    }

    #[test]
    fn design_is_architecture_and_team() {
        let t = triage("design the caching architecture for the relay");
        assert_eq!(t.kind, TaskKind::Architecture);
        assert_eq!(t.shape, Shape::Team);
    }

    #[test]
    fn race_condition_is_architecture_and_team() {
        let t = triage("debug the race condition in the coordinator");
        assert_eq!(t.kind, TaskKind::Architecture);
        assert_eq!(t.shape, Shape::Team);
    }

    #[test]
    fn vague_task_defaults_to_solo_and_says_why() {
        let t = triage("make it better");
        assert_eq!(t.shape, Shape::Solo);
        assert!(t.reason.contains("unclear") && t.reason.contains("not split"), "reason: {}", t.reason);
    }

    #[test]
    fn long_implementation_without_and_is_team() {
        let task = "implement a persistent shell daemon that keeps a pty alive between calls, \
                    survives restarts of the parent process, reattaches output buffers, reports \
                    exit codes, streams stdout incrementally to the caller";
        assert!(task.chars().count() >= SHORT);
        assert!(!task.split(|c: char| !c.is_alphanumeric()).any(|w| w == "and"), "task must not contain and");
        let t = triage(task);
        assert_eq!(t.kind, TaskKind::Implementation);
        assert_eq!(t.shape, Shape::Team);
        assert!(t.reason.contains("large"), "reason: {}", t.reason);
    }

    #[test]
    fn signals_are_collected_and_deduplicated() {
        let t = triage("implement the login page component and the endpoint");
        assert!(!t.signals.is_empty());
        assert!(t.signals.iter().any(|s| s.matched == "implement"));
        assert!(!t.signals.iter().any(|s| s.matched == "page"), "signals are keyword matches, not every word");
        let repeated = triage("add a page to the crate");
        let matched: Vec<&str> = repeated.signals.iter().map(|s| s.matched.as_str()).collect();
        let mut unique = matched.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(matched.len(), unique.len(), "duplicate signals: {matched:?}");
    }

    #[test]
    fn triage_is_repeatable() {
        for task in [
            "fix this typo in the README",
            "add rate limiting to every API endpoint and update the docs",
            "make it better",
            "design the caching architecture for the relay",
        ] {
            assert_eq!(triage(task), triage(task));
        }
    }

    #[test]
    fn unicode_is_handled_without_panicking() {
        let long = "實現一個登錄頁面組件並將其接入路由器".repeat(12);
        for task in ["修正 README 中的拼写錯誤", "explain the café module ünïcode ✔", long.as_str()] {
            let t = triage(task);
            assert!(t.reason.chars().count() < 120);
        }
    }

    #[test]
    fn keywords_match_whole_words_only() {
        // "read" inside "thread" (and "readme") is not a lookup.
        let t = triage("fix the thread handling in the coordinator");
        assert_eq!(t.kind, TaskKind::Implementation);
        assert!(!t.signals.iter().any(|s| s.matched == "read"), "{:?}", t.signals);
        assert_eq!(triage("read the file").kind, TaskKind::Lookup);
        // "add" inside "address" is not an implementation keyword either.
        let t = triage("the address parsing is slow");
        assert!(!t.signals.iter().any(|s| s.matched == "add"), "{:?}", t.signals);
    }

    #[test]
    fn the_profile_keeps_triage_as_one_input() {
        let typo = profile("fix this typo in the README");
        assert_eq!(typo.shape, Shape::Solo);
        assert!(!typo.plan.team, "a typo is never a team");
        assert!(typo.plan.reason.contains("mechanical"), "{}", typo.plan.reason);

        let broad = profile("add rate limiting to every API endpoint and update the docs");
        assert_eq!(broad.shape, Shape::Team);
        assert!(broad.plan.team, "{broad:#?}");
        assert!(broad.parallelism >= 50, "{broad:#?}");
        assert!(broad.plan.helpers >= 1);

        let vague = profile("make it better");
        assert!(!vague.plan.team, "unclear work stays solo");
        assert!(vague.ambiguity >= 40);
    }

    #[test]
    fn the_profile_is_deterministic_and_explains_itself() {
        for task in [
            "fix this typo in the README",
            "add rate limiting to every API endpoint and update the docs",
            "make it better",
            "design the caching architecture for the relay",
        ] {
            let first = profile(task);
            assert_eq!(first, profile(task), "the profile is a pure function of the text");
            assert!(first.line().starts_with("task profile:"), "{}", first.line());
            assert!(first.line().contains(&format!("score {}", first.score())));
            // Every non-zero number has at least one factor line behind it.
            for (value, prefix) in [
                (first.parallelism, "parallelism"),
                (first.ambiguity, "ambiguity"),
                (first.risk, "risk"),
            ] {
                if value > 0 {
                    assert!(first.factors.iter().any(|f| f.starts_with(prefix)), "{prefix} {value}: {:?}", first.factors);
                }
            }
        }
    }

    #[test]
    fn risk_picks_the_rung_and_the_reviewer() {
        let calm = profile("add a small helper for parsing dates");
        assert!(!calm.plan.reviewer, "{calm:#?}");
        assert_eq!(calm.plan.budget.rung, crate::ladder::Rung::Lookup);

        let risky = profile("migrate the production auth database and delete the old permission rows");
        assert!(risky.risk >= REVIEW_RISK, "{risky:#?}");
        assert!(risky.plan.reviewer, "{risky:#?}");
        assert_ne!(risky.plan.budget.rung, crate::ladder::Rung::Lookup);
    }

    #[test]
    fn a_team_budget_covers_every_agent() {
        let p = profile("add rate limiting to every API endpoint and update the docs");
        assert!(p.plan.team);
        assert!(p.plan.budget.agents >= 2, "{p:#?}");
        assert_eq!(p.plan.budget.tokens % p.plan.budget.agents as u64, 0);
    }
}
