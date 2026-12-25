//! Cap on a child result entering the parent context (Division 8 harvest), on by default.
//!
//! Every surveyed harness makes the child's *final message* the only payload crossing back
//! (Claude Code context isolation, Hermes `delegate_task`, Codex agent threads, LangGraph
//! supervisor-as-tool) — which makes that message the fan-out bottleneck: with the opt-in
//! concurrency cap at 64, 64 unbounded reports land in one parent window. Hermes bounds it
//! (`delegation.max_summary_chars`, 24,000 by default); Rally's `<subagent>` notice bypassed
//! even the generic 50 KiB tool-output truncation because it is a synthetic message, not a
//! tool result. This module is the missing bound, on by default at [`DEFAULT_MAX_CHARS`]
//! (Hermes' 24,000):
//!
//! `RALLY_SUBAGENT_RESULT_MAX_CHARS=<n>` caps the body at `n` chars (floor [`MIN_CHARS`]);
//! unset or invalid uses the default cap; explicit `0` / `off` / `false` / `no` disables
//! the cap and keeps the full body. Compression is deterministic and
//! lossless-by-reference: head + tail at line boundaries (lead summary and conclusions /
//! reviewer verdict live there), a structured marker with the omitted size, and the child
//! session id so the parent can read or follow up the full text. Nothing is summarised by a
//! model and the stored outbox body is untouched — only the parent-facing notice is bounded.

/// Smallest useful cap; smaller requests are raised to this rather than mangling a report.
pub const MIN_CHARS: usize = 512;
/// Default cap when the env var is unset or invalid.
pub const DEFAULT_MAX_CHARS: usize = 24_000;
pub const ENV: &str = "RALLY_SUBAGENT_RESULT_MAX_CHARS";

/// Pure policy: parse the env value. Unset/invalid = [`DEFAULT_MAX_CHARS`];
/// explicit `0`/`off`/`false`/`no` = unbounded (`None`), the owner's opt-out.
pub fn cap_from_env(value: Option<&str>) -> Option<usize> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => Some(DEFAULT_MAX_CHARS),
        Some("0" | "off" | "false" | "no") => None,
        Some(v) => Some(v.parse::<usize>().ok().filter(|n| *n > 0).map_or(DEFAULT_MAX_CHARS, |n| n.max(MIN_CHARS))),
    }
}

pub fn cap() -> Option<usize> {
    cap_from_env(std::env::var(ENV).ok().as_deref())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bounded {
    pub text: String,
    pub original_chars: usize,
    pub truncated: bool,
}

/// Bound `body` to `cap` chars. Under the cap (or no cap) the body is returned byte-identical.
pub fn bound(body: &str, cap: Option<usize>, child_session_id: &str) -> Bounded {
    // Fast path: bytes <= cap implies chars <= cap, no scan needed on the common small report.
    if cap.is_none() || body.len() <= cap.unwrap() {
        return Bounded { text: body.to_string(), original_chars: body.chars().count(), truncated: false };
    }
    let cap = cap.unwrap();
    // One pass over char boundaries; head/tail cuts are then O(1) even on megabyte reports.
    let bounds: Vec<usize> = body.char_indices().map(|(i, _)| i).chain([body.len()]).collect();
    let original_chars = bounds.len() - 1;
    if original_chars <= cap {
        return Bounded { text: body.to_string(), original_chars, truncated: false };
    }
    let marker = format!(
        "\n\n[subagent-result truncated: {{omitted}} of {original_chars} chars omitted to protect the parent context; \
         full report stays in child session {child_session_id} — read it or send that child a follow-up for the missing middle]\n\n"
    );
    // Reserve marker room (omitted count is at most original_chars' digits).
    let budget = cap.saturating_sub(marker.chars().count() + 12).max(MIN_CHARS / 2);
    let head_budget = budget * 55 / 100;
    let tail_budget = budget - head_budget;

    let head_end = snap_line_end(body, bounds[head_budget.min(original_chars)]);
    let tail_start = snap_line_start(body, bounds[original_chars.saturating_sub(tail_budget)]);
    // Degenerate single-line bodies: head/tail may overlap; fall back to a plain head cut.
    let (head, tail) = if tail_start <= head_end {
        (&body[..bounds[budget.min(original_chars)]], "")
    } else {
        (body[..head_end].trim_end(), body[tail_start..].trim_start())
    };
    let kept = head.chars().count() + tail.chars().count();
    let omitted = original_chars.saturating_sub(kept);
    let mut text = format!("{head}{}\n{tail}", marker.replace("{omitted}", &omitted.to_string()));
    // A reviewer verdict is machine-read off the notice; never let the middle cut eat it.
    for sentinel in ["REVIEWER_APPROVED", "REVIEWER_BLOCKED"] {
        if body.contains(sentinel) && !text.contains(sentinel) {
            text.push_str(&format!("\n\n{sentinel}"));
        }
    }
    Bounded { text, original_chars, truncated: true }
}

/// Move `idx` back to just after the previous newline when one is reasonably near.
fn snap_line_end(s: &str, idx: usize) -> usize {
    match s[..idx].rfind('\n') {
        Some(nl) if idx - nl <= 200 => nl,
        _ => idx,
    }
}

/// Move `idx` forward to just after the next newline when one is reasonably near.
fn snap_line_start(s: &str, idx: usize) -> usize {
    match s[idx..].find('\n') {
        Some(off) if off <= 200 => idx + off + 1,
        _ => idx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_defaults_on_and_explicit_zero_disables() {
        assert_eq!(cap_from_env(None), Some(DEFAULT_MAX_CHARS));
        assert_eq!(cap_from_env(Some("")), Some(DEFAULT_MAX_CHARS));
        assert_eq!(cap_from_env(Some("junk")), Some(DEFAULT_MAX_CHARS), "a typo must not unbound the parent context");
        assert_eq!(cap_from_env(Some("0")), None);
        assert_eq!(cap_from_env(Some("off")), None);
        assert_eq!(cap_from_env(Some("false")), None);
        assert_eq!(cap_from_env(Some("24000")), Some(24_000));
        assert_eq!(cap_from_env(Some("10")), Some(MIN_CHARS), "floor, not a mangled report");
    }

    #[test]
    fn under_cap_and_unbounded_are_byte_identical() {
        for cap in [None, Some(10_000)] {
            let b = bound("All green\nREVIEWER_APPROVED", cap, "ses_child");
            assert_eq!(b.text, "All green\nREVIEWER_APPROVED");
            assert!(!b.truncated);
        }
    }

    #[test]
    fn over_cap_keeps_head_tail_marker_and_verdict() {
        let mut body = String::from("LEAD SUMMARY: done\n");
        for i in 0..400 {
            body.push_str(&format!("middle detail line {i} with some padding text here\n"));
        }
        body.push_str("CONCLUSION: ship it\nREVIEWER_APPROVED");
        let b = bound(&body, Some(2_000), "ses_child42");
        assert!(b.truncated);
        assert!(b.text.chars().count() <= 2_100, "bounded near cap, got {}", b.text.chars().count());
        assert!(b.text.starts_with("LEAD SUMMARY"));
        assert!(b.text.contains("CONCLUSION: ship it"));
        assert!(b.text.contains("REVIEWER_APPROVED"));
        assert!(b.text.contains("subagent-result truncated"));
        assert!(b.text.contains("ses_child42"), "lossless-by-reference pointer");
        assert!(!b.text.contains("middle detail line 200"));
        assert_eq!(b.original_chars, body.chars().count());
    }

    #[test]
    fn verdict_in_omitted_middle_is_rescued() {
        let mut body = "start\n".repeat(300);
        body.push_str("REVIEWER_BLOCKED:\n- a.rs:9 issue\n");
        body.push_str(&"end\n".repeat(300));
        let b = bound(&body, Some(1_000), "ses_x");
        assert!(b.text.contains("REVIEWER_BLOCKED"), "sentinel survives the cut: {}", &b.text[..200.min(b.text.len())]);
    }

    #[test]
    fn utf8_and_single_line_bodies_do_not_panic_or_split_chars() {
        let body = "é".repeat(5_000);
        let b = bound(&body, Some(1_000), "ses_x");
        assert!(b.truncated && b.text.is_char_boundary(b.text.len()));
        assert!(b.text.chars().count() <= 1_100);
    }

    /// Micro-benchmark (run: `cargo test -p rally-core subagent_result -- --ignored --nocapture`).
    /// Reports parent-context chars for a 64-child fan-out, unbounded vs Hermes-sized cap.
    #[test]
    #[ignore]
    fn bench_fanout_parent_context() {
        let report: String = (0..600).map(|i| format!("finding {i}: evidence and detail padding text\n")).collect();
        for cap in [None, Some(24_000), Some(4_000)] {
            let start = std::time::Instant::now();
            let mut parent_chars = 0usize;
            for _ in 0..64 {
                parent_chars += bound(&report, cap, "ses_child").text.chars().count();
            }
            println!(
                "cap={cap:?} report_chars={} parent_chars_64_children={parent_chars} approx_tokens={} elapsed={:?}",
                report.chars().count(),
                parent_chars / 4,
                start.elapsed()
            );
        }
    }
}
