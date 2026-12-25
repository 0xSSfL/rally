//! Compaction-quality fixture: what a summary must preserve to be worth swapping
//! in, scored deterministically (no model call). `filled()` is the production
//! gate and it is deliberately lenient — any one template heading passes — so
//! this fixture pins the stricter bar a future quality gate / verification probe
//! (Gemini CLI runs a second pass; see harvest div7) should be measured against:
//! full heading coverage, verbatim identifier retention, and real compression.

use rally_core::compaction::{build_prompt, filled, token_estimate, SUMMARY_TEMPLATE};

/// Facts planted in the (fictional) compacted history. A summary that drops any
/// of these forces the next agent to rediscover it — the failure mode compaction
/// quality is actually about.
const MUST_KEEP: &[&str] = &[
    "crates/rally-ai/src/protocols/anthropic_messages.rs",
    "clear_tool_uses_20250919",
    "context-management-2025-06-27",
    "cargo test -p rally-ai --test context_editing",
    "uncommitted",
    "do not merge",
];

const GOOD_SUMMARY: &str = "\
## Objective
- Add Anthropic context editing to rally-ai as an opt-in provider option.

## Requirements
- Opt-in only; do not merge without owner validation.

## Decisions
- Accept clear_tool_uses_20250919 / clear_thinking_20251015 beside compact_20260112; each edit carries its own beta.

## Work State
### Completed
- Decoder + beta routing in crates/rally-ai/src/protocols/anthropic_messages.rs.
### Active
- Wire tests; changes are uncommitted.
### Blocked
- (none)

## Next Move
1. Run cargo test -p rally-ai --test context_editing and report.

## Relevant Files
- `crates/rally-ai/src/protocols/anthropic_messages.rs`: context-management decoding and required_betas.

## Important Context
- Clearing beta is context-management-2025-06-27; compaction beta stays compact-2026-01-12.";

const DEGENERATE_SUMMARY: &str = "## Objective\n- We did some work on context stuff and it mostly works now.";

fn headings() -> Vec<&'static str> {
    SUMMARY_TEMPLATE.split('\n').filter(|l| l.starts_with("##")).collect()
}

fn score(summary: &str) -> (f64, f64) {
    let lines: Vec<&str> = summary.split('\n').map(str::trim).collect();
    let covered = headings().iter().filter(|h| lines.contains(h)).count();
    let heading_coverage = covered as f64 / headings().len() as f64;
    let kept = MUST_KEEP.iter().filter(|fact| summary.contains(**fact)).count();
    (heading_coverage, kept as f64 / MUST_KEEP.len() as f64)
}

#[test]
fn good_summary_meets_the_quality_bar() {
    assert!(filled(GOOD_SUMMARY));
    let (coverage, retention) = score(GOOD_SUMMARY);
    println!("quality fixture: good summary heading coverage {coverage:.2}, identifier retention {retention:.2}");
    assert_eq!(coverage, 1.0, "every template heading present");
    assert_eq!(retention, 1.0, "every planted identifier preserved verbatim");
}

#[test]
fn degenerate_summary_passes_filled_but_fails_the_fixture() {
    // Documents the gap: the production gate accepts this. Any stricter gate
    // must reject it without rejecting GOOD_SUMMARY above.
    assert!(filled(DEGENERATE_SUMMARY), "filled() is lenient by design (upstream parity)");
    let (coverage, retention) = score(DEGENERATE_SUMMARY);
    println!("quality fixture: degenerate summary heading coverage {coverage:.2}, identifier retention {retention:.2}");
    assert!(coverage < 0.5 && retention == 0.0);
}

#[test]
fn summary_actually_compresses() {
    // A 60k-token history summarized to the fixture summary: >20x reduction,
    // and the summary prompt itself stays a small tail on the cached prefix.
    let history_tokens = 60_000u64;
    let summary_tokens = token_estimate(GOOD_SUMMARY);
    let prompt_tokens = token_estimate(&build_prompt(false, false));
    println!(
        "quality fixture: history {history_tokens} tok -> summary {summary_tokens} tok \
         ({:.1}x), summary prompt {prompt_tokens} tok",
        history_tokens as f64 / summary_tokens as f64
    );
    assert!(summary_tokens * 20 < history_tokens);
    assert!(prompt_tokens < 2_000, "summary prompt is a cheap append, got {prompt_tokens}");
    // Update prompt (second compaction) must instruct precedence over the old
    // checkpoint, or stale facts survive forever.
    assert!(build_prompt(true, false).contains("Newer history always takes precedence"));
}
