//! The reviewer child's verdict on a task branch.
//!
//! A team closes its loop with an independent `reviewer` child whose answer the
//! Lead reads and turns into the next round's brief. A verdict written as prose
//! cannot become a brief, so the reviewer answers in JSON and this module is the
//! only place that reads it: unparseable text is `None`, never a guess. Guessing
//! would silently approve work nobody checked.

use serde::Deserialize;

/// What a `reviewer` child concluded about a task branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    Block { blocking: Vec<Blocking> },
}

/// One blocking finding: where, and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocking {
    pub path: String,
    /// 1-based line when the reviewer gave one.
    pub line: Option<u64>,
    pub issue: String,
}

/// The wire shape, kept separate from [`Verdict`] so an unknown key is ignored
/// rather than rejected, and a missing field is a parse failure, not a default.
#[derive(Deserialize)]
struct Reply {
    verdict: String,
    blocking: Option<Vec<Finding>>,
}

#[derive(Deserialize)]
struct Finding {
    path: String,
    /// The reviewer may write a float or a string; both are read, anything else fails.
    line: Option<serde_json::Value>,
    issue: String,
}

impl Finding {
    fn into_blocking(self) -> Option<Blocking> {
        let path = self.path.trim().to_string();
        let issue = self.issue.trim().to_string();
        if path.is_empty() || issue.is_empty() {
            return None;
        }
        let line = match self.line {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Number(n)) => n.as_u64(),
            Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|n| *n > 0);
        Some(Blocking { path, line, issue })
    }
}

/// Parse the reviewer's reply. Accepts the JSON object anywhere in the text (the model may wrap it in
/// prose or a code fence), requires `"verdict": "approve" | "block"` case-insensitively, and requires
/// at least one blocking item for `block`. Anything unparseable is `None`: a verdict is
/// machine-readable or it did not happen, and guessing would silently approve work.
pub fn parse(text: &str) -> Option<Verdict> {
    // The outermost pair: nested objects inside `blocking` must not end the slice early.
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end < start {
        return None;
    }
    let reply: Reply = serde_json::from_str(&text[start..=end]).ok()?;
    match reply.verdict.trim().to_ascii_lowercase().as_str() {
        "approve" => Some(Verdict::Approve),
        "block" => {
            let blocking: Vec<Blocking> =
                reply.blocking.unwrap_or_default().into_iter().filter_map(Finding::into_blocking).collect();
            // A block naming nothing would be a wake-up with no brief to act on.
            if blocking.is_empty() {
                return None;
            }
            Some(Verdict::Block { blocking })
        }
        _ => None,
    }
}

/// The next round's brief lines for a blocked verdict, so the Lead can `send_message` the owning
/// child. One line per finding, `"<path>:<line> — <issue>"`, with the line omitted when absent.
pub fn blocking_lines(blocking: &[Blocking]) -> Vec<String> {
    blocking
        .iter()
        .map(|b| match b.line {
            Some(line) => format!("{}:{} — {}", b.path, line, b.issue),
            None => format!("{} — {}", b.path, b.issue),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_object_applies() {
        assert_eq!(parse(r#"{"verdict": "approve"}"#), Some(Verdict::Approve));
    }

    #[test]
    fn fenced_object_with_prose_applies() {
        let text = "I checked the branch.\n\n```json\n{\"verdict\": \"approve\"}\n```\n\nNothing else to add.";
        assert_eq!(parse(text), Some(Verdict::Approve));
    }

    #[test]
    fn whitespace_and_mixed_case_apply() {
        for text in [r#"{"verdict":"  Approve  "}"#, "{\n  \"verdict\" : \"APPROVE\"\n}", r#"{"verdict":"ApPrOvE"}"#] {
            assert_eq!(parse(text), Some(Verdict::Approve), "text: {text}");
        }
    }

    #[test]
    fn block_with_two_findings() {
        let text = r#"{"verdict":"block","blocking":[
            {"path":"crates/rally-core/src/job.rs","line":42,"issue":"panic on a missing row"},
            {"path":"README.md","issue":"still documents the old flag"}
        ]}"#;
        let Some(Verdict::Block { blocking }) = parse(text) else { panic!("expected a block") };
        assert_eq!(
            blocking,
            vec![
                Blocking {
                    path: "crates/rally-core/src/job.rs".into(),
                    line: Some(42),
                    issue: "panic on a missing row".into(),
                },
                Blocking { path: "README.md".into(), line: None, issue: "still documents the old flag".into() },
            ]
        );
    }

    #[test]
    fn block_without_findings_is_none() {
        assert_eq!(parse(r#"{"verdict":"block"}"#), None);
        assert_eq!(parse(r#"{"verdict":"block","blocking":[]}"#), None);
    }

    #[test]
    fn unknown_verdict_is_none() {
        assert_eq!(parse(r#"{"verdict":"maybe"}"#), None);
    }

    #[test]
    fn not_json_is_none() {
        assert_eq!(parse("Looks fine to me, ship it."), None);
    }

    #[test]
    fn empty_text_is_none() {
        assert_eq!(parse(""), None);
    }

    #[test]
    fn line_zero_is_absent() {
        let Some(Verdict::Block { blocking }) = parse(r#"{"verdict":"block","blocking":[{"path":"a.rs","line":0,"issue":"x"}]}"#)
        else {
            panic!("expected a block")
        };
        assert_eq!(blocking[0].line, None);
    }

    #[test]
    fn finding_missing_issue_is_none() {
        assert_eq!(parse(r#"{"verdict":"block","blocking":[{"path":"a.rs","line":3}]}"#), None);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let text = r#"{"verdict":"approve","reason":"tests pass","score":9}"#;
        assert_eq!(parse(text), Some(Verdict::Approve));
    }

    #[test]
    fn blocking_lines_carry_the_line_when_present() {
        let blocking = vec![
            Blocking { path: "a.rs".into(), line: Some(7), issue: "unchecked unwrap".into() },
            Blocking { path: "b/c.md".into(), line: None, issue: "stale docs".into() },
        ];
        assert_eq!(blocking_lines(&blocking), vec!["a.rs:7 — unchecked unwrap", "b/c.md — stale docs"]);
        assert!(blocking_lines(&[]).is_empty());
    }
}
