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

/// Triage a user task. Pure: no I/O, no host, no model.
pub fn triage(task: &str) -> Triage {
    let text = task.to_lowercase();
    let words = split_words(&text);

    let mut signals: Vec<Signal> = Vec::new();
    let push = |matched: &str, note: &'static str, signals: &mut Vec<Signal>| {
        if !signals.iter().any(|s| s.matched == matched) {
            signals.push(Signal { matched: matched.to_string(), note });
        }
    };

    // Rule 2 — one small edit is never worth a helper.
    let mechanical = MECHANICAL.iter().copied().find(|p| text.contains(p));
    let single_file = names_one_file(&words) && !words.iter().any(|w| w == "and" || w == "every" || w == "all");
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
        return Triage { kind: TaskKind::Mechanical, shape: Shape::Solo, reason, signals };
    }

    let lookup = LOOKUP.iter().copied().find(|p| text.contains(p));
    let review = REVIEW.iter().copied().find(|p| text.contains(p));
    let implementation = IMPLEMENTATION.iter().copied().find(|w| words.iter().any(|t| t == w));
    let architecture = ARCHITECTURE.iter().copied().find(|p| text.contains(p));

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
        return Triage {
            kind: TaskKind::Architecture,
            shape: Shape::Team,
            reason: format!("architecture work ({p}) needs parallel investigation"),
            signals,
        };
    }

    // A lookup or review next to implementation wording is ambiguous; the
    // default keeps that in one agent rather than guessing a split.
    let conflicting = (lookup.is_some() || review.is_some()) && implementation.is_some();

    if let Some(p) = implementation {
        if !conflicting {
            let long = task.chars().count() >= SHORT;
            let conjunction = words.iter().any(|w| w == "and");
            let breadth = BREADTH.iter().copied().find(|w| words.iter().any(|t| t == *w));
            let files = file_like_count(&words);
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
                return Triage { kind: TaskKind::Implementation, shape: Shape::Team, reason: why, signals };
            }
            return Triage {
                kind: TaskKind::Implementation,
                shape: Shape::Solo,
                reason: format!("single small implementation ({p})"),
                signals,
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
        return Triage { kind, shape: Shape::Solo, reason, signals };
    }

    // Rule 7 — nothing matched, or signals conflict: keep it in one agent and
    // say so, rather than adding helpers to a vague task.
    Triage {
        kind: TaskKind::Implementation,
        shape: Shape::Solo,
        reason: "task unclear; not split".to_string(),
        signals,
    }
}

/// Lowercased alphanumeric words, dropping punctuation and separators.
fn split_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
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
fn file_like_count(words: &[String]) -> usize {
    let mut files: Vec<&str> = words.iter().map(String::as_str).filter(|w| is_file_like(w)).collect();
    files.sort_unstable();
    files.dedup();
    files.len()
}

/// Exactly one file named, and no plural ("comment" reads as `comments` once
/// split, so `comments` is deliberately not a match — it is plural prose).
fn names_one_file(words: &[String]) -> bool {
    file_like_count(words) == 1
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
}
